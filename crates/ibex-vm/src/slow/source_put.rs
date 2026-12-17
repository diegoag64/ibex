//! @ref LLP 0019.003#6-source-loader — on a cache miss, non-strict CommonJS
//! ignores a false [[Set]] result. Keep ordinary writable slots on the same
//! cache path as strict code. No flags in IBC and no change to host writes.
use super::*;
use crate::shape::{PROP_ACCESSOR, PROP_WRITABLE};

pub(crate) fn sloppy(vm: &Vm) -> bool {
    // SAFETY: the interpreter publishes its current frame on entry to a slow path.
    let Some(frame) = (unsafe { vm.state.fp.as_ref() }) else {
        return false;
    };
    let Some(module) = vm.modules.get(frame.module_id() as usize) else {
        return false;
    };
    let id = frame.fn_id;
    let files = &module.source_files;
    let index = files.partition_point(|file| u32::from(file.base) <= id);
    let Some(file) = index.checked_sub(1).map(|n| &files[n]) else {
        return false;
    };
    file.sloppy.get((id - u32::from(file.base)) as usize) == Some(&true)
}

fn ordinary(vm: &Vm, obj: Value, atom: u32) -> bool {
    let Some(ptr) = obj.as_ptr().filter(|_| obj.is_object()) else {
        return false;
    };
    // SAFETY: ptr is a live object and this predicate never allocates.
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object)
        || hdr.is_frozen_cell()
        || vm.shapes.is_frozen(hdr.extra)
        || vm.shapes.is_immutable_proto(hdr.extra)
    {
        return false;
    }
    if let Some(desc) = vm.shapes.lookup(hdr.extra, atom) {
        return desc.attrs & (PROP_ACCESSOR | PROP_WRITABLE) == PROP_WRITABLE;
    }
    let proto = crate::es2024_ops::prototype_of(vm, obj);
    (proto.is_null() || proto == vm.roots.intrinsics.object_proto)
        && crate::descriptor::is_object_extensible(vm, ptr)
}

pub(super) fn by_id(vm: &mut Vm, obj: Value, atom: u32, val: Value) -> Option<i32> {
    if !sloppy(vm) || ordinary(vm, obj, atom) {
        return None;
    }
    Some(assign(vm, obj, Key::Atom(atom), val))
}

pub(super) fn by_value(vm: &mut Vm, obj: Value, key: Value, val: Value) -> Option<i32> {
    if !sloppy(vm) {
        return None;
    }
    if obj.is_object() {
        let ptr = obj.as_ptr().unwrap();
        // SAFETY: the receiver is live. No pointer is kept across a collection.
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if matches!(hdr.kind(), Some(CellKind::Array | CellKind::TypedArray))
            && key.is_number()
            && !hdr.is_frozen_cell()
            && let Some(index) = value_to_array_index(vm, key)
            && (hdr.kind() == Some(CellKind::TypedArray) || array_has(vm, ptr, index))
        {
            return None;
        }
        if hdr.kind() == Some(CellKind::Object) && key.is_string() {
            let atom = crate::collections::prop_key_to_atom(vm, key);
            if ordinary(vm, obj, atom) {
                return None;
            }
        }
    }
    Some(assign(vm, obj, Key::Computed(key), val))
}

enum Key {
    Atom(u32),
    Computed(Value),
}

fn assign(vm: &mut Vm, obj: Value, key: Key, val: Value) -> i32 {
    let mut scope = vm.root_scope();
    let receiver = scope.root(obj);
    let value = scope.root(val);
    let result = (|| {
        let k = match key {
            Key::Computed(k) => k,
            Key::Atom(atom) => crate::proxy::key_val_from_atom(scope.vm(), atom)?,
        };
        let k = scope.root(k);
        let live = scope.get(receiver);
        let target = crate::es2024_ops::to_object(scope.vm(), live)?;
        let args = [target, scope.get(k), scope.get(value), scope.get(receiver)];
        crate::collections::builtin_reflect(scope.vm(), 1, &args)
    })();
    match result {
        Ok(_) => 0,
        Err(exc) => {
            if scope.vm_ref().state.status != DISPATCH_OOM {
                set_throw(scope.vm(), exc);
            }
            1
        }
    }
}
