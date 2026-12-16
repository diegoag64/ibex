//! @ref LLP 0019.003#61-native-addons — Node-API calls in the trusted source host.
//!
//! C callers own the validity of their pointers, strings, array capacities and callbacks,
//! and must use the environment on its owning JS thread. No guest value is a code address.
//! Keep libraries loaded until their callbacks and environments have been dropped.
use super::{alloc_str_val, set_prop, throw_io};
use ibex_heap::{ArrayBufferCell, CellHeader, CellKind, FLAG_AB_RESIZABLE, TypedArrayCell};
use ibex_value::Value;
use ibex_vm::{
    Handle, RootScope, Vm, alloc_external_native_fn,
    object::{get_prop_result, put_prop_with_ic, to_int32},
    register_external_native,
    typed_array::is_typed_array_detached,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::{CStr, CString, c_char, c_void},
    path::{Path, PathBuf},
    ptr,
    rc::Rc,
};

mod lifetime;
mod objects;
mod threadsafe;
mod values;
mod work;

pub(super) use lifetime::{has_weak_roots, owns_external, sweep};
pub(super) use work::{complete, has_work};

type Raw = *mut c_void;
type Init = unsafe extern "C" fn(*const Env, Raw) -> Raw;
type Callback = unsafe extern "C" fn(*const Env, Raw) -> Raw;
type Status = i32;
const OK: Status = 0;
const INVALID: Status = 1;
const OBJECT: Status = 2;
const STRING: Status = 3;
const NAME: Status = 4;
const NUMBER: Status = 6;
const FAILED: Status = 9;
const PENDING: Status = 10;

// Older modules register from a constructor with no environment argument.
// Only that synchronous dlopen window can receive a registration.
#[repr(C)]
struct Module {
    version: i32,
    flags: u32,
    filename: *const c_char,
    register: Option<Init>,
    name: *const c_char,
    data: Raw,
    reserved: [Raw; 4],
}
#[derive(Clone, Copy)]
enum Registration {
    Idle,
    Loading,
    Registered(Option<Init>),
}
thread_local! {
    static REGISTRATION: Cell<Registration> = const { Cell::new(Registration::Idle) };
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_module_register(module: *const Module) {
    if let Some(module) = unsafe { module.as_ref() }
        && module.version == 1
        && matches!(REGISTRATION.get(), Registration::Loading)
    {
        REGISTRATION.set(Registration::Registered(module.register));
    }
}

struct Library {
    handle: Raw,
    init: Init,
}

impl Library {
    fn open(path: &Path) -> Result<Self, String> {
        let name = CString::new(path.as_os_str().as_encoded_bytes())
            .map_err(|_| "Invalid native module filename")?;
        let saved = REGISTRATION.replace(Registration::Loading);
        // Require all imports up front. Lazy resolution could terminate the
        // process on the first call to an unimplemented Node-API function.
        // Detached addon threads can still be returning from a call that
        // observed shutdown. Balance dlopen but keep their code mapped.
        let flags = libc::RTLD_NOW | libc::RTLD_LOCAL | libc::RTLD_NODELETE;
        let handle = unsafe { libc::dlopen(name.as_ptr(), flags) };
        let registered = REGISTRATION.replace(saved);
        if handle.is_null() {
            let error = unsafe { libc::dlerror() };
            return Err(if error.is_null() {
                "Unable to open native module".into()
            } else {
                unsafe { CStr::from_ptr(error) }
                    .to_string_lossy()
                    .into_owned()
            });
        }
        let symbol = unsafe { libc::dlsym(handle, c"napi_register_module_v1".as_ptr()) };
        let init = if !symbol.is_null() {
            // NAPI_MODULE_VERSION 1 fixes the symbol's calling convention.
            unsafe { std::mem::transmute::<Raw, Init>(symbol) }
        } else if let Registration::Registered(Some(init)) = registered {
            init
        } else {
            unsafe { libc::dlclose(handle) };
            if let Registration::Registered(None) = registered {
                return Err("Module has no declared entry point.".into());
            }
            return Err(format!(
                "{} did not register a Node-API initializer",
                path.display()
            ));
        };
        Ok(Self { handle, init })
    }
}

impl Drop for Library {
    fn drop(&mut self) {
        unsafe { libc::dlclose(self.handle) };
    }
}

#[derive(Default)]
pub(super) struct Host {
    workers: work::Pool,
    callbacks: HashMap<usize, threadsafe::CallbackQueue>,
    functions: Vec<Function>,
    environments: Vec<Rc<Env>>,
    type_tags: Option<ibex_vm::HostRoot>,
    libraries: HashMap<PathBuf, Library>,
}

impl Drop for Host {
    fn drop(&mut self) {
        // A worker may be asleep waiting for space in a bounded JS queue.
        // Stop all producers before joining any of them.
        for callback in self.callbacks.values() {
            callback.close();
        }
        self.workers.shutdown();
        // All libraries must stay mapped until after the last environment cleanup.
        // No JS operations are permitted once the VM starts to tear down.
        for callback in self.callbacks.drain().map(|(_, c)| c) {
            callback.teardown();
        }
        for env in self.environments.iter().rev() {
            loop {
                let next = env.cleanup.borrow_mut().pop();
                let Some((hook, data)) = next else {
                    break;
                };
                unsafe { hook(data) };
            }
            lifetime::teardown(env);
            if let Some((data, Some(finalize), hint)) = env.instance.take() {
                unsafe { finalize(Rc::as_ptr(env), data, hint) };
            }
        }
    }
}

type Cleanup = unsafe extern "C" fn(Raw);
type Finalize = unsafe extern "C" fn(*const Env, Raw, Raw);

#[derive(Clone)]
struct Function {
    env: Rc<Env>,
    callback: Callback,
    data: Raw,
}

#[derive(Default)]
struct Env {
    active: Cell<Raw>,
    lifetime: lifetime::State,
    work: RefCell<HashMap<usize, work::Work>>,
    last: Cell<ErrorInfo>,
    deferred: RefCell<HashMap<usize, ibex_vm::HostRoot>>,
    next_id: Cell<usize>,
    instance: Cell<Option<(Raw, Option<Finalize>, Raw)>>,
    cleanup: RefCell<Vec<(Cleanup, Raw)>>,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ErrorInfo {
    message: *const c_char,
    reserved: Raw,
    engine_code: u32,
    status: Status,
}

impl Env {
    fn record(&self, status: Status) -> Status {
        let message = match status {
            OK => ptr::null(),
            INVALID => c"Invalid argument".as_ptr(),
            OBJECT => c"An object was expected".as_ptr(),
            STRING => c"A string was expected".as_ptr(),
            NAME => c"A string or symbol was expected".as_ptr(),
            5 => c"A function was expected".as_ptr(),
            NUMBER => c"A number was expected".as_ptr(),
            7 => c"A boolean was expected".as_ptr(),
            PENDING => c"An exception is pending".as_ptr(),
            12 => c"escape_handle already called on scope".as_ptr(),
            13 => c"Invalid handle scope usage".as_ptr(),
            15 => c"Thread-safe function queue is full".as_ptr(),
            16 => c"Thread-safe function is closing".as_ptr(),
            22 => c"External buffers are not allowed".as_ptr(),
            _ => c"Unknown failure".as_ptr(),
        };
        self.last.set(ErrorInfo {
            message,
            status,
            ..ErrorInfo::default()
        });
        status
    }
}

fn host(vm: &mut Vm) -> Option<&mut Host> {
    super::native_state::NativeState::get_mut(vm)?.addons.as_mut()
}

fn load_error(vm: &mut Vm, message: &str) -> Value {
    let err = throw_io(vm, message);
    if !err.is_object() {
        return err;
    }
    let root = vm.push_root(err);
    if let Ok(code) = alloc_str_val(vm, "ERR_DLOPEN_FAILED") {
        let _ = set_prop(vm, root, "code", code);
    }
    let err = vm.root_at(root);
    vm.pop_roots(root);
    err
}

pub(super) fn load(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let [filename, exports, ..] = *args else {
        return Err(load_error(
            vm,
            "Expected a native module filename and exports",
        ));
    };
    if !filename.is_string() || !exports.is_object() {
        return Err(load_error(
            vm,
            "Expected a string filename and an exports object",
        ));
    }
    let mut scope = vm.root_scope();
    let exports = scope.root(exports);
    let filename = ibex_vm::coerce::to_string_val(scope.vm(), filename)?;
    let path = Path::new(&filename)
        .canonicalize()
        .map_err(|e| load_error(scope.vm(), &format!("{filename}: {e}")))?;
    if !path.extension().is_some_and(|ext| ext == "node") {
        return Err(load_error(scope.vm(), "Expected a .node library"));
    }
    let vm = scope.vm();
    let init = if let Some(lib) = host(vm).and_then(|h| h.libraries.get(&path)) {
        lib.init
    } else {
        let lib = Library::open(&path).map_err(|e| load_error(vm, &e))?;
        let init = lib.init;
        let h = super::native_state::NativeState::ensure(vm)?.addons.get_or_insert_default();
        h.libraries.insert(path, lib);
        init
    };
    let env = Rc::<Env>::default();
    host(vm).unwrap().environments.push(env.clone());
    let exports = scope.get(exports);
    invoke(
        scope.vm(),
        &env,
        exports,
        None,
        &[],
        ptr::null_mut(),
        |env, _, this| {
            // A null initializer result preserves the original exports object.
            let result = unsafe { init(env, this) };
            if result.is_null() { this } else { result }
        },
    )
}

fn dispatch(vm: &mut Vm, this: Value, args: &[Value], id: u16) -> Result<Value, Value> {
    let Some(f) = host(vm).and_then(|h| h.functions.get(id as usize)).cloned() else {
        return Err(load_error(vm, "Native callback is no longer installed"));
    };
    let target = vm.take_external_new_target();
    invoke(
        vm,
        &f.env,
        this,
        target,
        args,
        f.data,
        |env, info, _| unsafe { (f.callback)(env, info) },
    )
}

// napi_value is an opaque 1-based local index, never a pointer into moving VM memory.
// RootScope releases arguments, temporaries and exceptions together on return.
struct Frame<'vm> {
    scope: RootScope<'vm>,
    values: Vec<Handle<'vm>>,
    env: Rc<Env>,
    argc: usize,
    target: Option<Handle<'vm>>,
    data: Raw,
    exception: Option<Handle<'vm>>,
    scopes: Vec<LocalScope>,
}

impl Frame<'_> {
    fn local(&mut self, value: Value) -> Raw {
        self.values.push(self.scope.root(value));
        ptr::without_provenance_mut(self.values.len())
    }

    fn get(&self, value: Raw) -> Option<Value> {
        let handle = self.values.get(value.addr().checked_sub(1)?)?;
        Some(self.scope.get(*handle))
    }

    fn finish(&mut self, result: Result<Value, Value>, out: *mut Raw) -> Status {
        match result {
            Ok(value) => {
                if !out.is_null() {
                    let local = self.local(value);
                    // SAFETY: Node-API out parameters point to caller-owned writable slots.
                    unsafe { out.write(local) };
                }
                OK
            }
            Err(err) => {
                self.exception = Some(self.scope.root(err));
                PENDING
            }
        }
    }
}

fn invoke(
    vm: &mut Vm,
    env: &Rc<Env>,
    this: Value,
    target: Option<Value>,
    args: &[Value],
    data: Raw,
    call: impl FnOnce(*const Env, Raw, Raw) -> Raw,
) -> Result<Value, Value> {
    let mut frame = Frame {
        scope: vm.root_scope(),
        values: Vec::with_capacity(args.len() + 2),
        env: env.clone(),
        argc: args.len(),
        target: None,
        data,
        exception: None,
        scopes: Vec::new(),
    };
    let this = frame.local(this);
    for &arg in args {
        frame.local(arg);
    }
    if let Some(target) = target {
        frame.target = Some(frame.scope.root(target));
        let vm = frame.scope.vm();
        let key = vm.roots.atoms.intern("prototype");
        let prototype = get_prop_result(vm, target, key, None)?;
        let proto = prototype
            .as_ptr()
            .filter(|_| prototype.is_object())
            .unwrap_or(vm.roots.intrinsics.object_proto);
        let receiver = ibex_vm::object::alloc_object_with_proto(vm, proto, 4)
            .map_err(|_| vm.make_range_error("Out of memory"))?;
        frame.values[0] = frame.scope.root(Value::from_object(receiver));
    }
    let info = ptr::from_mut(&mut frame).cast::<c_void>();
    let previous = env.active.replace(info);
    let result = call(Rc::as_ptr(env), info, this);
    env.active.set(previous);
    if let Some(err) = frame.exception {
        return Err(frame.scope.get(err));
    }
    if frame.target.is_some() && !frame.get(result).is_some_and(|v| v.is_object()) {
        return Ok(frame.scope.get(frame.values[0]));
    }
    if result.is_null() {
        return Ok(Value::UNDEFINED);
    }
    frame
        .get(result)
        .ok_or_else(|| throw_io(frame.scope.vm(), "Invalid Node-API return handle"))
}

// Calls from C are synchronous. No borrow of Frame survives the return to C.
// A reentrant JS call installs its own frame and restores the outer one on return.
fn with_frame(env: *const Env, f: impl FnOnce(&mut Frame<'_>) -> Status) -> Status {
    with_pending(env, |frame| {
        if frame.exception.is_some() {
            return PENDING;
        }
        f(frame)
    })
}

// The execute callback receives the original opaque env for ABI identity.
// Reject attempts to use it on our worker threads before touching any Cell.
unsafe fn owner<'a>(env: *const Env) -> Option<&'a Env> {
    if work::on_worker() {
        return None;
    }
    unsafe { env.as_ref() }
}

fn with_pending(env: *const Env, f: impl FnOnce(&mut Frame<'_>) -> Status) -> Status {
    let Some(env) = (unsafe { owner(env) }) else {
        return INVALID;
    };
    let Some(frame) = (unsafe { env.active.get().cast::<Frame<'_>>().as_mut() }) else {
        return INVALID;
    };
    env.record(f(frame))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_cb_info(
    env: *const Env,
    info: Raw,
    argc: *mut usize,
    argv: *mut Raw,
    this: *mut Raw,
    data: *mut Raw,
) -> Status {
    if unsafe { owner(env) }.is_none_or(|env| env.active.get() != info)
        || (!argv.is_null() && argc.is_null())
    {
        return INVALID;
    }
    with_frame(env, |frame| {
        if !argv.is_null() {
            let capacity = unsafe { argc.read() };
            let undefined = frame.local(Value::UNDEFINED);
            for i in 0..capacity {
                let arg = if i < frame.argc {
                    ptr::without_provenance_mut(i + 2)
                } else {
                    undefined
                };
                unsafe { argv.add(i).write(arg) };
            }
        }
        if !argc.is_null() {
            unsafe { argc.write(frame.argc) };
        }
        if !this.is_null() {
            unsafe { this.write(ptr::without_provenance_mut(1)) };
        }
        if !data.is_null() {
            unsafe { data.write(frame.data) };
        }
        OK
    })
}

fn utf8(name: *const c_char, len: usize) -> Option<String> {
    if name.is_null() {
        return None;
    }
    let bytes = if len == usize::MAX {
        unsafe { CStr::from_ptr(name) }.to_bytes()
    } else {
        if len > isize::MAX as usize {
            return None;
        }
        unsafe { std::slice::from_raw_parts(name.cast::<u8>(), len) }
    };
    Some(String::from_utf8_lossy(bytes).into_owned())
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_function(
    env: *const Env,
    name: *const c_char,
    len: usize,
    callback: Option<Callback>,
    data: Raw,
    out: *mut Raw,
) -> Status {
    let Some(callback) = callback else {
        return INVALID;
    };
    if out.is_null() {
        return INVALID;
    }
    let name = if name.is_null() {
        String::new()
    } else if let Some(s) = utf8(name, len) {
        s
    } else {
        return INVALID;
    };
    with_frame(env, |frame| {
        let Some(value) = function(frame, &name, callback, data) else {
            return FAILED;
        };
        frame.finish(Ok(value), out)
    })
}

fn function(frame: &mut Frame<'_>, name: &str, callback: Callback, data: Raw) -> Option<Value> {
    let vm = frame.scope.vm();
    let id = host(vm)?.functions.len();
    // ExternalNative reserves the top op bit for non-constructors.
    if id >= 0x8000 {
        return None;
    }
    let module = register_external_native(vm, dispatch);
    let ptr = alloc_external_native_fn(vm, name, module, id as u16).ok()?;
    host(vm)?.functions.push(Function {
        env: frame.env.clone(),
        callback,
        data,
    });
    Some(Value::from_object(ptr))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_set_named_property(
    env: *const Env,
    object: Raw,
    name: *const c_char,
    value: Raw,
) -> Status {
    let Some(key) = utf8(name, usize::MAX) else {
        return with_frame(env, |_| INVALID);
    };
    with_frame(env, |frame| {
        let (Some(obj), Some(value)) = (frame.get(object), frame.get(value)) else {
            return INVALID;
        };
        if !obj.is_object() {
            return OBJECT;
        }
        let vm = frame.scope.vm();
        let atom = vm.roots.atoms.intern(&key);
        let result = put_prop_with_ic(vm, obj, atom, value, None);
        frame.finish(result.map(|_| Value::UNDEFINED), ptr::null_mut())
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_named_property(
    env: *const Env,
    object: Raw,
    name: *const c_char,
    out: *mut Raw,
) -> Status {
    let Some(key) = utf8(name, usize::MAX) else {
        return with_frame(env, |_| INVALID);
    };
    if out.is_null() {
        return with_frame(env, |_| INVALID);
    }
    with_frame(env, |frame| {
        let Some(obj) = frame.get(object) else {
            return INVALID;
        };
        if !obj.is_object() {
            return OBJECT;
        }
        let vm = frame.scope.vm();
        let atom = vm.roots.atoms.intern(&key);
        let result = get_prop_result(vm, obj, atom, None);
        frame.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_boolean(env: *const Env, value: bool, out: *mut Raw) -> Status {
    if out.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| frame.finish(Ok(Value::from_bool(value)), out))
}

// @ref LLP 0007.001#12-design-fail-closed-ept_kind_buffer_ro--strict-read-only-buffers — never lend mutable access to shared bytes.
fn typed_array(vm: &Vm, value: Value) -> Option<&TypedArrayCell> {
    if !value.is_object() {
        return None;
    }
    let raw = vm.heap.ptr_to_raw(value.as_ptr()?);
    if unsafe { (*raw.cast::<CellHeader>()).kind() } != Some(CellKind::TypedArray) {
        return None;
    }
    let array = unsafe { &*raw.cast::<TypedArrayCell>() };
    if is_typed_array_detached(vm, array) || array.buffer.is_null() {
        return None;
    }
    let ab = unsafe { &*vm.heap.ptr_to_raw(array.buffer).cast::<ArrayBufferCell>() };
    if ab.header.flags() & FLAG_AB_RESIZABLE != 0 {
        return None;
    }
    Some(array)
}

fn buffer(vm: &Vm, value: Value) -> Option<(*mut u8, usize)> {
    let array = typed_array(vm, value)?;
    // The view stays rooted in Frame. The fixed backing allocation lives outside
    // the moving heap. Resolve the original pointer so overlapping views alias.
    let (base, size) = vm.heap.ept.resolve_buffer_rw(array.ept_handle)?;
    let offset = array.byte_offset as usize;
    let len = array.byte_len as usize;
    if offset.checked_add(len)? > size {
        return None;
    }
    Some((base.wrapping_add(offset), len))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_buffer_info(
    env: *const Env,
    value: Raw,
    data: *mut Raw,
    len: *mut usize,
) -> Status {
    with_frame(env, |frame| {
        let Some(v) = frame.get(value) else {
            return INVALID;
        };
        let Some((start, size)) = buffer(frame.scope.vm_ref(), v) else {
            return INVALID;
        };
        if !data.is_null() {
            unsafe { data.write(start.cast()) };
        }
        if !len.is_null() {
            unsafe { len.write(size) };
        }
        OK
    })
}

// NAPI_AUTO_LENGTH terminates on a zero code unit. With explicit lengths
// embedded zeros and unmatched UTF-16 surrogates are ordinary input.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_string_latin1(
    env: *const Env, bytes: *const c_char, len: usize, out: *mut Raw,
) -> Status {
    if bytes.is_null() || out.is_null() {
        return INVALID;
    }
    with_frame(env, |f| {
        let bytes = if len == usize::MAX {
            unsafe { CStr::from_ptr(bytes) }.to_bytes()
        } else if len <= i32::MAX as usize {
            unsafe { std::slice::from_raw_parts(bytes.cast::<u8>(), len) }
        } else {
            return INVALID;
        };
        let vm = f.scope.vm();
        let result = vm.alloc_ascii(bytes).map(Value::from_string)
            .map_err(|_| vm.make_range_error("Cannot allocate Latin-1 string"));
        f.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_string_utf16(
    env: *const Env, units: *const u16, mut len: usize, out: *mut Raw,
) -> Status {
    if units.is_null() || out.is_null() {
        return INVALID;
    }
    with_frame(env, |f| {
        let max = (i32::MAX as usize).min(isize::MAX as usize / 2);
        if len == usize::MAX {
            len = 0;
            while len < max && unsafe { *units.add(len) } != 0 {
                len += 1;
            }
            if len == max {
                return INVALID;
            }
        }
        if len > max {
            return INVALID;
        }
        let vm = f.scope.vm();
        let result = if len > vm.heap.max_heap_bytes {
            Err(vm.make_range_error("UTF-16 string exceeds heap limit"))
        } else {
            let units = unsafe { std::slice::from_raw_parts(units, len) };
            ibex_vm::string_es2024::alloc_utf16_units(vm, units).map(Value::from_string)
        };
        f.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_string_utf8(
    env: *const Env,
    bytes: *const c_char,
    len: usize,
    out: *mut Raw,
) -> Status {
    let Some(text) = utf8(bytes, len) else {
        return INVALID;
    };
    if out.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| {
        let result = alloc_str_val(frame.scope.vm(), &text);
        frame.finish(result, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_string_utf8(
    env: *const Env,
    value: Raw,
    bytes: *mut c_char,
    len: usize,
    written: *mut usize,
) -> Status {
    if bytes.is_null() && written.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| {
        let Some(v) = frame.get(value) else {
            return INVALID;
        };
        if !v.is_string() {
            return STRING;
        }
        let text = match ibex_vm::coerce::to_string_val(frame.scope.vm(), v) {
            Ok(s) => s,
            Err(err) => return frame.finish(Err(err), ptr::null_mut()),
        };
        let n = if bytes.is_null() {
            text.len()
        } else if len == 0 {
            0
        } else {
            let n = text.floor_char_boundary(len - 1);
            unsafe {
                ptr::copy_nonoverlapping(text.as_ptr(), bytes.cast(), n);
                bytes.add(n).write(0);
            }
            n
        };
        if !written.is_null() {
            unsafe { written.write(n) };
        }
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_last_error_info(
    env: *const Env,
    out: *mut *const ErrorInfo,
) -> Status {
    let Some(env) = (unsafe { owner(env) }) else {
        return INVALID;
    };
    if out.is_null() {
        return INVALID;
    }
    unsafe { out.write(env.last.as_ptr()) };
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_exception_pending(env: *const Env, out: *mut bool) -> Status {
    if out.is_null() {
        return INVALID;
    }
    with_pending(env, |frame| {
        unsafe { out.write(frame.exception.is_some()) };
        OK
    })
}

fn clear_caught_exception(vm: &mut Vm) {
    if vm.state.status == ibex_vm::abi::DISPATCH_THROW {
        vm.state.status = ibex_vm::abi::DISPATCH_OK;
    }
    vm.state.exception = Value::UNDEFINED;
    vm.roots.pending_exception = Value::UNDEFINED;
    vm.clear_diagnostics();
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_and_clear_last_exception(env: *const Env, out: *mut Raw) -> Status {
    if out.is_null() {
        return INVALID;
    }
    with_pending(env, |frame| {
        let Some(h) = frame.exception.take() else {
            return frame.finish(Ok(Value::UNDEFINED), out);
        };
        // @ref LLP 0019.003#61-native-addons — a caught proxy trap must
        // not escape through the dispatcher after C consumes its exception.
        let error = frame.scope.get(h);
        clear_caught_exception(frame.scope.vm());
        frame.finish(Ok(error), out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_throw(env: *const Env, error: Raw) -> Status {
    with_frame(env, |frame| {
        let Some(error) = frame.get(error) else {
            return INVALID;
        };
        frame.exception = Some(frame.scope.root(error));
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_fatal_exception(env: *const Env, error: Raw) -> Status {
    // Deliver the exception at the boundary of the current native callback.
    unsafe { napi_throw(env, error) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_fatal_error(
    location: *const c_char,
    location_len: usize,
    message: *const c_char,
    message_len: usize,
) -> ! {
    let location = utf8(location, location_len).unwrap_or_default();
    let message = utf8(message, message_len).unwrap_or_default();
    eprintln!("FATAL ERROR: {location} {message}");
    std::process::abort()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_throw_error(
    env: *const Env,
    code: *const c_char,
    message: *const c_char,
) -> Status {
    throw_error(env, code, message, throw_io)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_throw_type_error(
    env: *const Env,
    code: *const c_char,
    message: *const c_char,
) -> Status {
    throw_error(env, code, message, Vm::make_type_error)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_throw_range_error(
    env: *const Env,
    code: *const c_char,
    message: *const c_char,
) -> Status {
    throw_error(env, code, message, Vm::make_range_error)
}

fn throw_error(
    env: *const Env,
    code: *const c_char,
    message: *const c_char,
    create: fn(&mut Vm, &str) -> Value,
) -> Status {
    let Some(message) = utf8(message, usize::MAX) else {
        return INVALID;
    };
    with_frame(env, |frame| {
        let error = create(frame.scope.vm(), &message);
        raise(frame, error, utf8(code, usize::MAX).as_deref())
    })
}

fn raise(frame: &mut Frame<'_>, error: Value, code: Option<&str>) -> Status {
    if !error.is_object() {
        return FAILED;
    }
    let h = frame.scope.root(error);
    if let Some(code) = code {
        let Ok(value) = alloc_str_val(frame.scope.vm(), code) else {
            return FAILED;
        };
        let object = frame.scope.get(h);
        let vm = frame.scope.vm();
        let atom = vm.roots.atoms.intern("code");
        if put_prop_with_ic(vm, object, atom, value, None).is_err() {
            return FAILED;
        }
    }
    frame.exception = Some(h);
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_call_function(
    env: *const Env,
    recv: Raw,
    func: Raw,
    argc: usize,
    argv: *const Raw,
    out: *mut Raw,
) -> Status {
    if argc > 0 && argv.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| {
        let (Some(this), Some(function)) = (frame.get(recv), frame.get(func)) else {
            return INVALID;
        };
        if !ibex_vm::proxy::is_callable(frame.scope.vm_ref(), function) {
            return 5;
        }
        let mut args = Vec::new();
        if args.try_reserve_exact(argc).is_err() {
            return FAILED;
        }
        for i in 0..argc {
            let Some(arg) = frame.get(unsafe { argv.add(i).read() }) else {
                return INVALID;
            };
            args.push(arg);
        }
        let result = frame.scope.vm().call_value(function, this, &args);
        frame.finish(result, out)
    })
}

// A child scope owns a suffix of the root stack. Reserve an escape slot in the
// parent so a moved object stays live after that suffix is released.
struct LocalScope {
    root_mark: usize,
    local_mark: usize,
    escapable: bool,
    escaped: bool,
}

fn open_scope(env: *const Env, out: *mut Raw, escapable: bool) -> Status {
    if out.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| {
        let root_mark = frame.scope.vm_ref().roots.handles.len();
        let local_mark = frame.values.len();
        if escapable {
            frame.local(Value::UNDEFINED);
        }
        frame.scopes.push(LocalScope {
            root_mark,
            local_mark,
            escapable,
            escaped: false,
        });
        unsafe { out.write(ptr::without_provenance_mut(frame.scopes.len())) };
        OK
    })
}

fn close_scope(env: *const Env, scope: Raw, escapable: bool) -> Status {
    with_pending(env, |frame| {
        if scope.is_null() || frame.scopes.len() != scope.addr() {
            return 13;
        }
        let current = frame.scopes.last().unwrap();
        if current.escapable != escapable {
            return 13;
        }
        let keep = usize::from(current.escaped);
        let exception = frame.exception.take().map(|h| frame.scope.get(h));
        frame.values.truncate(current.local_mark + keep);
        frame.scope.vm().pop_roots(current.root_mark + keep);
        frame.scopes.pop();
        frame.exception = exception.map(|v| frame.scope.root(v));
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_open_handle_scope(env: *const Env, out: *mut Raw) -> Status {
    open_scope(env, out, false)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_close_handle_scope(env: *const Env, scope: Raw) -> Status {
    close_scope(env, scope, false)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_open_escapable_handle_scope(env: *const Env, out: *mut Raw) -> Status {
    open_scope(env, out, true)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_close_escapable_handle_scope(env: *const Env, scope: Raw) -> Status {
    close_scope(env, scope, true)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_escape_handle(
    env: *const Env,
    scope: Raw,
    value: Raw,
    out: *mut Raw,
) -> Status {
    if out.is_null() || scope.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| {
        let Some(value) = frame.get(value) else {
            return INVALID;
        };
        if scope.addr() != frame.scopes.len() {
            return 13;
        }
        let current = frame.scopes.last_mut().unwrap();
        if !current.escapable {
            return 13;
        }
        if current.escaped {
            return 12;
        }
        current.escaped = true;
        frame.scope.set(frame.values[current.local_mark], value);
        unsafe { out.write(ptr::without_provenance_mut(current.local_mark + 1)) };
        OK
    })
}

// Deferreds live across callbacks. Pin through the VM's traced host roots and
// resolve on the JS thread without running a nested microtask checkpoint.
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_promise(
    env: *const Env,
    deferred: *mut Raw,
    out: *mut Raw,
) -> Status {
    if deferred.is_null() || out.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| {
        let Some(id) = frame.env.next_id.get().checked_add(1) else {
            return FAILED;
        };
        let vm = frame.scope.vm();
        let Ok(p) = ibex_vm::promise::alloc_promise(vm) else {
            return FAILED;
        };
        let value = Value::from_object(p);
        let root = vm.pin_host_root(value, 0);
        frame.env.next_id.set(id);
        frame.env.deferred.borrow_mut().insert(id, root);
        unsafe { deferred.write(ptr::without_provenance_mut(id)) };
        frame.finish(Ok(value), out)
    })
}

fn settle(env: *const Env, deferred: Raw, value: Raw, reject: bool) -> Status {
    use ibex_vm::promise::{PROMISE_REJECTED, resolve_promise, settle_promise};
    with_frame(env, |frame| {
        let Some(value) = frame.get(value) else {
            return INVALID;
        };
        let Some(root) = frame.env.deferred.borrow_mut().remove(&deferred.addr()) else {
            return INVALID;
        };
        let vm = frame.scope.vm();
        let Some(p) = vm.read_host_root(&root).and_then(|v| v.as_ptr()) else {
            return INVALID;
        };
        let result = if reject {
            settle_promise(vm, p, PROMISE_REJECTED, value)
        } else {
            resolve_promise(vm, p, value)
        };
        vm.unpin_host_root(root);
        if result.is_err() { FAILED } else { OK }
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_resolve_deferred(env: *const Env, deferred: Raw, value: Raw) -> Status {
    settle(env, deferred, value, false)
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_reject_deferred(env: *const Env, deferred: Raw, value: Raw) -> Status {
    settle(env, deferred, value, true)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_promise(env: *const Env, value: Raw, out: *mut bool) -> Status {
    if out.is_null() {
        return INVALID;
    }
    with_frame(env, |frame| {
        let Some(v) = frame.get(value) else {
            return INVALID;
        };
        let yes = v.is_object()
            && v.as_ptr().is_some_and(|p| {
                let raw = frame.scope.vm_ref().heap.ptr_to_raw(p);
                unsafe { (*raw.cast::<CellHeader>()).kind() == Some(CellKind::Promise) }
            });
        unsafe { out.write(yes) };
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_add_env_cleanup_hook(
    env: *const Env,
    hook: Option<Cleanup>,
    data: Raw,
) -> Status {
    let (Some(env), Some(hook)) = (unsafe { owner(env) }, hook) else {
        return INVALID;
    };
    let mut hooks = env.cleanup.borrow_mut();
    if hooks
        .iter()
        .any(|&(cb, arg)| std::ptr::fn_addr_eq(cb, hook) && arg == data)
    {
        return env.record(INVALID);
    }
    hooks.push((hook, data));
    env.record(OK)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_remove_env_cleanup_hook(
    env: *const Env,
    hook: Option<Cleanup>,
    data: Raw,
) -> Status {
    let (Some(env), Some(hook)) = (unsafe { owner(env) }, hook) else {
        return INVALID;
    };
    let mut hooks = env.cleanup.borrow_mut();
    let Some(index) = hooks
        .iter()
        .position(|&(cb, arg)| std::ptr::fn_addr_eq(cb, hook) && arg == data)
    else {
        return env.record(INVALID);
    };
    let _ = hooks.remove(index);
    env.record(OK)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_set_instance_data(
    env: *const Env,
    data: Raw,
    finalize: Option<Finalize>,
    hint: Raw,
) -> Status {
    let Some(env) = (unsafe { owner(env) }) else {
        return INVALID;
    };
    env.instance.set(Some((data, finalize, hint)));
    env.record(OK)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_instance_data(env: *const Env, out: *mut Raw) -> Status {
    let Some(env) = (unsafe { owner(env) }) else {
        return INVALID;
    };
    if out.is_null() {
        return env.record(INVALID);
    }
    unsafe { out.write(env.instance.get().map_or(ptr::null_mut(), |v| v.0)) };
    env.record(OK)
}

#[test]
fn native_state_blocks_snapshots_and_drops_on_realm_reset() {
    use ibex_vm::{VmConfig, save_snapshot};
    use std::process::Command;
    let mut vm = Vm::new(VmConfig::default()).unwrap();
    let clean = vm.capture_realm_template().unwrap();
    // No imported C symbols needed here. Even a module with no JS callbacks
    // owns a library handle that cannot be recovered from a heap image.
    let dir = std::env::temp_dir().join(format!("ibex-native-state-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let library = dir.join("empty.node");
    std::fs::write(
        dir.join("empty.c"),
        "void* napi_register_module_v1(void* env, void* exports) { return exports; }",
    )
    .unwrap();
    let mut cc = Command::new("cc");
    if cfg!(target_os = "macos") {
        cc.arg("-bundle");
    } else {
        cc.args(["-shared", "-fPIC"]);
    }
    assert!(
        cc.current_dir(&dir)
            .args(["empty.c", "-o", "empty.node"])
            .status()
            .unwrap()
            .success()
    );
    let path = alloc_str_val(&mut vm, library.to_str().unwrap()).unwrap();
    let exports = Value::from_object(vm.roots.intrinsics.global_obj);
    load(&mut vm, &[path, exports]).unwrap();
    let env = Rc::downgrade(&host(&mut vm).unwrap().environments[0]);
    assert!(save_snapshot(&mut vm).is_err());
    assert!(vm.capture_realm_template().is_err());
    vm.reset_from_template(&clean).unwrap();
    assert!(env.upgrade().is_none());
    assert!(vm.host_native_state.is_none());
    assert_eq!(vm.abort_hooks.live_resource_count(), 0);
    save_snapshot(&mut vm).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}
