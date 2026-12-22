//! Process, stdio, TTY, OS info and signal host ops (`LLP 0019`).

use super::{
    CLI_ARGV, EMBEDDED_CONFIG, EVENT_LOOP, EXPLICIT_EXIT, START_INSTANT, alloc_str_array,
    alloc_str_val, alloc_u8_array, extract_bytes, set_prop, throw_errno, throw_io,
};
use ibex_value::Value;
use ibex_vm::coerce::to_string_val;
use ibex_vm::object::{alloc_object_with_proto, get_prop_by_atom};
use ibex_vm::{Vm, VmError};
use std::env;
use std::io::{self, IsTerminal, Read, Write};
#[cfg(unix)]
use std::sync::Mutex;

/// @ref LLP 0019.003#3-built-in-identity-and-discovery — root the
/// application's objects alongside the other bootstrap values until
/// the host freezes the originals. Keep the native error entry points.
pub(super) fn install_intrinsics(
    vm: &mut Vm,
    module: u16,
    source: bool,
) -> Result<Vec<(&'static str, usize)>, VmError> {
    use ibex_vm::builtin_ids::BuiltinId;
    let source = source && !vm.locked_down;
    let is_error = ibex_vm::alloc_external_native_fn(vm, "isError", module, OP_NATIVE_ERROR)
        .map_err(|_| VmError::OutOfMemory)?;
    let exposed = super::run_shim_init(
        vm,
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_intrinsics.ibc")),
        &[Value::from_object(is_error), Value::from_bool(source)],
    )?;
    let mut bindings = Vec::new();
    if source {
        let root = vm.push_root(exposed);
        for name in ["Date", "Math", "crypto"] {
            let atom = vm.roots.atoms.intern(name);
            let value = get_prop_by_atom(vm, vm.root_at(root), atom);
            if value.is_object() {
                bindings.push((name, vm.push_root(value)));
            }
        }
    }
    let first_error = bindings.len();
    if source {
        for (name, id) in [
            ("Error", BuiltinId::ErrorCtor),
            ("TypeError", BuiltinId::TypeErrorCtor),
            ("RangeError", BuiltinId::RangeErrorCtor),
            ("ReferenceError", BuiltinId::ReferenceErrorCtor),
            ("SyntaxError", BuiltinId::SyntaxErrorCtor),
            ("EvalError", BuiltinId::EvalErrorCtor),
            ("URIError", BuiltinId::URIErrorCtor),
            ("AggregateError", BuiltinId::AggregateErrorCtor),
        ] {
            let ctor = ibex_vm::object::alloc_native_fn(vm, id as u32, name, 0)
                .map_err(|_| VmError::OutOfMemory)?;
            bindings.push((name, vm.push_root(Value::from_object(ctor))));
        }
    }
    let sites = ibex_vm::alloc_external_native_fn(vm, "callSites", module, OP_CALL_SITES)
        .map_err(|_| VmError::OutOfMemory)?;
    let crypto = bindings.iter().find(|(name, _)| *name == "crypto")
        .map_or(Value::UNDEFINED, |&(_, index)| vm.root_at(index));
    let mut args = vec![Value::from_object(sites), crypto];
    args.extend(bindings[first_error..].iter().map(|&(_, index)| vm.root_at(index)));
    let capture = super::run_shim_init(vm, super::CLI_STACK_IBC, &args)?;
    if capture.is_object() {
        ibex_vm::stack_trace::install_error_capture(vm, capture)?;
    }
    Ok(bindings)
}

impl super::CliHostHandle {
    /// @ref LLP 0019.003#4-scheduling — read after printing the exception.
    /// Only a fatal exit listener can override the failure default. A
    /// process.exitCode set before the throw does not suppress failure.
    pub fn failure_exit_code(&self, vm: &mut Vm) -> i32 {
        let handle = vm.root_at(self.root_idx);
        let atom = vm.roots.atoms.intern("failureCode");
        get_prop_by_atom(vm, handle, atom).as_f64().unwrap_or(1.0) as i32
    }

    /// @ref LLP 0019.003#4-scheduling — handle failures only at the outer
    /// entry boundary. Nested require/import callers own their exceptions.
    pub fn finish_entry(
        &self,
        vm: &mut Vm,
        entry: Result<Value, VmError>,
    ) -> Result<Value, VmError> {
        if Self::explicit_exit_code().is_some() {
            return entry;
        }
        let (reason, promise) = match entry {
            Err(VmError::Thrown(_)) => (vm.roots.pending_exception, None),
            Ok(value) if ibex_vm::promise::is_promise(vm, value) => {
                let Some(reason) = vm.promise_rejection(value) else {
                    self.call_hook(vm, "watchEntry", &[value])?;
                    return Ok(Value::UNDEFINED);
                };
                vm.mark_promise_rejection_observed(value);
                (reason, Some(value))
            }
            _ => return entry,
        };
        let mut scope = vm.root_scope();
        let original = scope.root(reason);
        let result = promise.map(|p| scope.root(p));
        let args = [reason, Value::from_bool(result.is_some())];
        let handled = self.invoke_hook(scope.vm(), "onEntryException", &args)?;
        if handled.as_bool() == Some(true) {
            let vm = scope.vm();
            vm.roots.pending_exception = Value::UNDEFINED;
            vm.state.exception = Value::UNDEFINED;
            vm.clear_diagnostics();
            Ok(Value::UNDEFINED)
        } else if let Some(promise) = result {
            Ok(scope.get(promise))
        } else {
            scope.vm().roots.pending_exception = scope.get(original);
            entry
        }
    }
}

thread_local! {
    pub(super) static SNAPSHOT_WINDOWS: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}
pub const OP_GET_ARGV: u16 = 1;
pub const OP_GET_ENV_PAIRS: u16 = 2;
pub const OP_CWD: u16 = 3;
pub const OP_CHDIR: u16 = 4;
pub const OP_EXIT: u16 = 5;
pub const OP_STDOUT_WRITE: u16 = 6;
pub const OP_STDERR_WRITE: u16 = 7;
pub const OP_IS_TTY: u16 = 8;
pub const OP_READ_STDIN_ALL: u16 = 9;
pub const OP_OS_INFO: u16 = 22;
pub const OP_HR_TIME_NS: u16 = 23;
pub const OP_IDLE_TIME_NS: u16 = 180;
pub const OP_LOOP_START_MS: u16 = 181;
pub const OP_PID: u16 = 29;
pub const OP_TTY_SIZE: u16 = 30;
pub const OP_TIMER_SCHEDULE: u16 = 31;
pub const OP_TIMER_CANCEL: u16 = 32;
pub const OP_TIMER_SET_REF: u16 = 33;
pub const OP_STDIN_START: u16 = 34;
pub const OP_STDIN_SET_REF: u16 = 35;
pub const OP_SIGNAL_WATCH: u16 = 45;
pub const OP_STDIN_SET_RAW_MODE: u16 = 46;
pub const OP_TUI_INVALIDATE: u16 = 48;
pub const OP_INSPECT: u16 = 105;
pub const OP_CALL_SITES: u16 = 107;
pub const OP_ASYNC_CONTEXT: u16 = 117;
pub const OP_HEAP_STATS: u16 = 127;
pub const OP_VIEW_NAMES: u16 = 128;
pub const OP_RSS: u16 = 129;
pub const OP_INSPECT_HOOK: u16 = 138;
pub const OP_NATIVE_ERROR: u16 = 142;
pub const OP_IS_PROXY: u16 = 147;
pub const OP_COLLECTION: u16 = 168;
pub const OP_VALUE_KIND: u16 = 175;
pub const OP_IS_EXTERNAL: u16 = 176;
pub const OP_TIME_ZONE: u16 = 178;
pub const OP_ENV_NAMES_EQUAL: u16 = 192;
#[cfg(unix)]
pub const OP_UMASK: u16 = 106;
#[cfg(unix)]
pub const OP_KILL: u16 = 156;

#[cfg(unix)]
pub const OP_GETUID: u16 = 100;
#[cfg(unix)]
pub const OP_GETEUID: u16 = 101;
#[cfg(unix)]
pub const OP_GETGID: u16 = 102;
#[cfg(unix)]
pub const OP_GETEGID: u16 = 103;
#[cfg(unix)]
pub const OP_GETGROUPS: u16 = 104;

#[cfg(unix)]
fn getgroups(vm: &mut Vm) -> Result<Value, Value> {
    use ibex_heap::ElementsKind;
    use ibex_vm::array::{alloc_array, array_push};

    // SAFETY: size zero queries the count. The second call can write at most
    // that many gid_t values, and we use only the count actually returned.
    let count = unsafe { libc::getgroups(0, std::ptr::null_mut()) };
    if count < 0 {
        return Err(throw_errno(
            vm,
            &io::Error::last_os_error(),
            "getgroups",
            None,
        ));
    }
    let mut ids = vec![0; count as usize];
    if count > 0 {
        let n = unsafe { libc::getgroups(count, ids.as_mut_ptr()) };
        if n < 0 {
            return Err(throw_errno(
                vm,
                &io::Error::last_os_error(),
                "getgroups",
                None,
            ));
        }
        ids.truncate(n as usize);
    }
    // POSIX leaves this unspecified. Node always includes the effective group.
    let effective = unsafe { libc::getegid() };
    if !ids.contains(&effective) {
        ids.push(effective);
    }
    let arr = alloc_array(vm, ids.len(), ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Out of memory allocating group IDs"))?;
    let root = vm.push_root(Value::from_object(arr));
    for gid in ids {
        let ptr = vm.root_at(root).as_ptr().unwrap();
        array_push(vm, ptr, Value::from_f64(gid as f64)).map_err(|_| {
            vm.pop_roots(root);
            throw_io(vm, "Out of memory storing group IDs")
        })?;
    }
    let out = vm.root_at(root);
    vm.pop_roots(root);
    Ok(out)
}

#[cfg(unix)]
static SAVED_TERMIOS: Mutex<Option<libc::termios>> = Mutex::new(None);

/// Restore stdin TTY attributes on exit if raw mode was enabled.
pub fn restore_tty_on_exit() {
    #[cfg(windows)]
    EVENT_LOOP.with_borrow_mut(|el|el.console.restore_on_exit());
    #[cfg(unix)]
    {
        if let Some(orig) = SAVED_TERMIOS.lock().unwrap().take() {
            unsafe {
                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &orig);
            }
        }
    }
}

pub(super) fn read_js_string_array(vm: &mut Vm, val: Value) -> Result<Vec<String>, Value> {
    const MAX_JS_STR_ARRAY: usize = 65_536;
    let mut out = Vec::new();
    if !val.is_object() {
        return Ok(out);
    }
    let a_len = vm.roots.atoms.intern("length");
    let raw_len = get_prop_by_atom(vm, val, a_len).as_f64().unwrap_or(0.0);
    if !raw_len.is_finite() || raw_len < 0.0 || raw_len > MAX_JS_STR_ARRAY as f64 {
        return Err(throw_io(vm, "string array length out of range (0..=65536)"));
    }
    let len = raw_len as usize;
    let r = vm.push_root(val);
    for idx in 0..len {
        let k = vm.roots.atoms.intern(&idx.to_string());
        let elem = get_prop_by_atom(vm, vm.root_at(r), k);
        let s = to_string_val(vm, elem).inspect_err(|_| vm.pop_roots(r))?;
        out.push(s);
    }
    vm.pop_roots(r);
    Ok(out)
}

pub(super) fn install_console(vm: &mut Vm, standalone: bool, mod_id: u16) -> Result<(), VmError> {
    let preview = if standalone {
        Value::from_object(ibex_vm::alloc_external_native_fn(vm, "collectionKind", mod_id, OP_COLLECTION)
            .map_err(|_| VmError::OutOfMemory)?)
    } else {
        Value::UNDEFINED
    };
    super::run_shim_init(vm, super::CLI_CONSOLE_IBC, &[Value::from_bool(standalone), preview])?;
    Ok(())
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — never call back
// into JS while the formatter holds references into the moving heap.
// Flat records and dense primitive arrays still use a single native call.
enum InspectContainer {
    Properties = 0,
    Map = 1,
    Set = 2,
    MapEntries = 3,
    MapIterator = 4,
    SetEntries = 5,
    SetIterator = 6,
    WeakMap = 7,
    WeakSet = 8,
}

fn object_header(vm: &Vm, value: Value) -> Option<ibex_heap::CellHeader> {
    let ptr = value.as_ptr().filter(|_| value.is_object())?;
    // SAFETY: only copy the live argument's header, without allocation.
    Some(unsafe { *(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::CellHeader) })
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — negative tags
// shared by cli_assert.js and cli_context_values.js. Positive values
// are reserved for InspectContainer. Never query a JS property here.
enum ValueKind {
    Other = 0,
    Proxy = -1,
    Promise = -2,
    WeakRef = -3,
    #[cfg(feature = "builder")]
    BoxedCopy = -4,
    AsyncFunction = -5,
    GeneratorFunction = -6,
    AsyncGeneratorFunction = -7,
    Generator = -8,
    Arguments = -9,
    RegExp = -10,
    Boolean = -11,
    Number = -12,
    String = -13,
    Symbol = -14,
    BigInt = -15,
    Date = -16,
}

fn value_kind(vm: &mut Vm, value: Value, h: ibex_heap::CellHeader) -> ValueKind {
    use ibex_heap::CellKind;
    use ibex_vm::es2024_ops::{
        closure_async_gen_flags, object_to_string_special_tag, unbox_primitive,
    };
    match h.kind() {
        Some(CellKind::Proxy) => ValueKind::Proxy,
        Some(CellKind::Promise) => ValueKind::Promise,
        Some(CellKind::WeakRef) => ValueKind::WeakRef,
        Some(CellKind::Closure) => match closure_async_gen_flags(vm, value.as_ptr().unwrap()) {
            (true, false) => ValueKind::AsyncFunction,
            (false, true) => ValueKind::GeneratorFunction,
            (true, true) => ValueKind::AsyncGeneratorFunction,
            (false, false) => ValueKind::Other,
        },
        Some(CellKind::RegExp) => ValueKind::RegExp,
        Some(CellKind::Object)
            if vm.shapes.get(h.extra).flags & ibex_vm::shape::SHAPE_FLAG_GENERATOR != 0 =>
        {
            ValueKind::Generator
        }
        Some(CellKind::Object | CellKind::Array) => {
            if let Some(inner) = unbox_primitive(vm, value) {
                return if inner.is_bool() {
                    ValueKind::Boolean
                } else if inner.is_number() {
                    ValueKind::Number
                } else if inner.is_string() {
                    ValueKind::String
                } else if inner.is_symbol() {
                    ValueKind::Symbol
                } else {
                    ValueKind::BigInt
                };
            }
            match object_to_string_special_tag(vm, value) {
                Some("[object Arguments]") => ValueKind::Arguments,
                Some("[object Date]") => ValueKind::Date,
                _ => ValueKind::Other,
            }
        }
        _ => ValueKind::Other,
    }
}

// @ref LLP 0019.003#63-script-contexts — only the owning heap can
// distinguish a user proxy from the transparent reference in the caller.
#[cfg(feature = "builder")]
pub(super) fn context_kind(vm: &mut Vm, _: Value, args: &[Value], _: u16) -> Result<Value, Value> {
    let value = args.first().copied().unwrap_or(Value::UNDEFINED);
    let Some(h) = object_header(vm, value) else {
        return Ok(Value::from_f64(0.0));
    };
    if let Some(kind) = h.kind().and_then(|k| collection_kind(vm, value, k)) {
        return Ok(Value::from_f64(kind as i32 as f64));
    }
    let tag = match value_kind(vm, value, h) {
        ValueKind::Boolean
        | ValueKind::Number
        | ValueKind::String
        | ValueKind::Symbol
        | ValueKind::BigInt => {
            if args.get(1) == Some(&Value::TRUE) {
                return Ok(ibex_vm::es2024_ops::unbox_primitive(vm, value).unwrap());
            }
            ValueKind::BoxedCopy
        }
        kind => kind,
    };
    Ok(Value::from_f64(tag as i32 as f64))
}

fn collection_kind(vm: &Vm, value: Value, kind: ibex_heap::CellKind) -> Option<InspectContainer> {
    use ibex_heap::CellKind;
    use ibex_vm::callbacks::IterKind;
    Some(match kind {
        CellKind::Map => InspectContainer::Map,
        CellKind::Set => InspectContainer::Set,
        CellKind::WeakMap => InspectContainer::WeakMap,
        CellKind::WeakSet => InspectContainer::WeakSet,
        CellKind::Object => match ibex_vm::iter_ops::collection_iterator_kind(vm, value)? {
            IterKind::MapEntries => InspectContainer::MapEntries,
            IterKind::MapKeys | IterKind::MapValues => InspectContainer::MapIterator,
            IterKind::SetEntries => InspectContainer::SetEntries,
            IterKind::SetValues => InspectContainer::SetIterator,
            _ => return None,
        },
        _ => return None,
    })
}

fn inspect_container(vm: &mut Vm, value: Value, detailed: bool, limit: usize) -> Option<InspectContainer> {
    use ibex_heap::{CellHeader, CellKind};
    use ibex_vm::array::{array_get, array_has, array_len};
    use ibex_vm::shape::{PROP_ACCESSOR, PROP_ENUMERABLE};

    let ptr = value.as_ptr().filter(|_| value.is_object())?;
    // SAFETY: the value is a live object argument. Copy its header before
    // examining the shape. No heap references survive this call.
    let header = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    match header.kind()? {
        kind @ (CellKind::Map | CellKind::Set) => collection_kind(vm, value, kind),
        CellKind::Closure | CellKind::NativeFn => Some(InspectContainer::Properties),
        CellKind::Array => {
            let expand = detailed || !ibex_vm::object_es2024::aux_props_of(vm, ptr).is_null()
                || ibex_vm::es2024_ops::prototype_of(vm, value) != vm.roots.intrinsics.array_proto
                || (0..array_len(vm, ptr).min(limit))
                    .any(|i| !array_has(vm, ptr, i) || array_get(vm, ptr, i).is_object());
            expand.then_some(InspectContainer::Properties)
        }
        CellKind::Object => {
            if vm.shapes.is_iterator(header.extra) {
                return collection_kind(vm, value, CellKind::Object);
            }
            if ibex_vm::es2024_ops::object_to_string_special_tag(vm, value).is_some() {
                return None;
            }
            if detailed {
                return Some(InspectContainer::Properties);
            }
            for (atom, desc) in vm.shapes.own_keys_in_order(header.extra) {
                if desc.attrs & PROP_ENUMERABLE == 0 || vm.roots.atoms.is_internal_atom(atom) {
                    continue;
                }
                if vm.roots.atoms.symbol_for_atom(atom).is_some()
                    || vm.roots.atoms.get_str(atom) == "__proto__"
                    || desc.attrs & PROP_ACCESSOR == 0
                        && ibex_vm::object::read_own_slot(vm, ptr, desc.slot).is_object()
                {
                    return Some(InspectContainer::Properties);
                }
            }
            None
        }
        _ => None,
    }
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — resolve the caller in its original source file.
#[cfg(feature = "builder")]
pub(super) type ExpressionFinder = for<'a> fn(&'a str, &str, u32, u32) -> Option<&'a str>;

// @ref LLP 0019.003#63-script-contexts — a suspended caller can live
// on another thread. Resolve metadata there, without passing VM values.
pub(super) struct Site {
    frame: ibex_vm::inspect_hooks::ResolvedFrame,
    source_url: Option<String>,
    expression: Option<String>,
    construct: bool,
    toplevel: bool,
}

pub(super) fn capture(
    vm: &Vm,
    span: std::ops::Range<usize>,
    count: usize,
    #[cfg(feature = "builder")] mut expression: Option<ExpressionFinder>,
) -> Vec<Site> {
    let mut frames = Vec::new();
    vm.capture_raw_stack(&mut frames);
    let top = vm.live_stack_depth();
    let mut sites = Vec::new();
    let mut wrapper = None;
    #[cfg(feature = "builder")]
    let contexts = super::native_state::NativeState::get(vm).map(|s| &s.contexts);
    for (depth, raw) in frames.into_iter().rev().enumerate() {
        let index = top - depth - 1;
        if index < span.start || sites.len() >= count {
            break;
        }
        if index >= span.end {
            continue;
        }
        #[cfg(feature = "builder")]
        if let Some(state) = contexts {
            state.append_callback(index + 1, &mut sites, count);
            if sites.len() >= count {
                break;
            }
        }
        if wrapper.take() == Some(raw.mod_id) {
            continue;
        }
        let mut frame = vm.resolve_frame(raw);
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — these
        // resumable helpers have no source span. They must not consume
        // a stackTraceLimit slot or reach user source map consumers.
        if frame.line == 0 {
            match frame.fn_name.as_str() {
                // On first entry the driver has already supplied this
                // function's position. The caller of AsyncRun is its
                // wrapper. Resumed continuations have no such caller.
                "<async_run>" => {
                    wrapper = Some(raw.mod_id);
                    continue;
                }
                "<async_step>" | "<async_executor>" | "<async_fulfilled>"
                | "<async_rejected>" | "<async_gen_run>" | "<async_gen_executor>"
                | "<async_gen_step>" | "<mod_run_dep>" | "<mod_import_lazy>"
                | "<mod_resolve_ns>" | "<ibex-module-graph>" => continue,
                _ => {}
            }
        }
        #[cfg(feature = "builder")]
        if contexts.is_some_and(|state| state.is_bridge(raw.mod_id, &frame.fn_name)) {
            continue;
        }
        if let Some(file) = vm.modules[raw.mod_id as usize].view().debug_func_source_file(raw.fn_id) {
            frame.source_file = file;
        }
        #[cfg(feature = "builder")]
        let source_url = contexts.and_then(|c| c.filenames.get(&raw.mod_id))
            .map(|file| std::mem::replace(&mut frame.source_file, file.clone()));
        // @ref LLP 0019.003#33-assertions — only the first application
        // call can supply the text of a failed assertion.
        #[cfg(feature = "builder")]
        let text = if frame.source_file.is_empty() {
            None
        } else {
            expression.take().and_then(|find| {
                let text = vm.frame_source(raw)?;
                find(text, &frame.source_file, frame.line, frame.col).map(str::to_owned)
            })
        };
        #[cfg(not(feature = "builder"))]
        let (source_url, text) = (None, None);
        let receiver = vm.roots.frames[index].this_val;
        sites.push(Site {
            frame, source_url, expression: text,
            construct: ibex_vm::stack_trace::is_constructor_frame(vm, index),
            toplevel: receiver.is_undefined() || receiver.is_null()
                || receiver.as_ptr() == Some(vm.roots.intrinsics.global_obj),
        });
    }
    sites
}

pub(super) fn call_sites(
    vm: &mut Vm,
    count: usize,
    skip: Option<Value>,
    structured: bool,
    #[cfg(feature = "builder")] expression: Option<ExpressionFinder>,
) -> Result<Value, Value> {
    use ibex_heap::ElementsKind;
    use ibex_value::HeapPtr32;
    use ibex_vm::array::{alloc_array, array_push};

    // Compare closures before allocating. The default skip omits the
    // getCallSites or captureStackTrace wrapper.
    let live = &vm.roots.frames[..vm.live_stack_depth()];
    let end = match skip {
        None => Some(live.len().saturating_sub(1)),
        Some(ctor) => live.iter().rposition(|f| f.closure == ctor),
    };
    #[cfg(feature = "builder")]
    let sites = end.map_or_else(Vec::new, |end| {
        super::script_context::capture_stack(vm, end, count, expression)
    });
    #[cfg(not(feature = "builder"))]
    let sites = capture(vm, 0..end.unwrap_or(0), count);
    let arr = alloc_array(vm, sites.len(), ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Cannot allocate call sites"))?;
    let root = vm.push_root(Value::from_object(arr));
    let result = (|| {
        for Site {frame, source_url, expression, construct, toplevel} in sites {
            let obj = alloc_object_with_proto(vm, HeapPtr32::NULL, 6)
                .map_err(|_| throw_io(vm, "Cannot allocate call site"))?;
            let site = vm.push_root(Value::from_object(obj));
            if structured {
                if let Some(url) = source_url {
                    let url = alloc_str_val(vm, &url)?;
                    set_prop(vm, site, "sourceURL", url)?;
                }
                set_prop(vm, site, "construct", Value::from_bool(construct))?;
                set_prop(vm, site, "toplevel", Value::from_bool(toplevel))?;
            }
            if let Some(text) = expression {
                let value = alloc_str_val(vm, &text)?;
                set_prop(vm, site, "expression", value)?;
            }
            let name = match frame.fn_name.as_str() {
                "<module>" | "<anonymous>" | "<ibex-module-graph>" => "",
                name => name,
            };
            let id = frame.mod_id.to_string();
            for (key, val) in [
                ("functionName", name),
                ("scriptId", &id),
                ("scriptName", &frame.source_file),
            ] {
                let string = alloc_str_val(vm, val)?;
                set_prop(vm, site, key, string)?;
            }
            for (key, n) in [
                ("lineNumber", frame.line),
                ("columnNumber", frame.col),
                ("column", frame.col),
            ] {
                set_prop(vm, site, key, Value::from_f64(n as f64))?;
            }
            let ptr = vm.root_at(root).as_ptr().unwrap();
            array_push(vm, ptr, vm.root_at(site))
                .map_err(|_| throw_io(vm, "Cannot store call site"))?;
            vm.pop_roots(site);
        }
        Ok(vm.root_at(root))
    })();
    vm.pop_roots(root);
    result
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — measure the process separately from the VM budget.
fn resident_bytes() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::uninit();
        let size = std::mem::size_of::<libc::proc_taskinfo>() as i32;
        // SAFETY: the kernel writes this exact structure for PROC_PIDTASKINFO.
        // Only read the result after a complete write.
        unsafe {
            let n = libc::proc_pidinfo(
                libc::getpid(), libc::PROC_PIDTASKINFO, 0, info.as_mut_ptr().cast(), size,
            );
            (n == size).then(|| info.assume_init().pti_resident_size)
        }
    }
    #[cfg(target_os = "linux")]
    {
        let text = std::fs::read_to_string("/proc/self/status").ok()?;
        let rss = text.lines().find_map(|s| s.strip_prefix("VmRSS:"))?;
        rss.split_whitespace().next()?.parse::<u64>().ok()?.checked_mul(1024)
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    None
}

pub fn dispatch_proc(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    match op {
        OP_RSS => Ok(Value::from_f64(resident_bytes().unwrap_or(0) as f64)),
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — use the actual VM budget for cache sizing.
        OP_HEAP_STATS => {
            let used = vm.heap.charged_bytes();
            let limit = vm.heap.max_heap_bytes;
            let external = vm.heap.external_bytes();
            let available = limit.saturating_sub(used);
            // Capture all region counters before any result allocation can collect.
            let (old_used, old_size) = vm.heap.old_space_usage();
            let spaces = args.first().and_then(|v| v.as_bool()) == Some(true);
            let fields: &[_] = if spaces {
                &[
                    ("available", available),
                    ("template", vm.heap.template_ptr as usize),
                    ("templateSize", vm.heap.nursery_start as usize),
                    ("young", (vm.heap.nursery_ptr - vm.heap.nursery_start) as usize),
                    ("youngSize", (vm.heap.nursery_end - vm.heap.nursery_start) as usize),
                    ("youngTouched", vm.heap.nursery_dirty_bytes()),
                    ("old", old_used),
                    ("oldSize", old_size),
                ]
            } else {
                &[
                    ("heap_size_limit", limit),
                    ("used_heap_size", used),
                    ("total_available_size", available),
                    ("external_memory", external),
                ]
            };
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, fields.len() as u16)
                .map_err(|_| throw_io(vm, "Cannot allocate heap statistics"))?;
            let root = vm.push_root(Value::from_object(obj));
            let result = (|| {
                for &(key, bytes) in fields {
                    set_prop(vm, root, key, Value::from_f64(bytes as f64))?;
                }
                Ok(vm.root_at(root))
            })();
            vm.pop_roots(root);
            result
        }
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — comparing the backing bytes already covered every index.
        OP_VIEW_NAMES => {
            let mut names = Vec::new();
            if let Some(ptr) = args.first().filter(|v| v.is_object()).and_then(|v| v.as_ptr()) {
                let props = ibex_vm::object_es2024::aux_props_of(vm, ptr);
                if !props.is_null() {
                    // SAFETY: aux_props_of returns an ordinary object. No GC before copying the names.
                    let shape = unsafe { (*(vm.heap.ptr_to_raw(props) as *const ibex_heap::ObjectCell)).header.extra };
                    for (atom, _) in vm.shapes.own_keys_in_order(shape) {
                        if !vm.roots.atoms.is_hidden_atom(atom) {
                            names.push(vm.roots.atoms.get_str(atom).to_owned());
                        }
                    }
                }
            }
            alloc_str_array(vm, &names)
        }
        OP_ASYNC_CONTEXT => {
            let dispatch = args.first().copied().unwrap_or(Value::UNDEFINED);
            ibex_vm::promise::set_async_context(vm, dispatch)
                .map_err(|_| throw_io(vm, "Cannot capture async context"))?;
            Ok(Value::UNDEFINED)
        }
        OP_CALL_SITES => call_sites(
            vm,
            args.first()
                .and_then(|v| v.as_f64())
                .unwrap_or(10.)
                .clamp(0., 200.) as usize,
            args.get(1).copied().filter(|v| v.is_object()),
            args.get(2).and_then(|v| v.as_bool()).unwrap_or(false),
            #[cfg(feature = "builder")]
            None,
        ),
        OP_GET_ARGV => {
            let argv = CLI_ARGV.with(|c| c.borrow().clone());
            alloc_str_array(vm, &argv)
        }
        OP_TIME_ZONE => {
            // Worker copies of process.env are private. SHARE_ENV writes
            // reach the process-wide zone, including existing script contexts.
            #[cfg(feature = "workers")]
            if super::workers::is_worker() && args.get(1).and_then(|v| v.as_bool()) != Some(true) {
                return Ok(Value::UNDEFINED);
            }
            let name = args.first().filter(|v| v.is_string()).map(|&v| vm.format_value(v));
            super::time_zone::update(vm, name.as_deref());
            Ok(Value::UNDEFINED)
        }
        OP_ENV_NAMES_EQUAL => {
            let [a, b, ..] = args else {
                return Ok(Value::from_bool(false));
            };
            let a = to_string_val(vm, *a)?;
            let b = to_string_val(vm, *b)?;
            #[cfg(windows)]
            {
                use windows_sys::Win32::Globalization::{CSTR_EQUAL, CompareStringOrdinal};
                let a: Vec<_> = a.encode_utf16().collect();
                let b: Vec<_> = b.encode_utf16().collect();
                // Both buffers live through the call and lengths count UTF-16 units.
                let order = unsafe {
                    CompareStringOrdinal(a.as_ptr(), a.len() as i32, b.as_ptr(), b.len() as i32, 1)
                };
                Ok(Value::from_bool(order == CSTR_EQUAL))
            }
            #[cfg(not(windows))]
            Ok(Value::from_bool(a == b))
        }
        OP_GET_ENV_PAIRS => {
            let mut pairs = Vec::new();
            let policy = crate::capabilities::current();
            for (k, v) in env::vars_os() {
                let Ok(k) = k.into_string() else { continue };
                if policy.as_ref().is_some_and(|p| !p.allows_env(&k)) {
                    continue;
                }
                let Ok(v) = v.into_string() else { continue };
                #[cfg(unix)]
                if matches!(k.as_str(), "NODE_CHANNEL_FD" | "NODE_CHANNEL_SERIALIZATION_MODE") {
                    continue;
                }
                pairs.push(k);
                pairs.push(v);
            }
            alloc_str_array(vm, &pairs)
        }
        OP_CWD => {
            let cwd = env::current_dir().map_err(|e| throw_errno(vm, &e, "uv_cwd", None))?;
            alloc_str_val(vm, &cwd.to_string_lossy())
        }
        OP_CHDIR => {
            #[cfg(feature = "workers")]
            if super::workers::is_worker() {
                return Err(throw_io(vm, "chdir is unavailable in workers"));
            }
            let dir = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            env::set_current_dir(&dir)
                .map_err(|e| throw_errno(vm, &e, "chdir", Some(&dir)))?;
            Ok(Value::UNDEFINED)
        }
        OP_EXIT => {
            let code = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as i32;
            EXPLICIT_EXIT.with(|c| *c.borrow_mut() = Some(code));
            #[cfg(feature = "workers")]
            if super::workers::is_worker() {
                vm.interrupt_handle().unwrap().request_abort();
                return Err(throw_io(vm, "Worker exited"));
            }
            let embedded_exit = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .map(|cfg| cfg.on_exit.clone())
            });
            if let Some(hook_opt) = embedded_exit {
                if let Some(hook) = hook_opt {
                    hook(code);
                }
                return Err(throw_io(vm, "__ibex_embedded_exit"));
            }
            let _ = EVENT_LOOP.try_with(|el| {
                if let Ok(mut el) = el.try_borrow_mut() {
                    el.shutdown_network();
                }
            });
            // Explicit process.exit bypasses the source VM's destructors.
            #[cfg(feature = "builder")]
            super::source_loader::flush_compile_cache(vm);
            restore_tty_on_exit();
            let _ = io::stdout().flush();
            let _ = io::stderr().flush();
            std::process::exit(code);
        }
        OP_STDOUT_WRITE => {
            let bytes = extract_bytes(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let sink = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .and_then(|cfg| cfg.output_sink.clone())
            });
            if let Some(sink) = sink {
                sink(false, &bytes);
                return Ok(Value::TRUE);
            }
            let mut out = io::stdout().lock();
            match out.write_all(&bytes).and_then(|()| out.flush()) {
                Ok(()) => Ok(Value::TRUE),
                Err(e) if e.kind() == io::ErrorKind::BrokenPipe
                    && EMBEDDED_CONFIG.with(|c| c.borrow().is_none()) => std::process::exit(0),
                Err(e) => Err(throw_errno(vm, &e, "write", None)),
            }
        }
        OP_STDERR_WRITE => {
            let bytes = extract_bytes(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
            let sink = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .and_then(|cfg| cfg.output_sink.clone())
            });
            if let Some(sink) = sink {
                sink(true, &bytes);
                return Ok(Value::TRUE);
            }
            let mut err = io::stderr().lock();
            let _ = err.write_all(&bytes).and_then(|()| err.flush());
            Ok(Value::TRUE)
        }
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — match
        // the internal slot without looking up Symbol.toStringTag.
        OP_COLLECTION => {
            let value = args.first().copied().unwrap_or(Value::UNDEFINED);
            if args.get(1) == Some(&Value::TRUE) {
                if let Some(it) = ibex_web_core::url_api::copy_query_iterator(vm, value)? {
                    return Ok(it);
                }
                return ibex_vm::iter_ops::copy_collection_iterator(vm, value)
                    .map(|v| v.unwrap_or(Value::UNDEFINED))
                    .map_err(|_| throw_io(vm, "Cannot preview collection iterator"));
            }
            let kind = object_header(vm, value).and_then(|h| h.kind());
            let id = kind.and_then(|k| collection_kind(vm, value, k)).map_or(0, |k| k as u8);
            Ok(Value::from_f64(id as f64))
        }
        OP_VALUE_KIND => {
            let value = args.first().copied().unwrap_or(Value::UNDEFINED);
            let kind = object_header(vm, value).map_or(ValueKind::Other, |h| value_kind(vm, value, h));
            Ok(Value::from_f64(kind as i32 as f64))
        }
        OP_IS_EXTERNAL => {
            #[cfg(all(feature = "node-api", any(target_os = "macos", target_os = "linux")))]
            if let Some(&value) = args.first()
                && value.is_object()
                && super::node_api::owns_external(vm, value)
            {
                return Ok(Value::TRUE);
            }
            Ok(Value::FALSE)
        }
        OP_IS_PROXY => {
            let value = args.first().copied().unwrap_or(Value::UNDEFINED);
            Ok(Value::from_bool(ibex_vm::proxy::is_proxy(vm, value)))
        }
        OP_NATIVE_ERROR => {
            let value = args.first().copied().unwrap_or(Value::UNDEFINED);
            Ok(Value::from_bool(
                ibex_vm::es2024_ops::object_to_string_special_tag(vm, value) == Some("[object Error]"),
            ))
        }
        // @ref LLP 0019.003#3-built-in-identity-and-discovery — only an
        // explicit data-property hook opts a value into JS formatting.
        OP_INSPECT_HOOK => {
            let Some(sym) = args.get(1).and_then(|v| v.as_symbol()) else {
                return Ok(Value::UNDEFINED);
            };
            let key = vm.roots.atoms.intern_symbol(sym);
            Ok(ibex_vm::inspect_fmt::read_data_prop_inert(vm, args[0], key)
                .unwrap_or(Value::UNDEFINED))
        }
        // @ref LLP 0014.000#24-shared-cycle-safe-formatter-inspect_fmtrs-shapetable-type-sketches--complete-console
        // Keep inspection inert and bounded even when Node options request unlimited output.
        OP_INSPECT => {
            let limit = |index: usize, default: usize, max: usize| {
                args.get(index)
                    .and_then(|v| v.as_f64())
                    .map_or(default, |n| (n as usize).min(max))
            };
            let opts = ibex_vm::InspectFormatOptions {
                max_depth: limit(1, 3, 64),
                color: args.get(2).and_then(|v| v.as_bool()).unwrap_or(false),
                max_array_items: limit(3, 100, 10_000),
                max_collection_items: limit(3, 100, 10_000),
                max_string_len: limit(4, 10_000, 32_768),
                ..Default::default()
            };
            let value = args.first().copied().unwrap_or(Value::UNDEFINED);
            // The optional result slot requests a standalone descriptor walk.
            // Otherwise return the regular bounded string, including for
            // native objects and opaque proxies.
            if let Some(detailed) = args.get(7).and_then(|v| v.as_bool())
                && let Some(kind) = inspect_container(vm, value, detailed, opts.max_array_items)
            {
                return Ok(Value::from_f64(kind as u8 as f64));
            }
            let layout = ibex_vm::inspect_fmt::InspectLayout {
                break_length: limit(5, 80, opts.max_bytes),
                numeric_separator: args.get(6).and_then(|v| v.as_bool()).unwrap_or(false),
                show_collapsed_array_length: false,
            };
            let text = ibex_vm::inspect_fmt::format_inspect_with_layout(vm, value, &opts, layout);
            alloc_str_val(vm, &text)
        }
        OP_IS_TTY => {
            let fd = args.first().and_then(|v| v.as_f64()).unwrap_or(-1.0) as i32;
            let tty = match fd {
                0 => io::stdin().is_terminal(),
                1 => io::stdout().is_terminal(),
                2 => io::stderr().is_terminal(),
                _ => false,
            };
            Ok(Value::from_bool(tty))
        }
        OP_TTY_SIZE => {
            #[cfg(windows)]
            let (cols, rows) = if crate::capabilities::restricted() {
                (80, 24)
            } else {
                super::windows_console::size().unwrap_or((80, 24))
            };
            #[cfg(not(windows))]
            #[allow(unused_mut)]
            let (mut cols, mut rows) = (80u16, 24u16);
            #[cfg(unix)]
            unsafe {
                let mut ws: libc::winsize = std::mem::zeroed();
                if !crate::capabilities::restricted()
                    && libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, &mut ws) == 0
                    && ws.ws_col > 0
                    && ws.ws_row > 0
                {
                    cols = ws.ws_col;
                    rows = ws.ws_row;
                }
            }
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 2)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let r_o = vm.push_root(Value::from_object(obj));
            let set_res = (|| -> Result<(), Value> {
                set_prop(vm, r_o, "columns", Value::from_f64(cols as f64))?;
                set_prop(vm, r_o, "rows", Value::from_f64(rows as f64))
            })();
            let out = vm.root_at(r_o);
            vm.pop_roots(r_o);
            set_res?;
            Ok(out)
        }
        OP_READ_STDIN_ALL => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow().as_ref().is_none_or(|cfg| cfg.allow_stdin)
            });
            if !allow {
                return alloc_u8_array(vm, Vec::new());
            }
            let mut buf = Vec::new();
            io::stdin()
                .read_to_end(&mut buf)
                .map_err(|e| throw_errno(vm, &e, "read", None))?;
            alloc_u8_array(vm, buf)
        }
        OP_PID => Ok(Value::from_f64(std::process::id() as f64)),
        // Read live IDs so a snapshot never captures its builder's process identity.
        #[cfg(unix)]
        OP_GETUID => Ok(Value::from_f64(unsafe { libc::getuid() } as f64)),
        #[cfg(unix)]
        OP_GETEUID => Ok(Value::from_f64(unsafe { libc::geteuid() } as f64)),
        #[cfg(unix)]
        OP_GETGID => Ok(Value::from_f64(unsafe { libc::getgid() } as f64)),
        #[cfg(unix)]
        OP_GETEGID => Ok(Value::from_f64(unsafe { libc::getegid() } as f64)),
        #[cfg(unix)]
        OP_GETGROUPS => getgroups(vm),
        #[cfg(unix)]
        OP_KILL => {
            // @ref LLP 0019.003#44-child-processes — this is a PID, not
            // a ChildProcess handle. In particular, signal zero probes
            // existence and permissions without sending a signal.
            if EMBEDDED_CONFIG.with(|config| config.borrow().is_some()) {
                return Err(throw_io(vm, "Process signaling unavailable in embedded mode"));
            }
            let int = |index: usize| {
                args.get(index)
                    .and_then(|v| v.as_f64())
                    .filter(|&n| n == (n as i32) as f64)
                    .map(|n| n as i32)
            };
            let (Some(pid), Some(signal)) = (int(0), int(1)) else {
                return Ok(Value::from_f64(-f64::from(libc::EINVAL)));
            };
            // SAFETY: kill takes two integers. The kernel checks permissions.
            let rc = unsafe { libc::kill(pid, signal) };
            let errno = if rc == 0 {
                0
            } else {
                io::Error::last_os_error().raw_os_error().unwrap_or(libc::EIO)
            };
            Ok(Value::from_f64(f64::from(-errno)))
        }
        #[cfg(unix)]
        OP_UMASK => {
            // @ref LLP 0019.001#31-process--tty-ownership-exact-terminal-is-sole-owner — never change a parent's mask.
            if EMBEDDED_CONFIG.with(|config| config.borrow().is_some()) {
                return Err(throw_io(vm, "umask unavailable in embedded mode"));
            }
            let requested = args.first().and_then(|v| v.as_f64());
            // POSIX has no portable read-only query. Serialize our calls and
            // use a restrictive temporary mask so a racing create cannot widen access.
            static UMASK: Mutex<()> = Mutex::new(());
            let _guard = UMASK.lock().unwrap_or_else(|e| e.into_inner());
            let mask = requested.map_or(0o777, |n| n as u32 as libc::mode_t);
            // SAFETY: umask accepts every mode_t and takes no pointers.
            let previous = unsafe { libc::umask(mask) };
            if requested.is_none() {
                unsafe { libc::umask(previous) };
            }
            Ok(Value::from_f64(previous as f64))
        }
        OP_OS_INFO => {
            let platform = match (SNAPSHOT_WINDOWS.get(),env::consts::OS) {
                (Some(true),_)=>"win32",
                (Some(false),"windows")=>"linux",
                (_,os)=>match os {
                "macos" => "darwin",
                "windows" => "win32",
                other => other,
            }};
            let arch = match env::consts::ARCH {
                "aarch64" => "arm64",
                "x86_64" => "x64",
                other => other,
            };
            let limited = crate::capabilities::restricted();
            let homedir = if limited {
                String::new()
            } else {
                env::var("HOME")
                    .or_else(|_| env::var("USERPROFILE"))
                    .unwrap_or_else(|_| "/".to_string())
            };
            let tmpdir = if limited {
                String::new()
            } else {
                env::temp_dir().to_string_lossy().into_owned()
            };
            let eol = if cfg!(windows) { "\r\n" } else { "\n" };
            let obj = alloc_object_with_proto(vm, vm.roots.intrinsics.object_proto, 10)
                .map_err(|_| throw_io(vm, "OOM"))?;
            let r_o = vm.push_root(Value::from_object(obj));
            let set_res = (|| -> Result<(), Value> {
                let s_plat = alloc_str_val(vm, platform)?;
                set_prop(vm, r_o, "platform", s_plat)?;
                let s_arch = alloc_str_val(vm, arch)?;
                set_prop(vm, r_o, "arch", s_arch)?;
                let order = alloc_str_val(vm, if cfg!(target_endian = "little") { "LE" } else { "BE" })?;
                set_prop(vm, r_o, "endianness", order)?;
                set_prop(vm, r_o, "restricted", Value::from_bool(limited))?;
                let parallelism = if limited {
                    1
                } else {
                    std::thread::available_parallelism().map_or(1, |n| n.get())
                };
                set_prop(vm, r_o, "parallelism", Value::from_f64(parallelism as f64))?;
                let version = alloc_str_val(vm, env!("CARGO_PKG_VERSION"))?;
                set_prop(vm, r_o, "ibexVersion", version)?;
                if !limited && EMBEDDED_CONFIG.with(|config| config.borrow().is_none()) {
                    // @ref LLP 0019.003#3-built-in-identity-and-discovery — preserve the
                    // caller's argv[0] separately from the absolute path used for respawn.
                    if let Some(name) = env::args_os().next() {
                        let raw = alloc_str_val(vm, &name.to_string_lossy())?;
                        set_prop(vm, r_o, "argv0", raw)?;
                    }
                    #[cfg(unix)]
                    set_prop(vm, r_o, "ppid", Value::from_f64(unsafe { libc::getppid() } as f64))?;
                }
                set_prop(vm, r_o, "debug", Value::from_bool(cfg!(debug_assertions)))?;
                let s_home = alloc_str_val(vm, &homedir)?;
                set_prop(vm, r_o, "homedir", s_home)?;
                let s_tmp = alloc_str_val(vm, &tmpdir)?;
                set_prop(vm, r_o, "tmpdir", s_tmp)?;
                let s_eol = alloc_str_val(vm, eol)?;
                set_prop(vm, r_o, "eol", s_eol)?;
                let s_host = alloc_str_val(vm, "localhost")?;
                set_prop(vm, r_o, "hostname", s_host)
            })();
            let out = vm.root_at(r_o);
            vm.pop_roots(r_o);
            set_res?;
            Ok(out)
        }
        OP_LOOP_START_MS => Ok(Value::from_f64(
            EVENT_LOOP.with_borrow(|el| el.loop_start_ms.unwrap_or(-1.0)),
        )),
        OP_IDLE_TIME_NS => Ok(Value::from_f64(
            EVENT_LOOP.with_borrow(|el| el.idle.as_nanos() as f64),
        )),
        OP_HR_TIME_NS => {
            let ns = START_INSTANT.with(|c| {
                c.borrow()
                    .map(|t| t.elapsed().as_nanos() as f64)
                    .unwrap_or(0.0)
            });
            Ok(Value::from_f64(ns))
        }
        OP_TIMER_SCHEDULE => {
            let ms = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0).max(0.0) as u64;
            let repeat = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
            let id = EVENT_LOOP.with(|el| el.borrow_mut().schedule_timer(ms, repeat));
            Ok(Value::from_f64(id as f64))
        }
        OP_TIMER_CANCEL => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            EVENT_LOOP.with(|el| el.borrow_mut().cancel_timer(id));
            Ok(Value::UNDEFINED)
        }
        OP_TIMER_SET_REF => {
            let id = args.first().and_then(|v| v.as_f64()).unwrap_or(0.0) as u64;
            let refed = args.get(1).and_then(|v| v.as_bool()).unwrap_or(true);
            EVENT_LOOP.with(|el| el.borrow_mut().set_timer_ref(id, refed));
            Ok(Value::UNDEFINED)
        }
        OP_STDIN_START => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow().as_ref().is_none_or(|cfg| cfg.allow_stdin)
            });
            if allow {
                EVENT_LOOP.with(|el| el.borrow_mut().start_stdin());
            }
            Ok(Value::UNDEFINED)
        }
        OP_STDIN_SET_REF => {
            let refed = args.first().and_then(|v| v.as_bool()).unwrap_or(true);
            EVENT_LOOP.with(|el| el.borrow_mut().set_stdin_ref(refed));
            Ok(Value::UNDEFINED)
        }
        OP_SIGNAL_WATCH => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .is_none_or(|cfg| cfg.install_signal_bridge)
            });
            if allow {
                let sig = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
                let active = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
                EVENT_LOOP.with(|el| el.borrow_mut().set_signal_watch(&sig, active));
            }
            Ok(Value::UNDEFINED)
        }
        OP_STDIN_SET_RAW_MODE => {
            let allow = EMBEDDED_CONFIG.with(|c| {
                c.borrow().as_ref().is_none_or(|cfg| cfg.allow_raw_mode)
            });
            if !allow {
                return Ok(Value::FALSE);
            }
            let raw = args.first().and_then(|v| v.as_bool()).unwrap_or(false);
            #[cfg(unix)]
            {
                if io::stdin().is_terminal() {
                    let mut guard = SAVED_TERMIOS.lock().unwrap();
                    if raw {
                        if guard.is_none() {
                            let mut orig: libc::termios = unsafe { std::mem::zeroed() };
                            if unsafe { libc::tcgetattr(libc::STDIN_FILENO, &mut orig) } == 0 {
                                *guard = Some(orig);
                            }
                        }
                        if let Some(orig) = *guard {
                            let mut mode = orig;
                            unsafe {
                                libc::cfmakeraw(&mut mode);
                                libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &mode);
                            }
                        }
                    } else if let Some(orig) = guard.take() {
                        unsafe {
                            libc::tcsetattr(libc::STDIN_FILENO, libc::TCSANOW, &orig);
                        }
                    }
                }
            }
            #[cfg(windows)]
            let raw = {
                let signals=EMBEDDED_CONFIG.with_borrow(|c|c.as_ref().is_none_or(|cfg|cfg.install_signal_bridge));
                EVENT_LOOP.with_borrow_mut(|el|el.console.set_raw_mode(raw,signals))
            };
            Ok(Value::from_bool(raw))
        }
        OP_TUI_INVALIDATE => {
            let src = match args.first().copied() {
                Some(v) if !v.is_undefined() && !v.is_null() => Some(to_string_val(vm, v)?),
                _ => None,
            };
            let hook = EMBEDDED_CONFIG.with(|c| {
                c.borrow()
                    .as_ref()
                    .and_then(|cfg| cfg.on_invalidate.clone())
            });
            if let Some(hook) = hook {
                hook(src.as_deref());
            }
            Ok(Value::UNDEFINED)
        }
        _ => Ok(Value::UNDEFINED),
    }
}
