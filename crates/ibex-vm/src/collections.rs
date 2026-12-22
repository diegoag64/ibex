//! ES2024 `Map`, `Set`, `WeakMap`, `WeakSet`, `Symbol`, `Proxy`, `Reflect`, and Iterators.
//!
//! @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — Collections, Symbol, Proxy & Reflect

use crate::bigint::bigint_eq;
use crate::builtins::BuiltinId;
use crate::object::{
    alloc_array, array_get, array_len, array_push, get_prop_result, typed_array_get,
};
use crate::string::{heap_string_to_rust, heap_strings_equal, value_to_bool};
use crate::vm::Vm;
use ibex_heap::{
    CellHeader, CellKind, CollectionCell, ElementsKind, FLAG_COLL_HAS_ITER, FLAG_ENTRIES_TOMBSTONE,
    FLAG_WEAK_ENTRIES, OutOfMemory, SmallValueArrayCell, TOMBSTONE_KIND_CLEAR,
    TOMBSTONE_KIND_COMPACT, TOMBSTONE_KIND_GROW, TypedArrayCell, sv_array_size,
};
use ibex_value::{HeapPtr32, SmallValue, Value};

pub use crate::symbol::*;

/// ES2024 `SameValueZero(a, b)` (used by `Map`, `Set`, `Array.prototype.includes`).
pub fn same_value_zero(vm: &Vm, a: Value, b: Value) -> bool {
    if a.raw() == b.raw() {
        return true;
    }
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        return na == nb || (na.is_nan() && nb.is_nan());
    }
    if a.is_string() && b.is_string() {
        return unsafe {
            heap_strings_equal(
                &vm.heap,
                a.as_ptr().unwrap(),
                b.as_ptr().unwrap(),
            )
        };
    }
    if a.is_bigint() && b.is_bigint() {
        return bigint_eq(vm, a.as_ptr().unwrap(), b.as_ptr().unwrap());
    }
    false
}

/// ES2024 `SameValue(a, b)` (used by `Object.is` — distinguishes `+0` and `-0`).
pub fn same_value(vm: &Vm, a: Value, b: Value) -> bool {
    if let (Some(na), Some(nb)) = (a.as_f64(), b.as_f64()) {
        if na.is_nan() && nb.is_nan() {
            return true;
        }
        if na == 0.0 && nb == 0.0 {
            return na.to_bits() == nb.to_bits();
        }
        return na == nb;
    }
    same_value_zero(vm, a, b)
}

/// ES2024 `CanBeHeldWeakly(v)` — objects or non-registered Symbols!
pub fn can_be_held_weakly(vm: &Vm, v: Value) -> bool {
    if v.is_object() {
        return true;
    }
    if let Some(sym) = v.as_symbol() {
        return !vm.symbols.is_registered(sym);
    }
    false
}

// =============================================================================
// Map, Set, WeakMap, WeakSet
// =============================================================================

/// @ref LLP 0005.001#tier-1--rootscope-scope-branded-handlescope-and-from-space-poisoning — RootScope in collection allocations
pub fn alloc_collection(
    vm: &mut Vm,
    kind: CellKind,
    proto: HeapPtr32,
) -> Result<HeapPtr32, OutOfMemory> {
    let mut scope = vm.root_scope();
    let h_proto = scope.root(Value::from_object(proto));
    let flags = if matches!(kind, CellKind::WeakMap | CellKind::WeakSet) {
        FLAG_WEAK_ENTRIES
    } else {
        0
    };
    let cap = 8u32;
    let entries = scope.vm().alloc_gc(sv_array_size(cap))?;
    unsafe {
        let raw = scope.vm_ref().heap.ptr_to_raw(entries);
        let ea = raw as *mut SmallValueArrayCell;
        (*ea).header = CellHeader::new(CellKind::SmallValueArray, flags, 0, cap);
        (*ea).len = 0;
        (*ea).pad = 0;
        let slots = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            cap as usize,
        );
        slots.fill(SmallValue::EMPTY);
    }
    let h_entries = scope.root(Value::from_cell(entries));
    let ptr = scope
        .vm()
        .alloc_gc(core::mem::size_of::<CollectionCell>())?;
    let proto_live = scope.get_ptr(h_proto);
    let entries_live = scope.get_ptr(h_entries);
    unsafe {
        let c = scope.vm_ref().heap.ptr_to_raw(ptr) as *mut CollectionCell;
        (*c).header = CellHeader::new(kind, 0, 0, 0);
        (*c).proto = proto_live;
        (*c).entries = entries_live;
        (*c).props = HeapPtr32::NULL;
        (*c).reserved = 0;
        (*c).hash_table = HeapPtr32::NULL;
        (*c).pad = 0;
        (*c).pad = 0;
    }
    Ok(ptr)
}

/// RAII guard registering a native collection iteration cursor `(col, cur_entries, entry_idx)`
/// on `VmRoots::active_coll_cursors` so major GC traces & collapses it and never clears
/// `FLAG_COLL_HAS_ITER` while a `forEach` or ES2025 `Set` method is active on the Rust stack.
///
/// @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — GC-visible native cursor guard
pub(crate) struct ActiveCollCursor {
    slot_idx: usize,
}

impl ActiveCollCursor {
    pub(crate) fn push(vm: &mut Vm, col_ptr: HeapPtr32) -> Self {
        mark_collection_iterated(vm, col_ptr);
        let entries = unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
        let slot_idx = vm.roots.active_coll_cursors.len();
        vm.roots.active_coll_cursors.push((col_ptr, entries, 0));
        Self { slot_idx }
    }

    #[inline]
    #[allow(dead_code)]
    pub(crate) fn col(&self, vm: &Vm) -> HeapPtr32 {
        vm.roots.active_coll_cursors[self.slot_idx].0
    }

    /// Resolve the cursor against `col.entries` (following any tombstone chain), updating both
    /// `cur_entries` and `entry_idx` in place, and returning `(col_entries, entry_idx)`.
    #[inline]
    pub(crate) fn resolve(&self, vm: &mut Vm) -> (HeapPtr32, u32) {
        let (col, cur_ent, idx) = vm.roots.active_coll_cursors[self.slot_idx];
        let (final_ent, new_idx) = resolve_entries_cursor(vm, col, cur_ent, idx);
        vm.roots.active_coll_cursors[self.slot_idx].1 = final_ent;
        vm.roots.active_coll_cursors[self.slot_idx].2 = new_idx;
        (final_ent, new_idx)
    }

    #[inline]
    pub(crate) fn set_idx(&self, vm: &mut Vm, next_idx: u32) {
        vm.roots.active_coll_cursors[self.slot_idx].2 = next_idx;
    }

    #[inline]
    pub(crate) fn pop(self, vm: &mut Vm) {
        debug_assert_eq!(vm.roots.active_coll_cursors.len(), self.slot_idx + 1);
        vm.roots.active_coll_cursors.truncate(self.slot_idx);
    }
}

/// Mark a strong `Map` / `Set` `CollectionCell` as having an active iterator or native cursor.
#[inline]
pub(crate) fn mark_collection_iterated(vm: &mut Vm, col_ptr: HeapPtr32) {
    unsafe {
        let ch = vm.heap.ptr_to_raw(col_ptr) as *mut CellHeader;
        if matches!((*ch).kind(), Some(CellKind::Map | CellKind::Set)) {
            (*ch).meta |= FLAG_COLL_HAS_ITER;
        }
    }
}

/// Resolve a `(cur_entries, entry_idx)` cursor for `col_ptr`, walking any tombstone chain and
/// shortening a long one for the cursors still behind it. Never allocates on the heap.
#[inline]
pub(crate) fn resolve_entries_cursor(
    vm: &mut Vm,
    col_ptr: HeapPtr32,
    cur_entries: HeapPtr32,
    entry_idx: u32,
) -> (HeapPtr32, u32) {
    let col_entries =
        unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
    if cur_entries == col_entries {
        return (col_entries, entry_idx);
    }
    if cur_entries.is_null() {
        // A cursor opened before the entries cell existed held no cell, so a major collection
        // could not see it and may have cleared the flag. It holds one from here on.
        if !col_entries.is_null() {
            unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *mut CellHeader)).meta |= FLAG_COLL_HAS_ITER };
        }
        return (col_entries, 0);
    }
    let heap = &mut vm.heap;
    let base = heap.cage_base();
    let (resolved, new_idx) = unsafe {
        ibex_heap::resolve_tombstone_chain_compressing(base, cur_entries, entry_idx, &mut |t, fwd| {
            heap.write_barrier_sv(t, fwd)
        })
    };
    // Every array a cursor has held was retired into a chain that ends at the live one.
    debug_assert!(resolved == col_entries, "cursor chain does not reach the collection's entries");
    if resolved == col_entries { (col_entries, new_idx) } else { (col_entries, 0) }
}

/// Re-point a built-in Map/Set iterator object's `(slots[3], slots[1])` cursor at its
/// collection's live entries cell. Never allocates.
pub(crate) fn resync_iterator_cursor(vm: &mut Vm, iter_ptr: HeapPtr32) {
    let (target_sv, idx_sv, slot3_sv) = unsafe {
        let slots = crate::object::object_inline_slots_mut(vm.heap.cage_base(), iter_ptr);
        (slots[0], slots[1], slots[3])
    };
    let target = vm.unpack_small_value(target_sv);
    let Some(col) = target.as_ptr().filter(|_| target.is_object()) else {
        return;
    };
    let kind = unsafe { (*(vm.heap.ptr_to_raw(col) as *const CellHeader)).kind() };
    if !matches!(kind, Some(CellKind::Map | CellKind::Set)) {
        return;
    }
    let cur_ent = if slot3_sv.tag() == ibex_value::STAG_CELL {
        slot3_sv.as_ptr().unwrap_or(HeapPtr32::NULL)
    } else {
        HeapPtr32::NULL
    };
    let idx = idx_sv.as_smi().unwrap_or(0).max(0) as u32;
    let (entries, new_idx) = resolve_entries_cursor(vm, col, cur_ent, idx);
    let new_sv = if entries.is_null() {
        SmallValue::UNDEFINED
    } else {
        SmallValue::from_cell(entries)
    };
    unsafe {
        let slots = crate::object::object_inline_slots_mut(vm.heap.cage_base(), iter_ptr);
        slots[1] = SmallValue::from_smi(new_idx as i32).unwrap_or(idx_sv);
        slots[3] = new_sv;
    }
    if !entries.is_null() && new_sv != slot3_sv {
        vm.heap.write_barrier_sv(iter_ptr, new_sv);
    }
}

/// Retire `old_entries` in place as a self-contained traced tombstone `SmallValueArrayCell` pointing
/// to `new_entries` in `slots[0]`.
fn retire_entries_as_tombstone(
    vm: &mut Vm,
    old_entries: HeapPtr32,
    new_entries: HeapPtr32,
    kind: u32,
    stride: usize,
) {
    let fwd_sv = SmallValue::from_cell(new_entries);
    unsafe {
        let raw = vm.heap.ptr_to_raw(old_entries);
        let ea = raw as *mut SmallValueArrayCell;
        let cap = (*ea).header.extra as usize;
        let old_len = ((*ea).len as usize).min(cap);
        let slots = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            cap,
        );
        let new_len = if kind == TOMBSTONE_KIND_COMPACT {
            let entry_count = old_len / stride;
            let num_words = entry_count.div_ceil(28);
            if num_words <= 32 {
                let mut words = [0u32; 32];
                for e in 0..entry_count {
                    if slots[e * stride] != SmallValue::EMPTY {
                        words[e / 28] |= 1u32 << (e % 28);
                    }
                }
                slots[0] = fwd_sv;
                for (w, &bits) in words.iter().enumerate().take(num_words) {
                    slots[1 + w] = SmallValue::from_smi(bits as i32).unwrap();
                }
            } else {
                let mut words = vec![0u32; num_words];
                for e in 0..entry_count {
                    if slots[e * stride] != SmallValue::EMPTY {
                        words[e / 28] |= 1u32 << (e % 28);
                    }
                }
                slots[0] = fwd_sv;
                for (w, &bits) in words.iter().enumerate() {
                    slots[1 + w] = SmallValue::from_smi(bits as i32).unwrap();
                }
            }
            1 + num_words
        } else {
            slots[0] = fwd_sv;
            1
        };
        slots[new_len..cap].fill(SmallValue::EMPTY);
        (*ea).header.meta |= FLAG_ENTRIES_TOMBSTONE;
        (*ea).len = new_len as u32;
        (*ea).pad = kind;
    }
    vm.heap.write_barrier_sv(old_entries, fwd_sv);
}

pub(super) fn ensure_entries_cap(
    vm: &mut Vm,
    col_ptr: HeapPtr32,
    need: u32,
) -> Result<HeapPtr32, OutOfMemory> {
    let mut scope = vm.root_scope();
    let h_col = scope.root(Value::from_object(col_ptr));
    let (entries, is_weak, stride, has_iter, live_count) = unsafe {
        let c = &*(scope.vm_ref().heap.ptr_to_raw(col_ptr) as *const CollectionCell);
        let kind = c.header.kind();
        let w = matches!(kind, Some(CellKind::WeakMap | CellKind::WeakSet));
        let st: u32 = if matches!(kind, Some(CellKind::Map | CellKind::WeakMap)) {
            2
        } else {
            1
        };
        let hi = !w && (c.header.flags() & FLAG_COLL_HAS_ITER) != 0;
        (c.entries, w, st, hi, c.header.extra)
    };
    let (len, cap) = if entries.is_null() {
        (0u32, 0u32)
    } else {
        unsafe {
            let ea = &*(scope.vm_ref().heap.ptr_to_raw(entries) as *const SmallValueArrayCell);
            (ea.len, ea.header.extra)
        }
    };
    if need <= cap {
        return Ok(entries);
    }
    if is_weak && !entries.is_null() {
        let col_live = scope.get_ptr(h_col);
        let live = compact_weak_entries(scope.vm(), col_live, entries);
        if live + (need - len) <= cap && live <= cap / 2 {
            return Ok(entries);
        }
    }
    let add_slots = need.saturating_sub(len).max(stride);
    let live_slots = live_count.saturating_mul(stride);
    let should_compact = !is_weak && !entries.is_null() && live_slots.saturating_mul(2) <= cap;

    // Fast path: strong uniterated Map/Set with >= 50% tombstones -> compact IN PLACE (zero alloc)!
    if should_compact
        && !has_iter
        && live_slots.saturating_mul(4) > cap.max(16)
        && live_slots + add_slots <= cap
    {
        let col_live = scope.get_ptr(h_col);
        let vm = scope.vm();
        compact_strong_entries_in_place(vm, col_live, entries, stride as usize);
        return Ok(entries);
    }

    let new_cap = if should_compact {
        if live_slots.saturating_mul(4) <= cap && cap > 16 {
            (live_slots.saturating_mul(2))
                .max(live_slots + add_slots)
                .next_power_of_two()
                .max(8)
        } else {
            cap.max(live_slots + add_slots).next_power_of_two().max(8)
        }
    } else {
        (cap * 2).max(8).max(need)
    };
    let new_entries = scope.vm().alloc_gc(sv_array_size(new_cap))?;
    let col_live = scope.get_ptr(h_col);
    let vm = scope.vm();
    let old_entries = unsafe { (*(vm.heap.ptr_to_raw(col_live) as *const CollectionCell)).entries };
    // Allocation can compact the old weak table. Copy its current live prefix.
    let len = if old_entries.is_null() {
        0
    } else {
        unsafe { (*(vm.heap.ptr_to_raw(old_entries) as *const SmallValueArrayCell)).len }
    };
    let has_iter_now = !is_weak
        && unsafe {
            (*(vm.heap.ptr_to_raw(col_live) as *const CollectionCell))
                .header
                .flags()
                & FLAG_COLL_HAS_ITER
                != 0
        };
    let flags = if is_weak { FLAG_WEAK_ENTRIES } else { 0 };
    unsafe {
        let dst_raw = vm.heap.ptr_to_raw(new_entries);
        let dst = dst_raw as *mut SmallValueArrayCell;
        (*dst).header = CellHeader::new(CellKind::SmallValueArray, flags, 0, new_cap);
        (*dst).pad = 0;
        let dst_slots = core::slice::from_raw_parts_mut(
            dst_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            new_cap as usize,
        );
        let kept = if !old_entries.is_null() && len > 0 {
            let src_raw = vm.heap.ptr_to_raw(old_entries);
            let src_slots = core::slice::from_raw_parts(
                src_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
                len as usize,
            );
            if should_compact {
                let st = stride as usize;
                let mut w = 0usize;
                let mut i = 0usize;
                while i + st <= len as usize {
                    if src_slots[i] != SmallValue::EMPTY {
                        dst_slots[w] = src_slots[i];
                        if st == 2 {
                            dst_slots[w + 1] = src_slots[i + 1];
                        }
                        w += st;
                    }
                    i += st;
                }
                w
            } else {
                core::ptr::copy_nonoverlapping(
                    src_slots.as_ptr(),
                    dst_slots.as_mut_ptr(),
                    len as usize,
                );
                len as usize
            }
        } else {
            0
        };
        (*dst).len = kept as u32;
        dst_slots[kept..].fill(SmallValue::EMPTY);
        let c = vm.heap.ptr_to_raw(col_live) as *mut CollectionCell;
        (*c).entries = new_entries;
        if should_compact {
            (*c).header.extra = (kept / stride as usize) as u32;
            (*c).hash_table = HeapPtr32::NULL;
            (*c).pad = 0;
        }
    }
    vm.heap.write_barrier_ptr(col_live, new_entries);
    if has_iter_now && !old_entries.is_null() {
        let kind = if should_compact {
            TOMBSTONE_KIND_COMPACT
        } else {
            TOMBSTONE_KIND_GROW
        };
        retire_entries_as_tombstone(vm, old_entries, new_entries, kind, stride as usize);
    }
    Ok(new_entries)
}

fn compact_strong_entries_in_place(
    vm: &mut Vm,
    col: HeapPtr32,
    entries: HeapPtr32,
    stride: usize,
) {
    unsafe {
        let raw = vm.heap.ptr_to_raw(entries);
        let ea = raw as *mut SmallValueArrayCell;
        let len = (*ea).len as usize;
        let slots = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            len,
        );
        let mut kept = 0usize;
        let mut i = 0usize;
        while i + stride <= len {
            if slots[i] != SmallValue::EMPTY {
                if kept != i {
                    slots.copy_within(i..i + stride, kept);
                }
                kept += stride;
            }
            i += stride;
        }
        slots[kept..].fill(SmallValue::EMPTY);
        (*ea).len = kept as u32;
        let c = vm.heap.ptr_to_raw(col) as *mut CollectionCell;
        (*c).header.extra = (kept / stride) as u32;
        (*c).hash_table = HeapPtr32::NULL;
        (*c).pad = 0;
    }
}

pub(super) fn compact_weak_entries(vm: &mut Vm, col: HeapPtr32, entries: HeapPtr32) -> u32 {
    unsafe {
        let stride = match (*(vm.heap.ptr_to_raw(col) as *const CellHeader)).kind() {
            Some(CellKind::WeakMap) => 2,
            _ => 1,
        };
        let raw = vm.heap.ptr_to_raw(entries);
        let ea = raw as *mut SmallValueArrayCell;
        let len = (*ea).len as usize;
        let slots = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            len,
        );
        let mut kept = 0;
        let mut i = 0;
        while i + stride <= len {
            if slots[i] != SmallValue::EMPTY {
                slots.copy_within(i..i + stride, kept);
                kept += stride;
            }
            i += stride;
        }
        slots[kept..].fill(SmallValue::EMPTY);
        (*ea).len = kept as u32;
        let collection = &mut *(vm.heap.ptr_to_raw(col) as *mut CollectionCell);
        collection.header.extra = (kept / stride) as u32;
        // @ref LLP 0007.016#22-epoch-stamped-object-key-hashing-for-mapsetweakmap-collection_hashrs-collectionsrs-dispatch_fast_extrac-jsonrs — buckets store entry offsets. Deletion can shift these without a GC epoch change.
        if kept != len {
            collection.hash_table = HeapPtr32::NULL;
            collection.pad = 0;
        }
        kept as u32
    }
}

pub(super) fn check_collection_kind(vm: &Vm, val: Value, expected: CellKind) -> Option<HeapPtr32> {
    if let Some(p) = val.as_ptr()
        && val.is_object()
    {
        let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
        if hdr.kind() == Some(expected) {
            return Some(p);
        }
    }
    None
}

/// Live entry slots of a `Map` (key, value, key, value, …) or `Set` (key, key, …), in
/// insertion order. Allocates nothing on the GC heap, so the values stay valid until the
/// caller's next allocation.
pub(crate) fn collection_entry_values(vm: &Vm, col_ptr: HeapPtr32, stride: usize) -> Vec<Value> {
    let entries = unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
    if entries.is_null() {
        return Vec::new();
    }
    let raw = vm.heap.ptr_to_raw(entries);
    let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
    let slots = unsafe {
        core::slice::from_raw_parts(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
            len,
        )
    };
    slots
        .chunks_exact(stride)
        .filter(|entry| entry[0] != SmallValue::EMPTY)
        .flat_map(|entry| entry.iter().map(|&s| vm.unpack_small_value(s)))
        .collect()
}

pub fn collection_size(vm: &Vm, col_ptr: HeapPtr32) -> u32 {
    unsafe {
        (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell))
            .header
            .extra
    }
}

pub fn map_get(vm: &Vm, col_ptr: HeapPtr32, key: Value) -> Option<Value> {
    if let Some(hit) = crate::collection_hash::try_hashed_map_get(vm, col_ptr, key) {
        return hit;
    }
    let entries = unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
    if entries.is_null() {
        return None;
    }
    let raw = vm.heap.ptr_to_raw(entries);
    let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
    let slots = unsafe {
        core::slice::from_raw_parts(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
            len,
        )
    };
    let mut i = 0;
    while i + 2 <= len {
        if slots[i] != SmallValue::EMPTY {
            let k = vm.unpack_small_value(slots[i]);
            if same_value_zero(vm, k, key) {
                return Some(vm.unpack_small_value(slots[i + 1]));
            }
        }
        i += 2;
    }
    None
}

pub fn map_set(
    vm: &mut Vm,
    col_ptr: HeapPtr32,
    key: Value,
    val: Value,
    is_weak: bool,
) -> Result<(), OutOfMemory> {
    // ES2024 §24.1.3.9 step 5: normalize -0 to +0 for Map keys.
    let key = if key.as_f64().is_some_and(|n| n == 0.0) {
        Value::from_f64(0.0)
    } else {
        key
    };
    let mut scope = vm.root_scope();
    let h_col = scope.root(Value::from_object(col_ptr));
    let h_key = scope.root(key);
    let h_val = scope.root(val);

    // Pack `val` BEFORE probing so GC / WeakMap compaction cannot shift `found_idx` afterward.
    let v_pre = scope.get(h_val);
    let pre_val_sv = scope.vm().pack_small_value(v_pre)?;
    let _pre_val_box = pre_val_sv
        .is_boxed_double()
        .then(|| scope.root(Value::from_cell(pre_val_sv.as_ptr().unwrap())));

    let col_live = scope.get_ptr(h_col);
    let key_live = scope.get(h_key);
    let entries =
        unsafe { (*(scope.vm_ref().heap.ptr_to_raw(col_live) as *const CollectionCell)).entries };
    if !entries.is_null() {
        let found_idx: Option<usize> =
            match crate::collection_hash::hash_probe(scope.vm_ref(), col_live, key_live) {
                Some(Ok(idx)) => Some(idx),
                Some(Err(_)) => None,
                None => {
                    let len = unsafe {
                        (*(scope.vm_ref().heap.ptr_to_raw(entries) as *const SmallValueArrayCell))
                            .len as usize
                    };
                    let mut hit: Option<usize> = None;
                    let mut i = 0;
                    while i + 2 <= len {
                        let sv_k = unsafe {
                            *((scope
                                .vm_ref()
                                .heap
                                .ptr_to_raw(entries)
                                .add(core::mem::size_of::<SmallValueArrayCell>())
                                as *const SmallValue)
                                .add(i))
                        };
                        if sv_k != SmallValue::EMPTY
                            && same_value_zero(
                                scope.vm_ref(),
                                scope.vm_ref().unpack_small_value(sv_k),
                                key_live,
                            )
                        {
                            hit = Some(i);
                            break;
                        }
                        i += 2;
                    }
                    hit
                }
            };
        if let Some(hit) = found_idx {
            let val_sv = if let Some(hb) = _pre_val_box {
                SmallValue::from_boxed_double(scope.get_ptr(hb))
            } else {
                pre_val_sv
            };
            let col_now = scope.get_ptr(h_col);
            let vm = scope.vm();
            let ent_now =
                unsafe { (*(vm.heap.ptr_to_raw(col_now) as *const CollectionCell)).entries };
            unsafe {
                let slots = vm
                    .heap
                    .ptr_to_raw(ent_now)
                    .add(core::mem::size_of::<SmallValueArrayCell>())
                    as *mut SmallValue;
                *slots.add(hit + 1) = val_sv;
            }
            vm.heap.write_barrier_sv(ent_now, val_sv);
            if is_weak {
                vm.heap.write_barrier_sv(col_now, val_sv);
            }
            return Ok(());
        }
    }

    let cur_len = if entries.is_null() {
        0u32
    } else {
        unsafe { (*(scope.vm_ref().heap.ptr_to_raw(entries) as *const SmallValueArrayCell)).len }
    };
    let _ = ensure_entries_cap(scope.vm(), col_live, cur_len + 2)?;
    let kv = scope.get(h_key);
    let key_sv = scope.vm().pack_small_value(kv)?;
    let key_box_root = key_sv
        .is_boxed_double()
        .then(|| scope.root(Value::from_cell(key_sv.as_ptr().unwrap())));
    let vv = scope.get(h_val);
    let val_sv = scope.vm().pack_small_value(vv)?;
    let key_sv = if let Some(kr) = key_box_root {
        SmallValue::from_boxed_double(scope.get_ptr(kr))
    } else {
        // Re-pack from rooted key in case val_sv boxing triggered a moving GC!
        SmallValue::try_pack_inline(scope.get(h_key)).unwrap()
    };
    let col_live = scope.get_ptr(h_col);
    let vm = scope.vm();
    let e_ptr = unsafe { (*(vm.heap.ptr_to_raw(col_live) as *const CollectionCell)).entries };
    let new_entry_idx = unsafe {
        let raw = vm.heap.ptr_to_raw(e_ptr);
        let ea = raw as *mut SmallValueArrayCell;
        let idx = (*ea).len as usize;
        let slots = raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue;
        *slots.add(idx) = key_sv;
        *slots.add(idx + 1) = val_sv;
        (*ea).len = (idx + 2) as u32;
        let c = vm.heap.ptr_to_raw(col_live) as *mut CollectionCell;
        (*c).header.extra += 1;
        idx
    };
    vm.heap.write_barrier_sv(e_ptr, key_sv);
    vm.heap.write_barrier_sv(e_ptr, val_sv);
    if is_weak {
        vm.heap.write_barrier_sv(col_live, key_sv);
        vm.heap.write_barrier_sv(col_live, val_sv);
    }
    let (kv_live, col_now) = (scope.get(h_key), scope.get_ptr(h_col));
    crate::collection_hash::hash_insert_after_append(scope.vm(), col_now, kv_live, new_entry_idx, 2)?;
    Ok(())
}

pub fn map_delete(vm: &mut Vm, col_ptr: HeapPtr32, key: Value) -> bool {
    if let Some(deleted) = crate::collection_hash::try_hashed_delete(vm, col_ptr, key, 2) {
        return deleted;
    }
    let entries = unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
    if entries.is_null() {
        return false;
    }
    let raw = vm.heap.ptr_to_raw(entries);
    let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
    let slots = unsafe {
        core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            len,
        )
    };
    let mut i = 0;
    while i + 2 <= len {
        if slots[i] != SmallValue::EMPTY {
            let k = vm.unpack_small_value(slots[i]);
            if same_value_zero(vm, k, key) {
                slots[i] = SmallValue::EMPTY;
                slots[i + 1] = SmallValue::EMPTY;
                unsafe {
                    let c = vm.heap.ptr_to_raw(col_ptr) as *mut CollectionCell;
                    (*c).header.extra = (*c).header.extra.saturating_sub(1);
                }
                return true;
            }
        }
        i += 2;
    }
    false
}

pub fn set_has(vm: &Vm, col_ptr: HeapPtr32, key: Value) -> bool {
    if let Some(probe) = crate::collection_hash::hash_probe(vm, col_ptr, key) {
        return probe.is_ok();
    }
    let entries = unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
    if entries.is_null() {
        return false;
    }
    let raw = vm.heap.ptr_to_raw(entries);
    let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
    let slots = unsafe {
        core::slice::from_raw_parts(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
            len,
        )
    };
    for &s in slots {
        if s != SmallValue::EMPTY && same_value_zero(vm, vm.unpack_small_value(s), key) {
            return true;
        }
    }
    false
}

pub fn set_add(
    vm: &mut Vm,
    col_ptr: HeapPtr32,
    key: Value,
    is_weak: bool,
) -> Result<(), OutOfMemory> {
    // ES2024 §24.2.3.1 step 5: normalize -0 to +0 for Set values.
    let key = if key.as_f64().is_some_and(|n| n == 0.0) {
        Value::from_f64(0.0)
    } else {
        key
    };
    if set_has(vm, col_ptr, key) {
        return Ok(());
    }
    let mut scope = vm.root_scope();
    let h_col = scope.root(Value::from_object(col_ptr));
    let h_key = scope.root(key);
    let entries =
        unsafe { (*(scope.vm_ref().heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
    let cur_len = if entries.is_null() {
        0u32
    } else {
        unsafe { (*(scope.vm_ref().heap.ptr_to_raw(entries) as *const SmallValueArrayCell)).len }
    };
    let _ = ensure_entries_cap(scope.vm(), col_ptr, cur_len + 1)?;
    let kv = scope.get(h_key);
    let key_sv = scope.vm().pack_small_value(kv)?;
    let col_live = scope.get_ptr(h_col);
    let vm = scope.vm();
    let e_ptr = unsafe { (*(vm.heap.ptr_to_raw(col_live) as *const CollectionCell)).entries };
    let new_entry_idx = unsafe {
        let raw = vm.heap.ptr_to_raw(e_ptr);
        let ea = raw as *mut SmallValueArrayCell;
        let idx = (*ea).len as usize;
        let slots = raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue;
        *slots.add(idx) = key_sv;
        (*ea).len = (idx + 1) as u32;
        let c = vm.heap.ptr_to_raw(col_live) as *mut CollectionCell;
        (*c).header.extra += 1;
        idx
    };
    vm.heap.write_barrier_sv(e_ptr, key_sv);
    if is_weak {
        vm.heap.write_barrier_sv(col_live, key_sv);
    }
    let (kv_live, col_now) = (scope.get(h_key), scope.get_ptr(h_col));
    crate::collection_hash::hash_insert_after_append(scope.vm(), col_now, kv_live, new_entry_idx, 1)?;
    Ok(())
}

pub fn set_delete(vm: &mut Vm, col_ptr: HeapPtr32, key: Value) -> bool {
    if let Some(deleted) = crate::collection_hash::try_hashed_delete(vm, col_ptr, key, 1) {
        return deleted;
    }
    let entries = unsafe { (*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell)).entries };
    if entries.is_null() {
        return false;
    }
    let raw = vm.heap.ptr_to_raw(entries);
    let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
    let slots = unsafe {
        core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            len,
        )
    };
    for s in slots.iter_mut() {
        if *s != SmallValue::EMPTY && same_value_zero(vm, vm.unpack_small_value(*s), key) {
            *s = SmallValue::EMPTY;
            unsafe {
                let c = vm.heap.ptr_to_raw(col_ptr) as *mut CollectionCell;
                (*c).header.extra = (*c).header.extra.saturating_sub(1);
            }
            return true;
        }
    }
    false
}

pub fn collection_clear(vm: &mut Vm, col_ptr: HeapPtr32) -> Result<(), OutOfMemory> {
    let (has_iter, old_cap) = unsafe {
        let c = &*(vm.heap.ptr_to_raw(col_ptr) as *const CollectionCell);
        let iterated = matches!(c.header.kind(), Some(CellKind::Map | CellKind::Set))
            && (c.header.flags() & FLAG_COLL_HAS_ITER) != 0
            && !c.entries.is_null();
        let cap = if iterated { (*(vm.heap.ptr_to_raw(c.entries) as *const CellHeader)).extra } else { 0 };
        (iterated, cap)
    };
    if has_iter {
        let mut scope = vm.root_scope();
        let h_col = scope.root(Value::from_object(col_ptr));
        // A small collection that is cleared and refilled keeps its capacity, as the in-place
        // clear below does; a large one starts over small so the clear releases memory.
        let cap = old_cap.clamp(8, 64);
        let new_entries = scope.vm().alloc_gc(sv_array_size(cap))?;
        let col_live = scope.get_ptr(h_col);
        let vm = scope.vm();
        let (old_entries, still_has_iter, stride) = unsafe {
            let c = vm.heap.ptr_to_raw(col_live) as *mut CollectionCell;
            let kind = (*c).header.kind().unwrap();
            let flags = (*c).header.flags();
            let old = (*c).entries;
            let dst_raw = vm.heap.ptr_to_raw(new_entries);
            let dst = dst_raw as *mut SmallValueArrayCell;
            (*dst).header = CellHeader::new(CellKind::SmallValueArray, 0, 0, cap);
            (*dst).len = 0;
            (*dst).pad = 0;
            core::slice::from_raw_parts_mut(
                dst_raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
                cap as usize,
            )
            .fill(SmallValue::EMPTY);
            (*c).header = CellHeader::new(kind, flags, 0, 0);
            (*c).entries = new_entries;
            (*c).hash_table = HeapPtr32::NULL;
            (*c).pad = 0;
            let st = if kind == CellKind::Map { 2usize } else { 1usize };
            (old, (flags & FLAG_COLL_HAS_ITER) != 0, st)
        };
        vm.heap.write_barrier_ptr(col_live, new_entries);
        if still_has_iter && !old_entries.is_null() {
            retire_entries_as_tombstone(vm, old_entries, new_entries, TOMBSTONE_KIND_CLEAR, stride);
        }
        return Ok(());
    }
    unsafe {
        let c = vm.heap.ptr_to_raw(col_ptr) as *mut CollectionCell;
        let kind = (*c).header.kind().unwrap();
        let flags = (*c).header.flags();
        (*c).header = CellHeader::new(kind, flags, 0, 0);
        (*c).hash_table = HeapPtr32::NULL;
        (*c).pad = 0;
        let entries = (*c).entries;
        if !entries.is_null() {
            let raw = vm.heap.ptr_to_raw(entries);
            let ea = raw as *mut SmallValueArrayCell;
            let old_len = (*ea).len as usize;
            if old_len > 0 {
                let slots = core::slice::from_raw_parts_mut(
                    raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
                    old_len,
                );
                slots.fill(SmallValue::EMPTY);
            }
            (*ea).len = 0;
        }
    }
    Ok(())
}

pub use crate::iter_ops::{make_iter_result_obj, make_iterator_obj};

#[path = "collections_builtins.rs"]
pub(crate) mod collections_builtins;
pub use collections_builtins::{
    builtin_map_ctor, builtin_map_method, builtin_set_ctor, builtin_set_method,
    builtin_weakmap_ctor, builtin_weakmap_method, builtin_weakset_ctor, builtin_weakset_method,
    collect_iterable, collect_iterable_with_method,
};
pub use crate::proxy::*;
