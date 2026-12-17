//! @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — enqueue cleanup only at an idle host checkpoint.
use super::*;
use crate::{array, object, vm::MicrotaskJob};

pub(crate) const FIRST: u32 = 140;
const REGISTER: u32 = 141;
pub(super) const LAST: u32 = 142;
const BRAND: &str = "FinalizationRegistryCells";

pub(super) fn install(vm: &mut Vm) -> Result<HeapPtr32, OutOfMemory> {
    install_class(
        vm,
        "FinalizationRegistry",
        FIRST,
        &[("register", REGISTER), ("unregister", LAST)],
        &[],
        None,
    )
}

// Slots are private dense arrays. The first element is the callback. Each
// subsequent element is [weak target, held value, optional weak token].
fn cells(vm: &Vm, value: Value, atom: u32) -> Option<Value> {
    let ptr = value.as_ptr().filter(|_| value.is_object())?;
    let header = unsafe { *vm.heap.ptr_to_raw(ptr).cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Object) {
        return None;
    }
    let desc = vm.shapes.lookup(header.extra, atom)?;
    let slots = object::read_own_slot(vm, ptr, desc.slot);
    let arr = slots.as_ptr().filter(|_| slots.is_object())?;
    let header = unsafe { *vm.heap.ptr_to_raw(arr).cast::<CellHeader>() };
    (header.kind() == Some(CellKind::Array)).then_some(slots)
}

fn remove(vm: &mut Vm, root: usize, index: usize) -> Result<(), OutOfMemory> {
    let arr = vm.root_at(root).as_ptr().unwrap();
    let last = array::array_pop(vm, arr);
    if index < array_len(vm, arr) {
        array::array_set(vm, arr, index, last)?;
    }
    Ok(())
}

pub(super) fn dispatch(
    vm: &mut Vm,
    cap: u32,
    this: usize,
    arg: usize,
    held: usize,
    token: usize,
) -> Result<Value, Value> {
    let atom = vm.roots.atoms.intern_internal(BRAND);
    if vm.roots.atoms.is_oom() {
        return Err(oom(vm));
    }
    if cap == FIRST {
        if !crate::proxy::is_callable(vm, vm.root_at(arg)) {
            return Err(vm.make_type_error("Expected a cleanup callback"));
        }
        let proto = installed_proto(vm, PROTO_FINALIZERS)?;
        let obj = alloc_object_with_proto(vm, proto, 1).map_err(|_| oom(vm))?;
        let obj = vm.push_root(Value::from_object(obj));
        let arr = alloc_array(vm, 4, ElementsKind::PackedValues).map_err(|_| oom(vm))?;
        let root = vm.push_root(Value::from_object(arr));
        array_push(vm, arr, vm.root_at(arg)).map_err(|_| oom(vm))?;
        object::put_own_prop_with_attrs(
            vm,
            vm.root_at(obj).as_ptr().unwrap(),
            atom,
            vm.root_at(root),
            0,
        )
        .map_err(|_| oom(vm))?;
        return Ok(vm.root_at(obj));
    }
    let slots = cells(vm, vm.root_at(this), atom)
        .ok_or_else(|| vm.make_type_error("Invalid FinalizationRegistry receiver"))?;
    let root = vm.push_root(slots);
    let len = array_len(vm, slots.as_ptr().unwrap());
    if cap == REGISTER {
        if vm.root_at(arg) == vm.root_at(held) {
            return Err(vm.make_type_error("Target cannot be its own held value"));
        }
        if len >= array::DENSE_INDEX_LIMIT {
            return Err(vm.make_range_error("Too many finalizer registrations"));
        }
        let weak = vm.alloc_weak_ref(vm.root_at(arg))?;
        vm.set_root(arg, weak);
        if !vm.root_at(token).is_undefined() {
            let weak = vm.alloc_weak_ref(vm.root_at(token))?;
            vm.set_root(token, weak);
        }
        let entry = alloc_array(vm, 3, ElementsKind::PackedValues).map_err(|_| oom(vm))?;
        let entry = vm.push_root(Value::from_object(entry));
        for field in [arg, held, token] {
            array_push(vm, vm.root_at(entry).as_ptr().unwrap(), vm.root_at(field))
                .map_err(|_| oom(vm))?;
        }
        array_push(vm, vm.root_at(root).as_ptr().unwrap(), vm.root_at(entry))
            .map_err(|_| oom(vm))?;
        return Ok(Value::UNDEFINED);
    }
    let key = vm.root_at(arg);
    if !(key.is_object()
        || key
            .as_symbol()
            .is_some_and(|s| !vm.symbols.is_registered(s)))
    {
        return Err(vm.make_type_error("Invalid unregister token"));
    }
    let mut removed = false;
    for i in (1..len).rev() {
        vm.charge_runtime_fuel(1).map_err(|_| Value::UNDEFINED)?;
        let entry = array_get(vm, vm.root_at(root).as_ptr().unwrap(), i)
            .as_ptr()
            .unwrap();
        if vm.deref_weak_ref(array_get(vm, entry, 2)) == Some(vm.root_at(arg)) {
            remove(vm, root, i).map_err(|_| oom(vm))?;
            removed = true;
        }
    }
    Ok(Value::from_bool(removed))
}

pub(crate) fn queue_cleanups(vm: &mut Vm) -> Result<(), OutOfMemory> {
    let Some(atom) = vm.roots.atoms.lookup_internal(BRAND) else {
        return Ok(());
    };
    // Only surviving registries can schedule jobs. Never retain a registry
    // for the purpose of discovering it and never call JS during collection.
    let mut live = Vec::new();
    vm.heap.for_each_live_cell(|ptr, hdr, _| {
        if hdr.kind() == Some(CellKind::Object)
            && let Some(slots) = cells(vm, Value::from_object(ptr), atom)
        {
            live.push(slots);
        }
    });
    let saved = vm.roots.handles.len();
    for slots in live {
        vm.push_root(slots);
    }
    let result = queue_live(vm, saved..vm.roots.handles.len());
    vm.pop_roots(saved);
    result
}

fn queue_live(vm: &mut Vm, roots: std::ops::Range<usize>) -> Result<(), OutOfMemory> {
    for root in roots {
        let len = array_len(vm, vm.root_at(root).as_ptr().unwrap());
        for i in (1..len).rev() {
            let slots = vm.root_at(root).as_ptr().unwrap();
            let entry = array_get(vm, slots, i).as_ptr().unwrap();
            if vm.deref_weak_ref(array_get(vm, entry, 0)).is_none() {
                vm.enqueue_microtask(MicrotaskJob {
                    callback: array_get(vm, slots, 0),
                    arg: array_get(vm, entry, 1),
                    child: HeapPtr32::NULL,
                    is_reject: false,
                })?;
                remove(vm, root, i)?;
            }
        }
    }
    Ok(())
}
