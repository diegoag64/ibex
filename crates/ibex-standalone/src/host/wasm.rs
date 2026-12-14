//! @ref LLP 0019.003#62-webassembly — isolated interpreter stores for trusted source files.
use super::{
    alloc_array_buffer_from_box, alloc_str_array, extract_bytes, run_shim_init,
    source_loader::NativeState, throw_io,
};
use ibex_heap::{ArrayBufferCell, CellHeader, CellKind, EPT_KIND_BUFFER};
use ibex_value::Value;
use ibex_vm::{
    HostRoot, Vm, VmError, alloc_external_native_fn,
    bigint::{BigIntVal, alloc_bigint, read_bigint},
    coerce::to_string_val,
    register_named_external_native,
};
use std::{any::Any, cell::RefCell, rc::Rc};
use wasmi::{
    Config, EnforcedLimits, Engine, ExternType, Instance, Memory, Module, Store, StoreLimits,
    StoreLimitsBuilder, Val, ValType,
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
    let module = register_named_external_native(vm, "ibex-standalone/wasm", dispatch);
    let host = alloc_external_native_fn(vm, "wasm", module, 0).map_err(|_| VmError::OutOfMemory)?;
    run_shim_init(
        vm,
        include_bytes!(concat!(env!("OUT_DIR"), "/cli_wasm.ibc")),
        &[Value::from_object(host)],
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
        fields.extend([
            "import".into(),
            import.module().into(),
            import.name().into(),
            kind(import.ty()).into(),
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

struct Guest {
    store: Store<StoreLimits>,
    instance: Instance,
    memory: Option<Memory>,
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
        let instance = Instance::new(&mut store, module, &[]).map_err(|e| e.to_string())?;
        let memory = instance
            .exports(&store)
            .find_map(|e| e.into_extern().into_memory());
        Ok(Self {
            store,
            instance,
            memory,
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

// No borrowed JS pointers enter Wasmi. For an exposed memory, copy only at
// boundaries. Write back even on trap, and detach the old view on growth.
fn execute(
    vm: &mut Vm,
    guest: &mut Guest,
    buffer: Value,
    name: Option<&str>,
    args: &[Value],
) -> Result<Option<Val>, String> {
    let Guest {
        store,
        instance,
        memory,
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
    store
        .set_fuel(call_fuel(before.unwrap_or_default()))
        .map_err(|e| e.to_string())?;
    let result = if let Some(name) = name {
        let f = instance.get_func(&*store, name).ok_or("Missing export")?;
        let ty = f.ty(&*store);
        if ty.params().len() != args.len() || ty.results().len() > 1 {
            return Err("Unsupported function signature".into());
        }
        let params = args
            .iter()
            .zip(ty.params())
            .map(|(v, t)| input(vm, *v, *t))
            .collect::<Result<Vec<_>, _>>()?;
        let mut slot = [Val::I32(0)];
        f.call(&mut *store, &params, &mut slot[..ty.results().len()])
            .map(|_| (!ty.results().is_empty()).then(|| slot[0].clone()))
            .map_err(|e| e.to_string())
    } else {
        let delta = args
            .first()
            .and_then(|v| v.as_f64())
            .ok_or("Expected page count")?;
        let old = memory
            .ok_or("Missing memory")?
            .grow(&mut *store, delta as u64)
            .map_err(|e| e.to_string())?;
        Ok(Some(Val::I32(old as i32)))
    };
    if let Some(mem) = memory
        && !buffer.is_undefined()
    {
        let source = mem.data(&*store);
        if name.is_none() || Some(source.len()) != before {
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
        bind(vm, owner, module)?;
        return alloc_str_array(vm, &fields);
    }
    if op == 2 {
        let module = lookup::<Module>(vm, arg(2)).ok_or_else(|| throw_io(vm, "Unknown module"))?;
        let guest = Guest::new(&module).map_err(|e| throw_io(vm, &e))?;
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
        execute(vm, &mut guest, arg(3), None, &[arg(2)])
    } else if arg(2).is_string() {
        let name = to_string_val(vm, arg(2))?;
        if op == 3 && args.len() >= 4 {
            execute(vm, &mut guest, arg(3), Some(&name), &args[4..])
        } else if op == 6 {
            let global = guest
                .instance
                .get_global(&guest.store, &name)
                .ok_or_else(|| throw_io(vm, "Unknown global"))?;
            if args.len() == 3 {
                Ok(Some(global.get(&guest.store)))
            } else {
                let ty = global.ty(&guest.store).content();
                input(vm, arg(3), ty).and_then(|v| {
                    global
                        .set(&mut guest.store, v)
                        .map(|_| None)
                        .map_err(|e| e.to_string())
                })
            }
        } else {
            Err("Invalid WebAssembly operation".into())
        }
    } else {
        Err("Expected an export name".into())
    };
    drop(guest);
    let value = result.map_err(|e| throw_io(vm, &e))?;
    output(vm, value)
}
