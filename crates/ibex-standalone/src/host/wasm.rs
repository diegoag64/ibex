//! @ref LLP 0019.003#62-webassembly — isolated interpreter stores for trusted source files.
use super::{
    ElementsKind, alloc_array, alloc_array_buffer_from_box, alloc_str_array, array_push,
    extract_bytes, run_shim_init, source_loader::NativeState, throw_io,
};
use ibex_heap::{ArrayBufferCell, CellHeader, CellKind, EPT_KIND_BUFFER};
use ibex_value::Value;
use ibex_vm::{
    HostRoot, Vm, VmError, alloc_external_native_fn,
    bigint::{BigIntVal, alloc_bigint, read_bigint},
    coerce::to_string_val,
    register_named_external_native,
};
use std::{any::Any, cell::RefCell, rc::Rc, sync::Arc};
use wasmi::{
    Config, EnforcedLimits, Engine, ExternType, Func, Instance, Memory, Module, ResumableCall,
    ResumableCallHostTrap, Store, StoreLimits, StoreLimitsBuilder, Val, ValType,
};

const MAX_BYTES: usize = 8 << 20;
const MAX_MEMORY: usize = 32 << 20;
const BASE_FUEL: u64 = 100_000_000;

// @ref LLP 0019.003#62-webassembly — allow linear scans of large JS
// inputs while retaining a per-call ceiling independent of memory growth.
fn call_fuel(memory_bytes: usize) -> u64 {
    (memory_bytes as u64 * 128).clamp(BASE_FUEL, 512_000_000)
}

pub(super) fn install(vm: &mut Vm) -> Result<(), VmError> {
    install_with_policy(vm, true)
}

pub(super) fn install_with_policy(vm: &mut Vm, compile: bool) -> Result<(), VmError> {
    // Worker startup needs the constructors before decoding workerData.
    if vm.get_global("WebAssembly").is_object() {
        return Ok(());
    }
    let module = register_named_external_native(vm, "ibex-standalone/wasm", dispatch);
    let host = alloc_external_native_fn(vm, "wasm", module, 0).map_err(|_| VmError::OutOfMemory)?;
    run_shim_init(
        vm,
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_wasm.ibc")),
        &[Value::from_object(host), Value::from_bool(compile)],
    )?;
    Ok(())
}

// The erased destructor keeps interpreter code out of the stub's event loop.
// A JS token is retained by the instance and each of its exported objects.
#[derive(Default)]
pub(super) struct State {
    entries: Vec<(HostRoot, Box<dyn Any>)>,
    allocations: usize,
}

impl State {
    pub(super) fn needs_sweep(&self) -> (bool, bool) {
        (!self.entries.is_empty(), self.allocations >= 32)
    }
}

fn target(vm: &Vm, root: &HostRoot) -> Option<Value> {
    vm.deref_weak_ref(vm.read_host_root(root)?)
}

fn lookup<T: Clone + 'static>(vm: &Vm, owner: Value) -> Option<T> {
    NativeState::get(vm)?
        .wasm
        .entries
        .iter()
        .find_map(|(root, resource)| {
            if target(vm, root) == Some(owner) {
                resource.downcast_ref::<T>().cloned()
            } else {
                None
            }
        })
}

// @ref LLP 0019.003#62-webassembly — the validated module and its ordered
// descriptors are immutable. No store, functions or VM roots cross threads.
pub(super) struct Compiled {
    code: Module,
    fields: Vec<String>,
}

pub(super) fn compiled(vm: &Vm, owner: Value) -> Option<Arc<Compiled>> {
    lookup(vm, owner)
}

#[cfg(feature = "workers")]
pub(super) fn receive(vm: &mut Vm, module: Arc<Compiled>) -> Result<Value, Value> {
    let owner = ibex_vm::object::alloc_object_with_proto(vm, ibex_value::HeapPtr32::NULL, 0)
        .map_err(|_| throw_io(vm, "Cannot allocate WebAssembly module"))?;
    let mut scope = vm.root_scope();
    let root = scope.root(Value::from_object(owner));
    bind(scope.vm(), Value::from_object(owner), module)?;
    Ok(scope.get(root))
}

fn bind(vm: &mut Vm, owner: Value, resource: impl Any) -> Result<(), Value> {
    if NativeState::ensure(vm)?.wasm.entries.len() >= 256 {
        return Err(throw_io(
            vm,
            "Too many live WebAssembly modules and instances",
        ));
    }
    let weak = vm.alloc_weak_ref(owner)?;
    let root = vm.pin_host_root(weak, 0);
    let state = &mut NativeState::get_mut(vm).unwrap().wasm;
    state.entries.push((root, Box::new(resource)));
    state.allocations += 1;
    Ok(())
}

pub(super) fn sweep(vm: &mut Vm) {
    let state = &mut NativeState::get_mut(vm).unwrap().wasm;
    state.allocations = 0;
    let mut entries = std::mem::take(&mut state.entries);
    let mut i = 0;
    while i < entries.len() {
        if target(vm, &entries[i].0).is_none() {
            vm.unpin_host_root(entries.swap_remove(i).0);
        } else {
            i += 1;
        }
    }
    NativeState::get_mut(vm).unwrap().wasm.entries = entries;
}

fn engine() -> Engine {
    let mut config = Config::default();
    config
        .consume_fuel(true)
        .wasm_multi_memory(false)
        .enforced_limits(EnforcedLimits::strict());
    Engine::new(&config)
}

fn scalar(ty: ValType) -> char {
    match ty {
        ValType::I32 => 'i',
        ValType::I64 => 'l',
        ValType::F32 => 'f',
        ValType::F64 => 'd',
        _ => '?',
    }
}

fn kind(ty: &ExternType) -> &'static str {
    match ty {
        ExternType::Func(_) => "function",
        ExternType::Global(_) => "global",
        ExternType::Memory(_) => "memory",
        ExternType::Table(_) => "table",
    }
}

fn describe(module: &Module, bytes: &[u8]) -> Result<Vec<String>, String> {
    let mut fields = Vec::new();
    for import in module.imports() {
        // Keep import signatures private. Module.imports only exposes the kind.
        let signature = match import.ty() {
            ExternType::Func(f) if supported_import(f) => {
                let result: String = f.results().iter().copied().map(scalar).collect();
                format!("function:{result}")
            }
            ExternType::Func(_) => "function:?".into(),
            ty => kind(ty).into(),
        };
        fields.extend([
            "import".into(),
            import.module().into(),
            import.name().into(),
            signature,
        ]);
    }
    // Wasmi's lookup map does not preserve the export section's declaration order.
    for payload in wasmparser::Parser::new(0).parse_all(bytes) {
        if let wasmparser::Payload::ExportSection(exports) = payload.map_err(|e| e.to_string())? {
            for export in exports {
                let export = export.map_err(|e| e.to_string())?;
                let ty = module.get_export(export.name).ok_or("Unknown export")?;
                let signature = match &ty {
                    ExternType::Func(f)
                        if f.results().len() <= 1
                            && f.results().iter().all(|t| scalar(*t) != '?') =>
                    {
                        f.params().iter().copied().map(scalar).collect()
                    }
                    ExternType::Global(g) => format!(
                        "{}{}",
                        scalar(g.content()),
                        if g.mutability().is_mut() { "+" } else { "-" }
                    ),
                    ExternType::Memory(_) => String::new(),
                    ExternType::Table(t) if t.element() == wasmi::RefType::Func => String::new(),
                    _ => "?".into(),
                };
                fields.extend([
                    kind(&ty).into(),
                    export.name.into(),
                    export.index.to_string(),
                    signature,
                ]);
            }
            break;
        }
    }
    Ok(fields)
}

fn supported_import(ty: &wasmi::FuncType) -> bool {
    ty.results().len() <= 1
        && ty
            .params()
            .iter()
            .chain(ty.results())
            .all(|t| scalar(*t) != '?')
}

// @ref LLP 0019.003#62-webassembly — a resumable host error carries owned
// numeric arguments. Neither JS functions nor movable Values enter Wasmi.
#[derive(Debug)]
struct Callback(usize, Vec<Val>);

impl wasmi::errors::HostError for Callback {}
impl std::fmt::Display for Callback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Cannot call JS import {} during WebAssembly start",
            self.0
        )
    }
}

struct Pending {
    trap: ResumableCallHostTrap,
    results: usize,
    fuel: u64,
}

enum Action<'a> {
    Call(&'a str),
    Resume(Pending),
    Grow,
}

enum Step {
    Returned(Option<Val>),
    Suspended(Pending),
}

struct Guest {
    store: Store<StoreLimits>,
    instance: Instance,
    memory: Option<Memory>,
    suspended: Vec<Pending>,
}

impl Guest {
    fn new(module: &Module) -> Result<Self, String> {
        let limits = StoreLimitsBuilder::new()
            .memory_size(MAX_MEMORY)
            .memories(1)
            .instances(1)
            .tables(4)
            .table_elements(65536)
            .build();
        let mut store = Store::new(module.engine(), limits);
        store.limiter(|lim| lim);
        store.set_fuel(BASE_FUEL).map_err(|e| e.to_string())?;
        let mut imports = Vec::new();
        for (index, import) in module.imports().enumerate() {
            let ExternType::Func(ty) = import.ty() else {
                return Err("Unsupported WebAssembly import".into());
            };
            if !supported_import(ty) {
                return Err("Unsupported WebAssembly import signature".into());
            }
            let func = Func::new(&mut store, ty.clone(), move |_, args, _| {
                Err(wasmi::Error::host(Callback(index, args.to_vec())))
            });
            imports.push(func.into());
        }
        let instance = Instance::new(&mut store, module, &imports).map_err(|e| e.to_string())?;
        let memory = instance
            .exports(&store)
            .find_map(|e| e.into_extern().into_memory());
        Ok(Self {
            store,
            instance,
            memory,
            suspended: Vec::new(),
        })
    }
}

type Handle = Rc<RefCell<Guest>>;

fn input(vm: &Vm, val: Value, ty: ValType) -> Result<Val, String> {
    // The JS wrapper already performed ToInt32 / ToNumber / ToBigInt, including
    // any user callbacks, before we borrow the store or its backing buffer.
    match ty {
        ValType::I32 => Ok(Val::I32(val.as_f64().ok_or("Expected i32")? as i32)),
        ValType::F32 => Ok(Val::F32(
            (val.as_f64().ok_or("Expected f32")? as f32).into(),
        )),
        ValType::F64 => Ok(Val::F64(val.as_f64().ok_or("Expected f64")?.into())),
        ValType::I64 if val.is_bigint() => Ok(Val::I64(
            read_bigint(vm, val.as_ptr().unwrap())
                .to_i64_exact()
                .ok_or("Expected i64")?,
        )),
        _ => Err("Unsupported WebAssembly value".into()),
    }
}

fn output(vm: &mut Vm, result: Option<Val>) -> Result<Value, Value> {
    Ok(match result {
        None => Value::UNDEFINED,
        Some(Val::I32(n)) => Value::from_f64(n as f64),
        Some(Val::F32(n)) => Value::from_f64(n.to_float() as f64),
        Some(Val::F64(n)) => Value::from_f64(n.to_float()),
        Some(Val::I64(n)) => alloc_bigint(vm, &BigIntVal::from_i64(n))
            .map_err(|_| throw_io(vm, "Cannot allocate i64 result"))?,
        _ => return Err(throw_io(vm, "Unsupported WebAssembly result")),
    })
}

fn writable(vm: &mut Vm, buffer: Value) -> Option<&mut [u8]> {
    let ptr = buffer.as_ptr().filter(|_| buffer.is_object())?;
    // SAFETY: check the cell before reading its buffer handle. Resolve only
    // non-shared writable storage. No VM call or GC while the slice is live.
    unsafe {
        let raw = vm.heap.ptr_to_raw(ptr);
        if (*(raw as *const CellHeader)).kind() != Some(CellKind::ArrayBuffer) {
            return None;
        }
        let handle = (*(raw as *const ArrayBufferCell)).ept_handle;
        vm.heap.ept.resolve_slice_mut(handle, EPT_KIND_BUFFER)
    }
}

fn callback_args(vm: &mut Vm, pending: &Pending) -> Result<Value, Value> {
    let cb = pending
        .trap
        .host_error()
        .downcast_ref::<Callback>()
        .ok_or_else(|| throw_io(vm, "Unexpected WebAssembly suspension"))?;
    let array = alloc_array(vm, cb.1.len() + 1, ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Cannot allocate WebAssembly callback"))?;
    let root = vm.push_root(Value::from_object(array));
    for arg in std::iter::once(Val::I32(cb.0 as i32)).chain(cb.1.iter().cloned()) {
        let value = output(vm, Some(arg)).inspect_err(|_| vm.pop_roots(root))?;
        let ptr = vm.root_at(root).as_ptr().unwrap();
        array_push(vm, ptr, value).map_err(|_| {
            vm.pop_roots(root);
            throw_io(vm, "Cannot allocate WebAssembly argument")
        })?;
    }
    let value = vm.root_at(root);
    vm.pop_roots(root);
    Ok(value)
}

fn run(
    vm: &Vm,
    store: &mut Store<StoreLimits>,
    instance: Instance,
    action: Action<'_>,
    args: &[Value],
    fuel: u64,
) -> Result<Step, String> {
    let mut slot = [Val::I32(0)];
    let (call, results) = match action {
        Action::Call(name) => {
            store.set_fuel(fuel).map_err(|e| e.to_string())?;
            let f = instance.get_func(&*store, name).ok_or("Missing export")?;
            let ty = f.ty(&*store);
            let count = ty.results().len();
            if ty.params().len() != args.len() || count > 1 {
                return Err("Unsupported function signature".into());
            }
            let params = args
                .iter()
                .zip(ty.params())
                .map(|(v, t)| input(vm, *v, *t))
                .collect::<Result<Vec<_>, _>>()?;
            (
                f.call_resumable(&mut *store, &params, &mut slot[..count]),
                count,
            )
        }
        Action::Resume(frame) => {
            // A nested call may have changed the store's fuel counter.
            store.set_fuel(frame.fuel).map_err(|e| e.to_string())?;
            let ty = frame.trap.host_func().ty(&*store);
            let values = args
                .iter()
                .zip(ty.results())
                .map(|(v, t)| input(vm, *v, *t))
                .collect::<Result<Vec<_>, _>>()?;
            (
                frame
                    .trap
                    .resume(&mut *store, &values, &mut slot[..frame.results]),
                frame.results,
            )
        }
        Action::Grow => unreachable!(),
    };
    match call.map_err(|e| e.to_string())? {
        ResumableCall::Finished => Ok(Step::Returned((results == 1).then(|| slot[0].clone()))),
        ResumableCall::HostTrap(trap) => Ok(Step::Suspended(Pending {
            trap,
            results,
            fuel: store.get_fuel().map_err(|e| e.to_string())?,
        })),
        ResumableCall::OutOfFuel(_) => Err("WebAssembly ran out of fuel".into()),
    }
}

// No borrowed JS pointers enter Wasmi. For an exposed memory, copy only at
// boundaries. Write back even on trap, and detach the old view on growth.
fn execute(
    vm: &mut Vm,
    guest: &mut Guest,
    buffer: Value,
    action: Action<'_>,
    args: &[Value],
) -> Result<Step, String> {
    let Guest {
        store,
        instance,
        memory,
        ..
    } = guest;
    let memory = *memory;
    if !buffer.is_undefined() {
        let mem = memory.ok_or("Missing memory")?;
        let data = writable(vm, buffer).ok_or("Detached memory")?;
        let dest = mem.data_mut(&mut *store);
        if data.len() != dest.len() {
            return Err("Memory size mismatch".into());
        }
        dest.copy_from_slice(data);
    }
    let before = memory.map(|mem| mem.data_size(&*store));
    let growing = matches!(action, Action::Grow);
    let result = if !growing {
        run(
            vm,
            store,
            *instance,
            action,
            args,
            call_fuel(before.unwrap_or_default()),
        )
    } else {
        let delta = args
            .first()
            .and_then(|v| v.as_f64())
            .ok_or("Expected page count")?;
        let old = memory
            .ok_or("Missing memory")?
            .grow(&mut *store, delta as u64)
            .map_err(|e| e.to_string())?;
        Ok(Step::Returned(Some(Val::I32(old as i32))))
    };
    if let Some(mem) = memory
        && !buffer.is_undefined()
    {
        let source = mem.data(&*store);
        if growing || Some(source.len()) != before {
            vm.detach_array_buffer(buffer).map_err(|e| e.to_string())?;
        } else {
            writable(vm, buffer)
                .ok_or("Detached memory")?
                .copy_from_slice(source);
        }
    }
    result
}

fn dispatch(vm: &mut Vm, _: Value, args: &[Value], _: u16) -> Result<Value, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let op = arg(0).as_f64().unwrap_or(-1.0) as i32;
    let owner = arg(1);
    if op == 0 || op == 1 {
        let bytes = extract_bytes(vm, arg(2))?;
        if bytes.len() > MAX_BYTES {
            return Err(throw_io(vm, "WebAssembly module too large"));
        }
        if op == 0 {
            return Ok(Value::from_bool(
                Module::validate(&engine(), &bytes).is_ok(),
            ));
        }
        let module = Module::new(&engine(), &bytes).map_err(|e| throw_io(vm, &e.to_string()))?;
        let fields = describe(&module, &bytes).map_err(|e| throw_io(vm, &e))?;
        let shared = Arc::new(Compiled {
            code: module,
            fields,
        });
        bind(vm, owner, shared.clone())?;
        return alloc_str_array(vm, &shared.fields);
    }
    if op == 10 {
        let source = arg(2);
        let module = compiled(vm, if source.is_undefined() { owner } else { source })
            .ok_or_else(|| throw_io(vm, "Unknown module"))?;
        if !source.is_undefined() {
            bind(vm, owner, module.clone())?;
        }
        return alloc_str_array(vm, &module.fields);
    }
    if op == 2 {
        let module = compiled(vm, arg(2)).ok_or_else(|| throw_io(vm, "Unknown module"))?;
        let guest = Guest::new(&module.code).map_err(|e| throw_io(vm, &e))?;
        bind(vm, owner, Rc::new(RefCell::new(guest)))?;
        return Ok(Value::UNDEFINED);
    }
    let handle = lookup::<Handle>(vm, owner).ok_or_else(|| throw_io(vm, "Unknown instance"))?;
    let mut guest = handle.borrow_mut();
    if op == 4 {
        let memory = guest.memory.ok_or_else(|| throw_io(vm, "Missing memory"))?;
        let data = memory.data(&guest.store).to_vec().into_boxed_slice();
        return alloc_array_buffer_from_box(vm, data)
            .map(Value::from_object)
            .map_err(|_| throw_io(vm, "Cannot allocate WebAssembly memory"));
    }
    let result = if op == 5 {
        execute(vm, &mut guest, arg(3), Action::Grow, &[arg(2)])
    } else if op == 7 || op == 8 {
        let frame = guest
            .suspended
            .pop()
            .ok_or_else(|| throw_io(vm, "No suspended WebAssembly call"))?;
        if op == 8 {
            return Ok(Value::UNDEFINED);
        }
        execute(vm, &mut guest, arg(3), Action::Resume(frame), &[arg(4)])
    } else if arg(2).is_string() {
        let name = to_string_val(vm, arg(2))?;
        if op == 3 && args.len() >= 4 {
            execute(vm, &mut guest, arg(3), Action::Call(&name), &args[4..])
        } else if op == 9 {
            let table = guest
                .instance
                .get_table(&guest.store, &name)
                .ok_or_else(|| throw_io(vm, "Unknown table"))?;
            let old = if args.len() == 3 {
                table.size(&guest.store)
            } else {
                let count = arg(3)
                    .as_f64()
                    .ok_or_else(|| throw_io(vm, "Expected table size"))?;
                table
                    .grow(
                        &mut guest.store,
                        count as u64,
                        wasmi::Ref::Func(wasmi::Nullable::Null),
                    )
                    .map_err(|e| throw_io(vm, &e.to_string()))?
            };
            return Ok(Value::from_f64(old as f64));
        } else if op == 6 {
            let global = guest
                .instance
                .get_global(&guest.store, &name)
                .ok_or_else(|| throw_io(vm, "Unknown global"))?;
            if args.len() == 3 {
                Ok(Step::Returned(Some(global.get(&guest.store))))
            } else {
                let ty = global.ty(&guest.store).content();
                input(vm, arg(3), ty).and_then(|v| {
                    global
                        .set(&mut guest.store, v)
                        .map(|_| Step::Returned(None))
                        .map_err(|e| e.to_string())
                })
            }
        } else {
            Err("Invalid WebAssembly operation".into())
        }
    } else {
        Err("Expected an export name".into())
    };
    match result.map_err(|e| throw_io(vm, &e))? {
        Step::Returned(value) => output(vm, value),
        Step::Suspended(frame) => {
            let args = callback_args(vm, &frame)?;
            guest.suspended.push(frame);
            Ok(args)
        }
    }
}
