//! @ref LLP 0032.003#2.3 — each literal owns its ArrayCell. The only
//! shared payload is a dense sequence of immediate integers.
use super::*;
use crate::VmError;

/// A pop or truncation can shorten the visible prefix without allocating.
/// Copy only that prefix so a subsequent growth cannot expose the old tail.
pub(super) fn detach(vm: &mut Vm, saved: usize, len: usize) -> Result<HeapPtr32, OutOfMemory> {
    let cap = len.max(4) as u32;
    let storage = vm.alloc_gc(sv_array_size(cap))?;
    let owner = vm.root_at(saved).as_ptr().unwrap();
    unsafe {
        let arr = &mut *vm.heap.ptr_to_raw(owner).cast::<ArrayCell>();
        debug_assert_eq!(arr.header.aux(), ElementsKind::SharedSmis as u16);
        debug_assert_eq!(arr.header.extra as usize, len);
        let src = vm
            .heap
            .ptr_to_raw(arr.storage)
            .cast::<SmallValueArrayCell>();
        debug_assert!((*src).len >= len as u32);
        let dst = vm.heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
        (*dst).header = CellHeader::new(CellKind::SmallValueArray, 0, 0, cap);
        (*dst).len = len as u32;
        (*dst).pad = 0;
        let elems = core::slice::from_raw_parts_mut(dst.add(1).cast::<SmallValue>(), cap as usize);
        core::ptr::copy_nonoverlapping(src.add(1).cast::<SmallValue>(), elems.as_mut_ptr(), len);
        elems[len..].fill(SmallValue::EMPTY);
        arr.storage = storage;
        arr.header = CellHeader::new(
            CellKind::Array,
            arr.header.flags(),
            ElementsKind::PackedValues as u16,
            len as u32,
        );
    }
    vm.heap.write_barrier_ptr(owner, storage);
    vm.clamp_nursery_to_heap_limit();
    Ok(owner)
}

pub(super) fn grow(
    vm: &mut Vm,
    owner: HeapPtr32,
    len: u32,
    new_len: u32,
) -> Result<(), OutOfMemory> {
    let mut scope = vm.root_scope();
    let saved = scope.vm().push_root(Value::from_object(owner));
    let owner = detach(scope.vm(), saved, len as usize)?;
    array_set_length(scope.vm(), owner, new_len)
}

/// IBS0 has only private array stores. After the snapshot's initial major
/// collection, root every live owner before allocating any private copies.
pub(crate) fn prepare_snapshot(vm: &mut Vm) -> Result<(), VmError> {
    let mut owners = Vec::new();
    vm.heap.for_each_live_cell(|ptr, hdr, _| {
        if hdr.kind() == Some(CellKind::Array) && hdr.aux() == ElementsKind::SharedSmis as u16 {
            owners.push(ptr);
        }
    });
    if owners.is_empty() {
        return Ok(());
    }
    {
        let mut scope = vm.root_scope();
        let vm = scope.vm();
        let start = vm.roots.handles.len();
        for owner in owners {
            vm.push_root(Value::from_object(owner));
        }
        for saved in start..vm.roots.handles.len() {
            let len = array_len(vm, vm.root_at(saved).as_ptr().unwrap());
            detach(vm, saved, len).map_err(|_| VmError::OutOfMemory)?;
        }
    }
    vm.collect_major()
}
