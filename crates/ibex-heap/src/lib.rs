//! iOS-safe contiguous `cage_base + offset32` heap, STW generational GC, >16 KiB external
//! payloads, and `HostArena` copy-on-promotion.
//!
//! @ref LLP 0001#32-ios-safe-heap-cage-and-stop-the-world-generational-gc — cage & generational GC

pub mod cage;
pub mod cell;
pub mod ept;
pub mod ept_core;
pub mod external;
pub mod gc;
pub mod gc_telemetry;
mod gc_tombstone;
pub(crate) mod live_cell_index;
#[cfg(feature = "shared-memory")]
pub mod shared_mem;

pub use cage::HARDENED_VA_RESERVATION_BYTES;
pub use ept::{
    EPT_ARENA_BIT, EPT_FLAG_BORROWED, EPT_GEN_MASK, EPT_GEN_SHIFT, EPT_INDEX_MASK,
    EPT_KIND_BIGINT, EPT_KIND_BUFFER, EPT_KIND_BUFFER_RO, EPT_KIND_BUFFER_SHARED, EPT_KIND_EMPTY,
    EPT_KIND_STRING, EptEntry, ExternalPointerTable,
};
pub use external::{ExternalBacking, ExternalPayload};
#[cfg(feature = "shared-memory")]
pub use shared_mem::{AtomicRmwOp, SharedBacking};

pub use cell::{
    ArrayBufferCell, ArrayCell, BigIntCell, BoxedDoubleCell, CellHeader, CellKind, ClosureCell,
    CollectionCell, DoubleArrayCell, ElementsKind, FLAG_AB_RESIZABLE, FLAG_AB_SHARED,
    FLAG_ARRAY_HAS_INDEX_PROPS, FLAG_CAP_DENIED, FLAG_CELL_IS_PROTO, FLAG_COLL_HAS_ITER, FLAG_COW, FLAG_DATAVIEW,
    FLAG_ENTRIES_TOMBSTONE, FLAG_EXTERNAL,
    FLAG_FN_LENGTH_DELETED, FLAG_FN_NAME_DELETED, FLAG_FORWARDED, FLAG_FROZEN, FLAG_HOST_ARENA,
    FLAG_IMMUTABLE_PROTO, FLAG_MARKED, FLAG_NF_BOUND_PTR, FLAG_NON_EXTENSIBLE, FLAG_OBJ_NON_CONFIG,
    FLAG_PROMISE_UNHANDLED, FLAG_REMEMBERED, FLAG_TA_AUTO_LEN, FLAG_TA_CUSTOM_PROTO,
    FLAG_TWO_BYTE, FLAG_WEAK_ENTRIES, NativeFnCell, ObjectCell, PromiseCell, ProxyCell, RegExpCell,
    SmallValueArrayCell, StringExternalCell, StringInlineCell, StringSliceCell, TOMBSTONE_KIND_CLEAR,
    TOMBSTONE_KIND_COMPACT, TOMBSTONE_KIND_GROW, TypedArrayCell,
    TypedArrayKind, UpvalCell, WeakRefCell, align8, cell_byte_size, checked_cell_byte_size,
    closure_size, double_array_size, object_size, string_inline_size, sv_array_size,
};
pub use gc::{
    DEFAULT_MAX_HEAP_BYTES, DEFAULT_NURSERY_BYTES, Heap, HeapLayout, HostArena,
    LARGE_PAYLOAD_THRESHOLD, OutOfMemory, RootVisitor, SlotVisitor, TEMPLATE_END,
};
pub use gc_telemetry::{GC_HIST_BUCKETS, HeapStats, pause_bucket_index, scan_cell_pointers};
pub use gc_tombstone::{resolve_tombstone_chain, resolve_tombstone_chain_compressing};

#[cfg(test)]
mod tests {
    mod cheney;

    use super::*;
    use ibex_value::{HeapPtr32, SmallValue, Value};

    pub(super) struct VecRoots(pub(super) Vec<Value>);
    impl RootVisitor for VecRoots {
        fn visit_native_cursors(&mut self, _f: &mut dyn FnMut(&mut HeapPtr32, &mut u32)) {}
        fn for_each_active_cursor_col(&self, _f: &mut dyn FnMut(HeapPtr32)) {}
        fn visit_roots(&mut self, visitor: &mut dyn SlotVisitor) {
            for v in &mut self.0 {
                visitor.visit_value(v);
            }
        }
    }

    #[cfg(all(windows, target_arch = "x86_64"))]
    #[test]
    fn compaction_reuses_retired_pages() {
        for hardened in [false, true] {
            let mut heap = Heap::new_with_hardened_va(16 << 20, hardened).unwrap();
            let mut roots = VecRoots(Vec::new());
            // Each round exceeds the 256 KiB nursery discard threshold.
            for round in 0..8 {
                for i in 0..20_000 {
                    let ptr = heap
                        .alloc_gc(size_of::<BoxedDoubleCell>(), &mut roots)
                        .unwrap();
                    // SAFETY: Initialize each fresh cell before publishing its root.
                    unsafe {
                        heap.ptr_to_raw(ptr)
                            .cast::<BoxedDoubleCell>()
                            .write(BoxedDoubleCell {
                                header: CellHeader::new(CellKind::BoxedDouble, 0, 0, 0),
                                value: (round * 20_000 + i) as f64,
                            });
                    }
                    roots.0.push(Value::from_cell(ptr));
                }
                heap.collect_major(&mut roots).unwrap();
                for (i, value) in roots.0.iter().enumerate() {
                    // SAFETY: All roots hold live boxed doubles after evacuation.
                    let cell = unsafe {
                        &*heap
                            .ptr_to_raw(value.as_ptr().unwrap())
                            .cast::<BoxedDoubleCell>()
                    };
                    assert_eq!(cell.value, (round * 20_000 + i) as f64);
                }
                roots.0.clear();
            }
        }
    }

    #[cfg(feature = "native-buffers")]
    #[test]
    fn native_buffer_expires_without_taking_ownership_of_the_bytes() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());
        let mut bytes = [7u8; 64];
        let len = bytes.len();
        let ptr = bytes.as_mut_ptr();
        for young in [true, false] {
            // SAFETY: the stack storage outlives each registration and is
            // accessed exclusively via the registered pointer until swept.
            let (id, handle, token) =
                unsafe { heap.alloc_native_external_gc(ptr, len, EPT_KIND_BUFFER, &mut roots) }
                    .unwrap();
            assert_eq!(heap.external_bytes, len);
            assert!(heap.take_external(id).is_none());
            let data = &mut heap.externals[id as usize].data;
            assert!(data.as_slice().is_none());
            assert!(data.as_ept_ptr().is_none());
            assert_eq!(heap.ept.resolve_buffer_rw(handle), Some((ptr, len)));
            assert_eq!(token.strong_count(), 1);
            if young {
                heap.register_young_external(id);
                heap.collect_minor(&mut roots).unwrap();
            } else {
                heap.collect_major(&mut roots).unwrap();
            }
            assert!(heap.ept.resolve_buffer_rw(handle).is_none());
            assert_eq!(token.strong_count(), 0);
            assert_eq!(heap.external_bytes, 0);
        }
        assert_eq!(bytes, [7u8; 64]);
    }

    #[test]
    fn nursery_alloc_minor_and_major_gc_preserve_live_graph() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());

        // Allocate an object with 2 inline slots: slot0 = Smi(42), slot1 = BoxedDouble(3.5)
        let bd = heap.alloc_gc(16, &mut roots).unwrap();
        unsafe {
            let p = heap.ptr_to_raw(bd) as *mut BoxedDoubleCell;
            (*p).header = CellHeader::new(CellKind::BoxedDouble, 0, 0, 0);
            (*p).value = 3.5;
        }
        roots.0.push(Value::from_cell(bd));

        let obj = heap.alloc_gc(object_size(2), &mut roots).unwrap();
        let bd_now = roots.0.pop().unwrap().as_ptr().unwrap();
        unsafe {
            let p = heap.ptr_to_raw(obj) as *mut ObjectCell;
            (*p).header = CellHeader::new(CellKind::Object, 0, 2, 7);
            (*p).overflow = HeapPtr32::NULL;
            (*p).proto = HeapPtr32::NULL;
            let slots = (p as *mut u8).add(16) as *mut SmallValue;
            *slots.add(0) = SmallValue::from_smi(42).unwrap();
            *slots.add(1) = SmallValue::from_boxed_double(bd_now);
        }
        roots.0.push(Value::from_object(obj));

        // Trigger minor GC + major GC and verify object + boxed double survive intact!
        heap.collect_minor(&mut roots).unwrap();
        assert!(heap.minor_gcs >= 1);
        heap.collect_major(&mut roots).unwrap();
        assert!(heap.major_gcs >= 1);

        let moved = roots.0[0].as_ptr().unwrap();
        unsafe {
            let p = heap.ptr_to_raw(moved) as *const ObjectCell;
            assert_eq!((*p).header.extra, 7);
            let slots = (p as *const u8).add(16) as *const SmallValue;
            assert_eq!((*slots.add(0)).as_smi(), Some(42));
            let bd_ptr = (*slots.add(1)).as_ptr().unwrap();
            let bd_cell = &*(heap.ptr_to_raw(bd_ptr) as *const BoxedDoubleCell);
            assert_eq!(bd_cell.value, 3.5);
        }
    }

    #[test]
    fn minor_scan_steps_over_unused_capacity_before_an_aliased_child() {
        for kind in [CellKind::SmallValueArray, CellKind::DictStorage] {
            for fail in [false, true] {
                let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
                let stress = heap.gc_stress;
                heap.gc_stress = false;
                let storage = heap.try_alloc_nursery(sv_array_size(13)).unwrap();
                let obj = heap.try_alloc_nursery(object_size(2)).unwrap();
                let child = heap.try_alloc_nursery(core::mem::size_of::<BoxedDoubleCell>()).unwrap();
                unsafe {
                    let p = heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
                    *p = SmallValueArrayCell {
                        header: CellHeader::new(kind, 0, 0, 13),
                        len: 1,
                        pad: 0,
                    };
                    *p.add(1).cast::<[SmallValue; 13]>() = [SmallValue::EMPTY; 13];
                    *p.add(1).cast::<SmallValue>() = SmallValue::from_object(obj);
                    let q = heap.ptr_to_raw(obj).cast::<ObjectCell>();
                    *q = ObjectCell {
                        header: CellHeader::new(CellKind::Object, FLAG_NON_EXTENSIBLE, 2, 17),
                        overflow: HeapPtr32::NULL,
                        proto: HeapPtr32::NULL,
                    };
                    *q.add(1).cast::<[SmallValue; 2]>() = [SmallValue::from_boxed_double(child); 2];
                    *heap.ptr_to_raw(child).cast::<BoxedDoubleCell>() = BoxedDoubleCell {
                        header: CellHeader::new(CellKind::BoxedDouble, 0, 0, 0),
                        value: -1.25,
                    };
                }
                heap.gc_stress = stress;
                if fail {
                    heap.evac_fault = Some(gc::EvacFault::OnceAfter(2));
                }
                let mut roots = VecRoots(vec![Value::from_cell(storage), Value::from_object(obj)]);
                heap.collect_minor(&mut roots).unwrap();
                assert_eq!(heap.major_gcs, u64::from(fail));
                let moved = roots.0[1].as_ptr().unwrap();
                unsafe {
                    let p = heap.ptr_to_raw(roots.0[0].as_ptr().unwrap()).cast::<SmallValueArrayCell>();
                    assert_eq!((*p.add(1).cast::<SmallValue>()).as_ptr(), Some(moved));
                    let q = heap.ptr_to_raw(moved).cast::<ObjectCell>();
                    let [a, b] = *q.add(1).cast::<[SmallValue; 2]>();
                    assert_eq!(a, b);
                    let next = a.as_ptr().unwrap();
                    assert_ne!(next, child);
                    assert_eq!((*heap.ptr_to_raw(next).cast::<BoxedDoubleCell>()).value, -1.25);
                }
            }
        }
    }

    #[test]
    fn compact_containers_preserve_aliases_during_minor_gc_and_oom_recovery() {
        for escalate in [false, true] {
            let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
            let stress = heap.gc_stress;
            heap.gc_stress = false;
            let mut roots = VecRoots(Vec::new());
            let record = heap.alloc_gc(object_size(1), &mut roots).unwrap();
            let array = heap.alloc_gc(core::mem::size_of::<ArrayCell>(), &mut roots).unwrap();
            // The one-slot record and the array refer to each other.
            unsafe {
                let p = heap.ptr_to_raw(record).cast::<ObjectCell>();
                *p = ObjectCell {
                    header: CellHeader::new(CellKind::Object, FLAG_OBJ_NON_CONFIG, 1, 21),
                    overflow: HeapPtr32::NULL,
                    proto: HeapPtr32::NULL,
                };
                *p.add(1).cast::<SmallValue>() = SmallValue::from_object(array);
                *heap.ptr_to_raw(array).cast::<ArrayCell>() = ArrayCell {
                    header: CellHeader::new(CellKind::Array, 0, ElementsKind::PackedValues as u16, 0),
                    proto: HeapPtr32::NULL,
                    storage: HeapPtr32::NULL,
                    props: record,
                    shape_id: 7,
                };
            }
            heap.gc_stress = stress;
            roots.0.extend([array, record, array].map(Value::from_object));
            if escalate {
                heap.evac_fault = Some(gc::EvacFault::OnceAfter(1));
            }
            heap.collect_minor(&mut roots).unwrap();
            assert_eq!(heap.major_gcs, u64::from(escalate));
            assert_eq!(roots.0[0], roots.0[2]);
            let array = roots.0[0].as_ptr().unwrap();
            let record = roots.0[1].as_ptr().unwrap();
            unsafe {
                let a = &*heap.ptr_to_raw(array).cast::<ArrayCell>();
                assert_eq!((a.props, a.shape_id), (record, 7));
                let p = heap.ptr_to_raw(record).cast::<ObjectCell>();
                assert_eq!((*p).header.extra, 21);
                assert_ne!((*p).header.flags() & FLAG_OBJ_NON_CONFIG, 0);
                assert_eq!((*p.add(1).cast::<SmallValue>()).as_ptr(), Some(array));
            }
        }
    }

    #[test]
    fn weak_storage_defers_evacuation_but_relocates_its_initialized_slots() {
        struct Rewrite(usize);
        impl SlotVisitor for Rewrite {
            fn visit_ptr(&mut self, _: &mut HeapPtr32) {}
            fn visit_small_value(&mut self, slot: &mut SmallValue) {
                self.0 += 1;
                *slot = SmallValue::UNDEFINED;
            }
        }

        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        heap.gc_stress = false;
        let size = sv_array_size(17);
        let storage = heap.try_alloc_nursery(size).unwrap();
        let mut rewrite = Rewrite(0);
        // SAFETY: the allocation has the full reserved capacity, including the unused tail.
        unsafe {
            let p = heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
            *p = SmallValueArrayCell {
                header: CellHeader::new(CellKind::SmallValueArray, FLAG_WEAK_ENTRIES, 0, 17),
                len: 9,
                pad: 0,
            };
            let original = SmallValue::from_object(storage);
            *p.add(1).cast::<[SmallValue; 17]>() = [original; 17];
            let base = heap.cage_base();
            assert_eq!(gc_telemetry::scan_cell_pointers_with(base, storage, &mut rewrite), size);
            assert_eq!(rewrite.0, 0);
            let _ = gc_telemetry::scan_cell_slots::<false, true, _>(base, storage, &mut rewrite);
            assert_eq!(rewrite.0, 9);
            let slots = &*p.add(1).cast::<[SmallValue; 17]>();
            assert_eq!(slots[..9], [SmallValue::UNDEFINED; 9]);
            assert_eq!(slots[9..], [original; 8]);
        }
    }

    #[test]
    fn integer_runs_and_mixed_storage_keep_every_reference_and_custom_visit() {
        struct Count(usize);
        impl SlotVisitor for Count {
            fn visit_ptr(&mut self, _: &mut HeapPtr32) {}
            fn visit_small_value(&mut self, _: &mut SmallValue) {
                self.0 += 1;
            }
        }

        for index in 8..19 {
            let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
            let stress = heap.gc_stress;
            heap.gc_stress = false;
            let storage = heap.try_alloc_nursery(sv_array_size(19)).unwrap();
            let child = heap.try_alloc_nursery(object_size(0)).unwrap();
            heap.gc_stress = stress;
            let mut count = Count(0);
            let mut expected = [SmallValue::UNDEFINED; 19];
            for (i, value) in expected.iter_mut().enumerate() {
                *value = SmallValue::from_smi(i as i32 - 9).unwrap();
            }
            expected[index] = SmallValue::from_object(child);
            unsafe {
                *heap.ptr_to_raw(child).cast::<ObjectCell>() = ObjectCell {
                    header: CellHeader::new(CellKind::Object, 0, 0, 7),
                    proto: HeapPtr32::NULL,
                    overflow: HeapPtr32::NULL,
                };
                let p = heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
                *p = SmallValueArrayCell {
                    header: CellHeader::new(CellKind::SmallValueArray, 0, 0, 19),
                    len: 19,
                    pad: 0,
                };
                *p.add(1).cast::<[SmallValue; 19]>() = expected;
                scan_cell_pointers(heap.cage_base(), storage, &mut count);
            }
            assert_eq!(count.0, 19);

            let mut roots = VecRoots(vec![Value::from_cell(storage)]);
            for major in [false, true] {
                if major {
                    heap.collect_major(&mut roots).unwrap();
                } else {
                    heap.collect_minor(&mut roots).unwrap();
                }
                let moved = roots.0[0].as_ptr().unwrap();
                let p = heap.ptr_to_raw(moved).cast::<SmallValueArrayCell>();
                let actual = unsafe { *p.add(1).cast::<[SmallValue; 19]>() };
                assert_ne!(actual[index], expected[index]);
                let next = actual[index].as_ptr().unwrap();
                assert_eq!(unsafe { (*heap.ptr_to_raw(next).cast::<CellHeader>()).extra }, 7);
                expected[index] = SmallValue::from_object(next);
                assert_eq!(actual, expected);
            }
        }
    }

    #[test]
    fn record_and_storage_preserve_trailing_fields_and_aliases() {
        for cap in 1u16..=7 {
            for fail in [false, true] {
                let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
                let stress = heap.gc_stress;
                heap.gc_stress = false;
                let mut roots = VecRoots(Vec::new());
                let n = 2 * u32::from(cap);
                let record = heap.alloc_gc(object_size(cap), &mut roots).unwrap();
                let storage = heap.alloc_gc(sv_array_size(n), &mut roots).unwrap();
                unsafe {
                    let p = heap.ptr_to_raw(record).cast::<ObjectCell>();
                    *p = ObjectCell {
                        header: CellHeader::new(CellKind::Object, FLAG_NON_EXTENSIBLE, cap, 88),
                        overflow: storage,
                        proto: HeapPtr32::NULL,
                    };
                    let slots = p.add(1).cast::<SmallValue>();
                    for i in 0..usize::from(cap) {
                        *slots.add(i) = SmallValue::from_object(record);
                    }
                    let a = heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
                    *a = SmallValueArrayCell {
                        header: CellHeader::new(CellKind::SmallValueArray, 0, 0, n),
                        len: n,
                        pad: 0,
                    };
                    let data = a.add(1).cast::<SmallValue>();
                    for i in 0..n as usize {
                        *data.add(i) = SmallValue::from_object(record);
                    }
                }
                heap.gc_stress = stress;
                roots.0.extend([Value::from_object(record); 2]);
                if fail {
                    heap.evac_fault = Some(gc::EvacFault::OnceAfter(1));
                }
                heap.collect_minor(&mut roots).unwrap();
                assert_eq!(heap.major_gcs, u64::from(fail));
                assert_eq!(roots.0[0], roots.0[1]);
                let moved = roots.0[0].as_ptr().unwrap();
                assert_ne!(moved, record);
                unsafe {
                    let p = heap.ptr_to_raw(moved).cast::<ObjectCell>();
                    assert_eq!((*p).header.aux(), cap);
                    assert_eq!((*p).header.extra, 88);
                    assert_ne!((*p).header.flags() & FLAG_NON_EXTENSIBLE, 0);
                    assert_ne!((*p).overflow, storage);
                    let a = heap.ptr_to_raw((*p).overflow).cast::<SmallValueArrayCell>();
                    assert_eq!(((*a).header.extra, (*a).len), (n, n));
                    for (data, len) in [(p.add(1).cast::<SmallValue>(), u32::from(cap)), (a.add(1).cast(), n)] {
                        for i in 0..len as usize {
                            assert_eq!((*data.add(i)).as_ptr(), Some(moved));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn host_arena_strings_copy_on_promote_and_release_cleanly() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let (ept_handle, len) = heap
            .host_arena_push_bytes(b"caltrain_express".to_vec().into_boxed_slice())
            .unwrap();

        let mut roots = VecRoots(Vec::new());
        let s = heap
            .alloc_gc(core::mem::size_of::<StringExternalCell>(), &mut roots)
            .unwrap();
        unsafe {
            let cell = heap.ptr_to_raw(s) as *mut StringExternalCell;
            (*cell).header =
                CellHeader::new(CellKind::StringExternal, FLAG_HOST_ARENA, 0, len as u32);
            (*cell).hash = 0x1234;
            (*cell).ext_id = 0;
            (*cell).ept_handle = ept_handle;
            (*cell).ept_pad = 0;
            (*cell).byte_len = len as u32;
            (*cell).pad = 0;
        }
        roots.0.push(Value::from_string(s));

        // End turn -> copy-on-promotes surviving HostArena string into old-gen StringInline, then frees HostArena!
        heap.end_host_arena(&mut roots).unwrap();
        let promoted = roots.0[0].as_ptr().unwrap();
        unsafe {
            let cell = &*(heap.ptr_to_raw(promoted) as *const StringInlineCell);
            assert_eq!(cell.header.kind(), Some(CellKind::StringInline));
            assert_eq!(cell.byte_len as usize, len);
            let bytes = core::slice::from_raw_parts(
                heap.ptr_to_raw(promoted)
                    .add(core::mem::size_of::<StringInlineCell>()),
                len,
            );
            assert_eq!(bytes, b"caltrain_express");
        }
    }

    #[test]
    fn external_payload_swept_when_unreachable_and_cap_enforced() {
        let mut heap = Heap::new(4 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());
        let (ext_id, _) = heap
            .alloc_external(vec![7u8; 2 * 1024 * 1024].into_boxed_slice(), EPT_KIND_BUFFER)
            .unwrap();
        assert!(heap.external_slice(ext_id).is_some());
        // Trying to exceed 4 MiB cap fails cleanly
        assert!(
            heap.alloc_external(vec![0u8; 3 * 1024 * 1024].into_boxed_slice(), EPT_KIND_BUFFER)
                .is_err()
        );
        // Major GC sweeps unrooted external payload, freeing space!
        heap.collect_major(&mut roots).unwrap();
        assert!(heap.external_slice(ext_id).is_none());
        assert!(
            heap.alloc_external(vec![1u8; 2 * 1024 * 1024].into_boxed_slice(), EPT_KIND_BUFFER)
                .is_ok()
        );
    }

    #[test]
    fn weakmap_ephemeron_fixpoint_retains_transitive_chain_and_clears_dead_key() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());

        let alloc_obj = |heap: &mut Heap, roots: &mut VecRoots, tag: u32| -> HeapPtr32 {
            let p = heap.alloc_gc(object_size(0), roots).unwrap();
            unsafe {
                let o = heap.ptr_to_raw(p) as *mut ObjectCell;
                (*o).header = CellHeader::new(CellKind::Object, 0, 0, tag);
                (*o).overflow = HeapPtr32::NULL;
                (*o).proto = HeapPtr32::NULL;
            }
            p
        };

        // k1 (rooted) -> k2 (only reachable via wm[k1]) -> val (only reachable via wm[k2])
        // k3 (unrooted) -> dead_val (unrooted)
        let k1 = alloc_obj(&mut heap, &mut roots, 101);
        roots.0.push(Value::from_object(k1));
        let k2 = alloc_obj(&mut heap, &mut roots, 102);
        roots.0.push(Value::from_object(k2));
        let val = alloc_obj(&mut heap, &mut roots, 103);
        roots.0.push(Value::from_object(val));
        let k3 = alloc_obj(&mut heap, &mut roots, 104);
        roots.0.push(Value::from_object(k3));
        let dead_val = alloc_obj(&mut heap, &mut roots, 105);
        roots.0.push(Value::from_object(dead_val));

        let entries = heap.alloc_gc(sv_array_size(6), &mut roots).unwrap();
        unsafe {
            let ea = heap.ptr_to_raw(entries) as *mut SmallValueArrayCell;
            (*ea).header = CellHeader::new(CellKind::SmallValueArray, FLAG_WEAK_ENTRIES, 0, 6);
            (*ea).len = 6;
            (*ea).pad = 0;
        }
        roots.0.push(Value::from_cell(entries));
        let wm = heap
            .alloc_gc(core::mem::size_of::<CollectionCell>(), &mut roots)
            .unwrap();

        let entries = roots.0.pop().unwrap().as_ptr().unwrap();
        let dead_val = roots.0.pop().unwrap().as_ptr().unwrap();
        let k3 = roots.0.pop().unwrap().as_ptr().unwrap();
        let val = roots.0.pop().unwrap().as_ptr().unwrap();
        let k2 = roots.0.pop().unwrap().as_ptr().unwrap();
        let k1 = roots.0[0].as_ptr().unwrap();
        // Keep ONLY k1 and wm rooted! k2, val, k3, dead_val are NOT directly rooted.
        roots.0.push(Value::from_object(wm));

        unsafe {
            let ea = heap.ptr_to_raw(entries) as *mut SmallValueArrayCell;
            let slots = (ea as *mut u8).add(16) as *mut SmallValue;
            // Put k2 -> val BEFORE k1 -> k2 to prove true multi-iteration fixpoint convergence!
            *slots.add(0) = SmallValue::from_object(k2);
            *slots.add(1) = SmallValue::from_object(val);
            *slots.add(2) = SmallValue::from_object(k1);
            *slots.add(3) = SmallValue::from_object(k2);
            *slots.add(4) = SmallValue::from_object(k3);
            *slots.add(5) = SmallValue::from_object(dead_val);

            let wc = heap.ptr_to_raw(wm) as *mut CollectionCell;
            (*wc).header = CellHeader::new(CellKind::WeakMap, 0, 0, 3);
            (*wc).proto = HeapPtr32::NULL;
            (*wc).entries = entries;
            (*wc).props = HeapPtr32::NULL;
            (*wc).reserved = 0;
            (*wc).hash_table = HeapPtr32::NULL;
            (*wc).pad = 0;
        }

        // Run both minor and major GC!
        heap.collect_minor(&mut roots).unwrap();
        heap.collect_major(&mut roots).unwrap();

        let wm_now = roots.0[1].as_ptr().unwrap();
        unsafe {
            let wc = &*(heap.ptr_to_raw(wm_now) as *const CollectionCell);
            let ea = &*(heap.ptr_to_raw(wc.entries) as *const SmallValueArrayCell);
            let slots =
                (ea as *const SmallValueArrayCell as *const u8).add(16) as *const SmallValue;
            // Entry 0 (k2 -> val) and Entry 1 (k1 -> k2) MUST survive and point to valid cells!
            let k2_now = (*slots.add(0)).as_ptr().expect("k2 survives via k1");
            let val_now = (*slots.add(1)).as_ptr().expect("val survives via k2");
            let k1_now = (*slots.add(2)).as_ptr().expect("k1 rooted");
            assert_eq!(
                (*(heap.ptr_to_raw(k1_now) as *const ObjectCell))
                    .header
                    .extra,
                101
            );
            assert_eq!(
                (*(heap.ptr_to_raw(k2_now) as *const ObjectCell))
                    .header
                    .extra,
                102
            );
            assert_eq!(
                (*(heap.ptr_to_raw(val_now) as *const ObjectCell))
                    .header
                    .extra,
                103
            );
            // Entry 2 (k3 -> dead_val) MUST be tombstoned!
            assert_eq!(*slots.add(4), SmallValue::EMPTY);
            assert_eq!(*slots.add(5), SmallValue::EMPTY);
        }
    }

    #[test]
    fn snapshot_export_restore_rebinds_external_arraybuffer_and_typedarray_ptrs() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());
        let (ext_id, ept_h) = heap
            .alloc_external(vec![10u8, 20, 30, 40].into_boxed_slice(), EPT_KIND_BUFFER)
            .unwrap();

        let ab = heap
            .alloc_gc(core::mem::size_of::<ArrayBufferCell>(), &mut roots)
            .unwrap();
        unsafe {
            let c = heap.ptr_to_raw(ab) as *mut ArrayBufferCell;
            (*c).header = CellHeader::new(CellKind::ArrayBuffer, FLAG_EXTERNAL, 0, 4);
            (*c).ext_id = ext_id;
            (*c).proto = HeapPtr32::NULL;
            (*c).ept_handle = ept_h;
            (*c).ept_pad = 0;
            (*c).props = HeapPtr32::NULL;
            (*c).pad = 0;
        }
        roots.0.push(Value::from_object(ab));

        let ta = heap
            .alloc_gc(core::mem::size_of::<TypedArrayCell>(), &mut roots)
            .unwrap();
        let ab_now = roots.0[0].as_ptr().unwrap();
        unsafe {
            let c = heap.ptr_to_raw(ta) as *mut TypedArrayCell;
            (*c).header = CellHeader::new(CellKind::TypedArray, 0, TypedArrayKind::Uint8 as u16, 2);
            (*c).buffer = ab_now;
            (*c).byte_offset = 1;
            (*c).byte_len = 2;
            (*c).proto = HeapPtr32::NULL;
            (*c).ept_handle = ept_h;
            (*c).ept_pad = 0;
            (*c).props = HeapPtr32::NULL;
            (*c).pad = 0;
        }
        roots.0.push(Value::from_object(ta));

        heap.collect_major(&mut roots).unwrap();
        let tpl = heap.template_snapshot().to_vec();
        let (_, old_in_b, old_bytes) = heap.old_space_snapshot();
        let old_bytes = old_bytes.to_vec();
        let exts: Vec<ExternalPayload> = heap
            .externals_ref()
            .iter()
            .map(|e| ExternalPayload {
                data: e.data.clone(),
                used_len: e.used_len,
                marked: e.marked,
                live: e.live,
                young: false,
            })
            .collect();
        let ta_ptr = roots.0[1].as_ptr().unwrap();
        drop(heap); // Original external Box<[u8]> memory is now freed!

        let mut heap2 = Heap::new(8 * 1024 * 1024).unwrap();
        heap2
            .restore_snapshot_regions(&tpl, old_in_b, &old_bytes, exts)
            .unwrap();
        unsafe {
            let ta_cell = &*(heap2.ptr_to_raw(ta_ptr) as *const TypedArrayCell);
            let slice = heap2
                .ept
                .resolve_subslice(
                    ta_cell.ept_handle,
                    EPT_KIND_BUFFER,
                    ta_cell.byte_offset as usize,
                    2,
                )
                .unwrap();
            assert_eq!(slice, &[20u8, 30u8]);
        }
    }

    mod callbacks;

    #[test]
    fn minor_gc_oom_during_remembered_set_recovers_via_major_gc() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        heap.gc_stress = false;
        let mut roots = VecRoots(Vec::new());

        // Allocate an object and promote it to old gen so it becomes a remembered container.
        let old_obj = heap.alloc_gc(object_size(2), &mut roots).unwrap();
        unsafe {
            let p = heap.ptr_to_raw(old_obj) as *mut ObjectCell;
            (*p).header = CellHeader::new(CellKind::Object, 0, 2, 11);
            (*p).overflow = HeapPtr32::NULL;
            (*p).proto = HeapPtr32::NULL;
            let slots = (p as *mut u8).add(16) as *mut SmallValue;
            *slots.add(0) = SmallValue::UNDEFINED;
            *slots.add(1) = SmallValue::UNDEFINED;
        }
        roots.0.push(Value::from_object(old_obj));
        heap.collect_minor(&mut roots).unwrap();
        let old_obj = roots.0[0].as_ptr().unwrap();
        assert!(!heap.is_nursery(old_obj));

        // Allocate two nursery boxed doubles and wire both into old_obj (triggering write barrier).
        let n1 = heap.alloc_gc(16, &mut roots).unwrap();
        let n2 = heap.alloc_gc(16, &mut roots).unwrap();
        assert!(heap.is_nursery(n1));
        assert!(heap.is_nursery(n2));
        unsafe {
            let b1 = heap.ptr_to_raw(n1) as *mut BoxedDoubleCell;
            (*b1).header = CellHeader::new(CellKind::BoxedDouble, 0, 0, 0);
            (*b1).value = 12.5;
            let b2 = heap.ptr_to_raw(n2) as *mut BoxedDoubleCell;
            (*b2).header = CellHeader::new(CellKind::BoxedDouble, 0, 0, 0);
            (*b2).value = 99.25;

            let p = heap.ptr_to_raw(old_obj) as *mut ObjectCell;
            let slots = (p as *mut u8).add(16) as *mut SmallValue;
            *slots.add(0) = SmallValue::from_boxed_double(n1);
            *slots.add(1) = SmallValue::from_boxed_double(n2);
        }
        heap.write_barrier_ptr(old_obj, n1);
        heap.write_barrier_ptr(old_obj, n2);
        // Also root n1 directly so minor GC evacuates n1 into old from-space before faulting on n2
        // during remembered-set scanning!
        roots.0.push(Value::from_cell(n1));

        heap.evac_fault = Some(gc::EvacFault::OnceAfter(1));
        let major_before = heap.major_gcs;
        heap.collect_minor(&mut roots).unwrap();
        assert_eq!(
            heap.major_gcs,
            major_before + 1,
            "minor GC OOM must fall back to major GC"
        );
        assert!(
            !heap.is_poisoned(),
            "successful major GC recovery must not poison heap"
        );

        // Verify remembered flag is cleared and all references resolve to live to-space cells.
        let old_now = roots.0[0].as_ptr().unwrap();
        let n1_root_now = roots.0[1].as_ptr().unwrap();
        unsafe {
            let p = heap.ptr_to_raw(old_now) as *const ObjectCell;
            assert_eq!((*p).header.flags() & FLAG_REMEMBERED, 0);
            assert_eq!((*p).header.extra, 11);
            let slots = (p as *const u8).add(16) as *const SmallValue;
            let slot0_ptr = (*slots.add(0)).as_ptr().unwrap();
            let slot1_ptr = (*slots.add(1)).as_ptr().unwrap();
            assert_eq!(
                slot0_ptr, n1_root_now,
                "nursery cell forwarded during aborted minor GC must resolve to the same to-space copy"
            );
            assert!(!heap.is_nursery(slot0_ptr));
            assert!(!heap.is_nursery(slot1_ptr));
            assert_eq!(
                (*(heap.ptr_to_raw(slot0_ptr) as *const BoxedDoubleCell)).value,
                12.5
            );
            assert_eq!(
                (*(heap.ptr_to_raw(slot1_ptr) as *const BoxedDoubleCell)).value,
                99.25
            );
        }
    }

    #[test]
    fn major_gc_oom_during_evacuation_preserves_source_and_poisons_heap() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        heap.gc_stress = false;
        let mut roots = VecRoots(Vec::new());

        // Root 0: plain object in nursery.
        let obj = heap.alloc_gc(object_size(0), &mut roots).unwrap();
        unsafe {
            let p = heap.ptr_to_raw(obj) as *mut ObjectCell;
            (*p).header = CellHeader::new(CellKind::Object, 0, 0, 1);
            (*p).overflow = HeapPtr32::NULL;
            (*p).proto = HeapPtr32::NULL;
        }
        roots.0.push(Value::from_object(obj));

        // Root 1: ArrayBuffer owning an external payload.
        let (ext_id, ext_h) = heap
            .alloc_external(vec![0xABu8; 32 * 1024].into_boxed_slice(), EPT_KIND_BUFFER)
            .unwrap();
        let ab = heap
            .alloc_gc(core::mem::size_of::<ArrayBufferCell>(), &mut roots)
            .unwrap();
        unsafe {
            let c = heap.ptr_to_raw(ab) as *mut ArrayBufferCell;
            (*c).header = CellHeader::new(CellKind::ArrayBuffer, FLAG_EXTERNAL, 0, 32 * 1024);
            (*c).ext_id = ext_id;
            (*c).proto = HeapPtr32::NULL;
            (*c).ept_handle = ext_h;
            (*c).ept_pad = 0;
            (*c).props = HeapPtr32::NULL;
            (*c).pad = 0;
        }
        roots.0.push(Value::from_object(ab));

        // Allow root 0 to evacuate, then fail root 1 during major GC evacuation.
        heap.evac_fault = Some(gc::EvacFault::StickyAfter(1));
        assert_eq!(heap.collect_major(&mut roots), Err(OutOfMemory));
        assert!(
            heap.is_poisoned(),
            "aborted major GC must terminally poison heap"
        );
        // Source state must NOT be discarded: external payload for unvisited root 1 stays live,
        // and nursery_ptr is clamped to nursery_end rather than reset to nursery_start.
        assert_eq!(
            heap.external_slice(ext_id).map(|s| s.len()),
            Some(32 * 1024),
            "externals must not be swept after partial evacuation OOM"
        );
        assert_eq!(heap.nursery_ptr, heap.nursery_end);

        // Every subsequent heap operation must fail closed with OutOfMemory / None.
        assert!(heap.try_alloc_nursery(16).is_none());
        assert_eq!(heap.alloc_gc(16, &mut roots), Err(OutOfMemory));
        assert_eq!(heap.alloc_template(16), Err(OutOfMemory));
        assert_eq!(heap.charge_aux(16), Err(OutOfMemory));
        assert_eq!(
            heap.alloc_external(vec![1u8; 64].into_boxed_slice(), EPT_KIND_BUFFER),
            Err(OutOfMemory)
        );
        assert_eq!(
            heap.alloc_external_gc(vec![1u8; 64].into_boxed_slice(), EPT_KIND_BUFFER, &mut roots),
            Err(OutOfMemory)
        );
        assert_eq!(heap.collect_minor(&mut roots), Err(OutOfMemory));
        assert_eq!(heap.collect_major(&mut roots), Err(OutOfMemory));
        assert_eq!(heap.end_host_arena(&mut roots), Err(OutOfMemory));
    }

    #[test]
    fn host_arena_large_string_promotion_oom_poisons_heap_without_sweeping_externals() {
        let mut heap = Heap::new(4 * 1024 * 1024).unwrap();
        heap.gc_stress = false;
        let mut roots = VecRoots(Vec::new());

        // Root 0: small object that evacuates first.
        let obj = heap.alloc_gc(object_size(0), &mut roots).unwrap();
        unsafe {
            let p = heap.ptr_to_raw(obj) as *mut ObjectCell;
            (*p).header = CellHeader::new(CellKind::Object, 0, 0, 5);
            (*p).overflow = HeapPtr32::NULL;
            (*p).proto = HeapPtr32::NULL;
        }
        roots.0.push(Value::from_object(obj));

        // Root 1: HostArena string >16 KiB whose promotion requires fresh external storage.
        let large_bytes = vec![b'a'; 1536 * 1024];
        let (arena_h, arena_len) = heap
            .host_arena_push_bytes(large_bytes.into_boxed_slice())
            .unwrap();
        let s = heap
            .alloc_gc(core::mem::size_of::<StringExternalCell>(), &mut roots)
            .unwrap();
        unsafe {
            let cell = heap.ptr_to_raw(s) as *mut StringExternalCell;
            (*cell).header = CellHeader::new(
                CellKind::StringExternal,
                FLAG_HOST_ARENA,
                0,
                arena_len as u32,
            );
            (*cell).hash = 0;
            (*cell).ext_id = 0;
            (*cell).ept_handle = arena_h;
            (*cell).ept_pad = 0;
            (*cell).byte_len = arena_len as u32;
            (*cell).pad = 0;
        }
        roots.0.push(Value::from_string(s));

        // Root 2: live external ArrayBuffer that pushes charged_bytes close to the 4 MiB cap
        // so promoting Root 1's 1.5 MiB HostArena string fails with OutOfMemory at gc.rs:930.
        let (ext_id, ext_h) = heap
            .alloc_external(vec![0x55u8; 2 * 1024 * 1024].into_boxed_slice(), EPT_KIND_BUFFER)
            .unwrap();
        let ab = heap
            .alloc_gc(core::mem::size_of::<ArrayBufferCell>(), &mut roots)
            .unwrap();
        unsafe {
            let c = heap.ptr_to_raw(ab) as *mut ArrayBufferCell;
            (*c).header = CellHeader::new(
                CellKind::ArrayBuffer,
                FLAG_EXTERNAL,
                0,
                (2 * 1024 * 1024) as u32,
            );
            (*c).ext_id = ext_id;
            (*c).proto = HeapPtr32::NULL;
            (*c).ept_handle = ext_h;
            (*c).ept_pad = 0;
            (*c).props = HeapPtr32::NULL;
            (*c).pad = 0;
        }
        roots.0.push(Value::from_object(ab));

        // Ending the host arena triggers minor GC -> OOM -> major GC -> OOM mid-evacuation!
        assert_eq!(heap.end_host_arena(&mut roots), Err(OutOfMemory));
        assert!(heap.is_poisoned());
        assert!(
            heap.external_slice(ext_id).is_some(),
            "live external payload of unvisited root must not be swept on failed evacuation"
        );
        assert_eq!(heap.alloc_gc(16, &mut roots), Err(OutOfMemory));
    }

    #[test]
    fn external_freelist_reuses_slots_and_string_slice_survives_gc() {
        let mut heap = Heap::new(16 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());

        // Exercise O(1) external freelist reuse & trailing-slot compaction across major GC.
        let (id0, _) = heap
            .alloc_external_gc(vec![1u8; 8].into_boxed_slice(), EPT_KIND_BUFFER, &mut roots)
            .unwrap();
        let (id1, _) = heap
            .alloc_external_gc(vec![2u8; 8].into_boxed_slice(), EPT_KIND_BUFFER, &mut roots)
            .unwrap();
        heap.release_external(id0);
        let (id_reused, _) = heap
            .alloc_external_gc(vec![3u8; 8].into_boxed_slice(), EPT_KIND_BUFFER, &mut roots)
            .unwrap();
        assert_eq!(id_reused, id0, "freelist must reuse released slot in O(1)");
        heap.release_external(id1);
        heap.collect_major(&mut roots).unwrap();
        assert!(
            heap.externals_ref().is_empty(),
            "dead externals must be trimmed on major GC"
        );

        // Exercise StringSliceCell pointing into a HostArena parent across arena promotion + major GC.
        let payload =
            b"0123456789abcdef_hello_zero_copy_string_slice_payload_0123456789abcdef_tail";
        let (p_h, p_len) = heap.host_arena_push_slice(payload).unwrap();
        let parent = heap
            .alloc_gc(core::mem::size_of::<StringExternalCell>(), &mut roots)
            .unwrap();
        unsafe {
            let cell = heap.ptr_to_raw(parent) as *mut StringExternalCell;
            (*cell).header =
                CellHeader::new(CellKind::StringExternal, FLAG_HOST_ARENA, 0, p_len as u32);
            (*cell).hash = 0;
            (*cell).ext_id = 0;
            (*cell).ept_handle = p_h;
            (*cell).ept_pad = 0;
            (*cell).byte_len = p_len as u32;
            (*cell).pad = 0;
        }
        roots.0.push(Value::from_string(parent));
        let slice = heap
            .alloc_gc(core::mem::size_of::<StringSliceCell>(), &mut roots)
            .unwrap();
        let parent_live = roots.0.pop().unwrap().as_ptr().unwrap();
        unsafe {
            let sc = heap.ptr_to_raw(slice) as *mut StringSliceCell;
            (*sc).header = CellHeader::new(CellKind::StringSlice, 0, 0, 64);
            (*sc).hash = 0;
            (*sc).byte_offset = 6;
            (*sc).byte_len = 64;
            (*sc).parent = parent_live;
        }
        heap.write_barrier_ptr(slice, parent_live);
        roots.0.push(Value::from_string(slice));

        heap.end_host_arena(&mut roots).unwrap();
        heap.collect_major(&mut roots).unwrap();
        let slice_live = roots.0[0].as_ptr().unwrap();
        unsafe {
            let sc = &*(heap.ptr_to_raw(slice_live) as *const StringSliceCell);
            assert_eq!(sc.header.kind(), Some(CellKind::StringSlice));
            let p_raw = heap.ptr_to_raw(sc.parent);
            let phdr = *(p_raw as *const CellHeader);
            assert_eq!(phdr.kind(), Some(CellKind::StringInline));
            let bytes = core::slice::from_raw_parts(
                p_raw.add(core::mem::size_of::<StringInlineCell>() + sc.byte_offset as usize),
                sc.byte_len as usize,
            );
            assert_eq!(bytes, &payload[6..70]);
        }
    }

    #[test]
    fn remember_container_budget_overflow_escalates_to_major_gc() {
        let cap = 4 * 1024 * 1024;
        let mut heap = Heap::new(cap).unwrap();
        heap.gc_stress = false;
        let mut roots = VecRoots(Vec::new());

        // 1. Live old-gen container.
        let live_old = heap.alloc_gc(object_size(2), &mut roots).unwrap();
        unsafe {
            let p = heap.ptr_to_raw(live_old) as *mut ObjectCell;
            (*p).header = CellHeader::new(CellKind::Object, 0, 2, 7);
            (*p).overflow = HeapPtr32::NULL;
            (*p).proto = HeapPtr32::NULL;
            let slots = (p as *mut u8).add(16) as *mut SmallValue;
            *slots.add(0) = SmallValue::UNDEFINED;
            *slots.add(1) = SmallValue::UNDEFINED;
        }
        roots.0.push(Value::from_object(live_old));

        // 2. Allocate large old-gen chunks directly (`> nursery_size / 4`) so they sit in old-gen
        //    unrooted (reclaimable garbage) until < 256 KiB remain under `max_heap_bytes`, then run
        //    a minor GC to promote `live_old` and empty `remembered` (cap 0, charged 0).
        let big_bytes = 256 * 1024;
        while cap.saturating_sub(heap.charged_bytes()) > big_bytes + 64 * 1024 {
            let chunk = heap.alloc_gc(string_inline_size(big_bytes), &mut roots).unwrap();
            assert!(!heap.is_nursery(chunk));
            unsafe {
                let s = heap.ptr_to_raw(chunk) as *mut StringInlineCell;
                (*s).header = CellHeader::new(CellKind::StringInline, 0, 0, big_bytes as u32);
                (*s).hash = 0;
                (*s).byte_len = big_bytes as u32;
            }
        }
        heap.collect_minor(&mut roots).unwrap();
        let live_old = roots.0[0].as_ptr().unwrap();
        assert!(!heap.is_nursery(live_old));

        // Top up nursery so remaining headroom is < 1024 bytes (cannot charge a 256-entry remembered vec).
        let n_live = heap.alloc_gc(16, &mut roots).unwrap();
        assert!(heap.is_nursery(n_live));
        unsafe {
            let b = heap.ptr_to_raw(n_live) as *mut BoxedDoubleCell;
            (*b).header = CellHeader::new(CellKind::BoxedDouble, 0, 0, 0);
            (*b).value = 42.25;
            let p = heap.ptr_to_raw(live_old) as *mut ObjectCell;
            let slots = (p as *mut u8).add(16) as *mut SmallValue;
            *slots.add(0) = SmallValue::from_boxed_double(n_live);
        }
        while cap.saturating_sub(heap.charged_bytes()) >= 512 {
            let pad_bytes = 240;
            let pad = heap.try_alloc_nursery(string_inline_size(pad_bytes)).unwrap();
            unsafe {
                let s = heap.ptr_to_raw(pad) as *mut StringInlineCell;
                (*s).header = CellHeader::new(CellKind::StringInline, 0, 0, pad_bytes as u32);
                (*s).hash = 0;
                (*s).byte_len = pad_bytes as u32;
            }
        }
        assert!(cap.saturating_sub(heap.charged_bytes()) < 1024);

        // 3. Write barrier cannot charge 1024 B for `remembered`: must flag overflow instead of OOM.
        heap.write_barrier_ptr(live_old, n_live);
        assert!(heap.remembered_overflow, "must flag remembered_overflow when aux charge fails");
        assert!(!heap.is_poisoned(), "remember_container must not poison heap before major GC");
        assert!(heap.try_alloc_nursery(16).is_none(), "nursery fast path must yield to GC on overflow");

        // 4. Next allocation triggers major GC, reclaims dead old-gen garbage, and preserves `n_live`!
        let major_before = heap.major_gcs;
        let fresh = heap.alloc_gc(16, &mut roots).unwrap();
        assert!(!fresh.is_null());
        assert_eq!(heap.major_gcs, major_before + 1);
        assert!(!heap.remembered_overflow);
        assert!(!heap.is_poisoned());
        let old_now = roots.0[0].as_ptr().unwrap();
        unsafe {
            let p = heap.ptr_to_raw(old_now) as *const ObjectCell;
            let slots = (p as *const u8).add(16) as *const SmallValue;
            let child = (*slots.add(0)).as_ptr().unwrap();
            let b = heap.ptr_to_raw(child) as *const BoxedDoubleCell;
            assert_eq!((*b).header.kind(), Some(CellKind::BoxedDouble));
            assert_eq!((*b).value, 42.25);
        }
    }

    #[test]
    fn llp0026_001_external_gc_floor_does_not_thrash_above_4mib_live() {
        let mut heap = Heap::new(32 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());
        assert_eq!(heap.external_gc_bytes(), crate::gc::MIN_EXTERNAL_GC_BYTES);

        // Pin 6 MiB of live external ArrayBuffers (> 4 MiB).
        for _ in 0..6 {
            let (ext_id, ept_handle) = heap
                .alloc_external_gc(
                    vec![0xABu8; 1024 * 1024].into_boxed_slice(),
                    EPT_KIND_BUFFER,
                    &mut roots,
                )
                .unwrap();
            let ab = heap
                .alloc_gc(core::mem::size_of::<ArrayBufferCell>(), &mut roots)
                .unwrap();
            unsafe {
                let p = heap.ptr_to_raw(ab) as *mut ArrayBufferCell;
                (*p).header =
                    CellHeader::new(CellKind::ArrayBuffer, FLAG_EXTERNAL, 0, 1024 * 1024);
                (*p).proto = HeapPtr32::NULL;
                (*p).ext_id = ext_id;
                (*p).ept_handle = ept_handle;
                (*p).ept_pad = 0;
                (*p).props = HeapPtr32::NULL;
                (*p).pad = 0;
            }
            roots.0.push(Value::from_object(ab));
        }

        // One major GC scales external_gc_bytes to ~12 MiB (2x live, NOT capped at 4 MiB!).
        heap.collect_major(&mut roots).unwrap();
        assert!(
            heap.external_gc_bytes() >= 10 * 1024 * 1024,
            "external_gc_bytes must scale with 2x live ({})",
            heap.external_gc_bytes()
        );
        let major_before = heap.major_gcs;

        // Allocate 100 transient 32 KiB external buffers (~3.2 MiB total); must NOT thrash!
        for _ in 0..100 {
            let _ = heap
                .alloc_external_gc(
                    vec![0x55u8; 32 * 1024].into_boxed_slice(),
                    EPT_KIND_BUFFER,
                    &mut roots,
                )
                .unwrap();
        }
        let major_delta = heap.major_gcs - major_before;
        assert!(
            major_delta <= 2,
            "O(N^2) thrashing detected: {major_delta} major GCs for 100 transient 32 KiB allocs"
        );
    }

    #[test]
    fn generational_young_external_sweeps_on_minor_gc_without_major_gc() {
        let mut heap = Heap::new(32 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());
        let major_before = heap.major_gcs;
        for _ in 0..48 {
            let ab = heap
                .alloc_gc(core::mem::size_of::<ArrayBufferCell>(), &mut roots)
                .unwrap();
            unsafe {
                let p = heap.ptr_to_raw(ab) as *mut ArrayBufferCell;
                (*p).header = CellHeader::new(CellKind::ArrayBuffer, 0, 0, 0);
                (*p).ext_id = 0;
                (*p).proto = HeapPtr32::NULL;
                (*p).ept_handle = 0;
                (*p).ept_pad = 0;
                (*p).props = HeapPtr32::NULL;
                (*p).pad = 0;
            }
            roots.0.push(Value::from_object(ab));
            let (ext_id, ept_handle) = heap
                .alloc_external_gc(
                    vec![0x5Au8; 64 * 1024].into_boxed_slice(),
                    EPT_KIND_BUFFER,
                    &mut roots,
                )
                .unwrap();
            let ab_live = roots.0.pop().unwrap().as_ptr().unwrap();
            unsafe {
                let p = heap.ptr_to_raw(ab_live) as *mut ArrayBufferCell;
                (*p).header = CellHeader::new(CellKind::ArrayBuffer, FLAG_EXTERNAL, 0, 64 * 1024);
                (*p).ext_id = ext_id;
                (*p).ept_handle = ept_handle;
            }
            if heap.is_nursery(ab_live) {
                heap.register_young_external(ext_id);
            }
        }
        assert_eq!(
            heap.major_gcs, major_before,
            "transient young externals must sweep on minor GC without triggering major GC"
        );
        assert!(heap.minor_gcs >= 1, "expected at least one minor GC sweep");
        assert!(
            heap.external_bytes() <= crate::gc::MIN_EXTERNAL_GC_BYTES,
            "external_bytes must stay bounded ({})",
            heap.external_bytes()
        );
    }

    #[test]
    fn llp0026_001_nursery_hwm_advise_preserves_live_old_a_tospace() {
        let mut heap = Heap::new(16 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());

        // Allocate a live object and promote it across two major GCs so to-space lands in old_a
        // (`old_in_b == false`, immediately adjacent to `nursery_end`).
        let live = heap.alloc_gc(16, &mut roots).unwrap();
        unsafe {
            let p = heap.ptr_to_raw(live) as *mut BoxedDoubleCell;
            (*p).header = CellHeader::new(CellKind::BoxedDouble, 0, 0, 0);
            (*p).value = 12345.625;
        }
        roots.0.push(Value::from_cell(live));

        // Dirty > 512 KiB of the nursery, collect minor (so nursery_ptr resets to 0 while
        // nursery_hwm still tracks the dirty pages!), then collect major twice so old_a is live.
        fn dirty_nursery(heap: &mut Heap) {
            // @ref LLP 0026.001#2.3 — fill one nursery before the explicit collection.
            let stress = heap.gc_stress;
            heap.gc_stress = false;
            for _ in 0..64 {
                let s = heap.try_alloc_nursery(12 * 1024).unwrap();
                unsafe {
                    let p = heap.ptr_to_raw(s) as *mut StringInlineCell;
                    (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, (12 * 1024 - 16) as u32);
                    (*p).hash = 0;
                    (*p).byte_len = (12 * 1024 - 16) as u32;
                }
            }
            heap.gc_stress = stress;
            assert!(heap.nursery_dirty_bytes() >= 512 * 1024);
        }
        dirty_nursery(&mut heap);
        heap.collect_minor(&mut roots).unwrap();
        assert!(
            heap.nursery_dirty_bytes() >= 512 * 1024,
            "minor GC must retain nursery_dirty_bytes until major GC advises pages"
        );
        heap.collect_major(&mut roots).unwrap();
        assert_eq!(heap.nursery_dirty_bytes(), 0);
        // Dirty again and major-GC back into old_a (`old_in_b == false`).
        dirty_nursery(&mut heap);
        heap.collect_major(&mut roots).unwrap();
        assert!(!heap.old_in_b, "expected to-space back in old_a");
        assert_eq!(heap.nursery_dirty_bytes(), 0);

        let moved = roots.0[0].as_ptr().unwrap();
        unsafe {
            let p = heap.ptr_to_raw(moved) as *const BoxedDoubleCell;
            assert_eq!((*p).header.kind(), Some(CellKind::BoxedDouble));
            assert_eq!((*p).value, 12345.625);
        }
    }

    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn growth_target_changes_only_allocation_collections_and_resets_after_restore() {
        const MIB: usize = 1 << 20;
        let mut small = Heap::new(64 * MIB).unwrap();
        small.enable_old_growth_gc();
        assert_eq!(small.old_gc_target, 0);
        small.gc_stress = false;
        small.try_alloc_old(16).unwrap();
        assert_eq!(small.old_reserved, 0);

        // The large heap reserves address space. Force the boundary down to
        // one small cell so the test touches only a nursery and its survivors.
        let mut heap = Heap::new(768 * MIB).unwrap();
        assert_eq!(heap.old_gc_target, 0);
        heap.enable_old_growth_gc();
        let floor = heap.old_gc_target;
        assert_eq!(floor, 640 * MIB as u32);
        heap.gc_stress = false;
        heap.old_gc_target = 16;
        let old = heap.try_alloc_old(16).unwrap();
        assert_eq!(heap.old_reserved, 16);
        // SAFETY: the aligned reservation is exactly a boxed double.
        unsafe {
            heap.ptr_to_raw(old).cast::<BoxedDoubleCell>().write(BoxedDoubleCell {
                header: CellHeader::new(CellKind::BoxedDouble, 0, 0, 0),
                value: 42.5,
            });
        }
        let mut roots = VecRoots(vec![Value::from_cell(old)]);
        heap.collect_minor(&mut roots).unwrap();
        assert_eq!(heap.major_gcs, 0);
        assert_eq!(roots.0[0].as_ptr(), Some(old));
        let capacity = (heap.nursery_end - heap.nursery_start) as usize;
        let dead = heap.try_alloc_nursery(capacity).unwrap();
        // SAFETY: reserve the whole nursery for one unreachable inline string.
        let len = (capacity - core::mem::size_of::<StringInlineCell>()) as u32;
        unsafe {
            heap.ptr_to_raw(dead).cast::<StringInlineCell>().write(StringInlineCell {
                header: CellHeader::new(CellKind::StringInline, 0, 0, len),
                hash: 0,
                byte_len: len,
            });
        }
        heap.alloc_gc(16, &mut roots).unwrap();
        assert_eq!(heap.major_gcs, 1);
        assert_eq!(heap.old_gc_target, floor);
        assert_eq!(heap.old_reserved, 0);
        let moved = roots.0[0].as_ptr().unwrap();
        assert_ne!(moved, old);
        // SAFETY: the collector updated the live root above.
        assert_eq!(unsafe { (*heap.ptr_to_raw(moved).cast::<BoxedDoubleCell>()).value }, 42.5);
        let tpl = heap.template_snapshot().to_vec();
        let (_, in_b, live) = heap.old_space_snapshot();
        let bytes = live.to_vec();
        // Model a large compacted image with a raw reservation. No tracer
        // reads the span before restore replaces it with the saved image.
        let large = 350 * MIB;
        heap.try_alloc_old(large - bytes.len()).unwrap();
        heap.enable_old_growth_gc();
        assert_eq!(heap.old_gc_target, 2 * large as u32);
        assert_eq!(heap.major_gcs, 1);
        heap.try_alloc_old(16).unwrap();
        assert_eq!(heap.old_reserved, 16);
        heap.restore_snapshot_regions(&tpl, in_b, &bytes, vec![]).unwrap();
        assert_eq!(heap.old_gc_target, floor);
        assert_eq!(heap.old_reserved, 0);
        assert_eq!(heap.max_heap_bytes, 768 * MIB);
        assert_eq!(heap.old_space_snapshot().2, bytes);
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn prefault_batches_preserve_old_space_across_promotions_and_flips() {
        let mut heap = Heap::new(64 * 1024 * 1024).unwrap();
        assert!(!heap.prefault_old.get());
        heap.prefer_huge_pages();
        assert!(heap.prefault_old.get());
        heap.gc_stress = false;
        let mut roots = VecRoots(Vec::new());
        const SIZE: usize = 12 * 1024;
        const LEN: u32 = (SIZE - 16) as u32;
        let initial = heap.charged_bytes();
        // Cross several large-page boundaries before each semispace flip.
        for n in 0..1792 {
            let ptr = heap.alloc_gc(SIZE, &mut roots).unwrap();
            // SAFETY: a fresh SIZE-byte allocation holds the header and LEN bytes.
            unsafe {
                let p = heap.ptr_to_raw(ptr);
                let cell = &mut *p.cast::<StringInlineCell>();
                cell.header = CellHeader::new(CellKind::StringInline, 0, 0, LEN);
                cell.hash = 0;
                cell.byte_len = LEN;
                p.add(16).write_bytes(n as u8, LEN as usize);
            }
            roots.0.push(Value::from_string(ptr));
        }
        heap.collect_minor(&mut roots).unwrap();
        for _ in 0..2 {
            heap.collect_major(&mut roots).unwrap();
            assert_eq!(heap.charged_bytes(), initial + roots.0.len() * SIZE);
            for (n, v) in roots.0.iter().enumerate() {
                let p = heap.ptr_to_raw(v.as_ptr().unwrap());
                // SAFETY: each promoted root still contains the original inline bytes.
                assert_eq!(unsafe { *p.add(SIZE - 1) }, n as u8);
            }
        }
    }

    #[test]
    fn llp0028_001_compute_layout_matches_heap_and_rejects_overflow() {
        for req in [1024usize, 4 * 1024 * 1024, 16 * 1024 * 1024, 64 * 1024 * 1024] {
            let layout = Heap::compute_layout(req).unwrap();
            let heap = Heap::new(req).unwrap();
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            {
                let charged = heap.charged_bytes();
                heap.prefer_huge_pages();
                assert_eq!(heap.prefault_old.get(), layout.nursery_end - layout.nursery_start == DEFAULT_NURSERY_BYTES);
                assert_eq!(heap.old_ptr, layout.old_start_for(false));
                assert_eq!(heap.charged_bytes(), charged);
                assert_eq!(heap.nursery_ptr, layout.nursery_start);
                assert_eq!(heap.nursery_dirty_bytes(), 0);
            }
            assert_eq!(heap.max_heap_bytes, layout.max_heap_bytes);
            assert_eq!(heap.nursery_start, layout.nursery_start);
            assert_eq!(heap.nursery_end, layout.nursery_end);
            assert_eq!(heap.old_start_for(false), layout.old_start_for(false));
            assert_eq!(heap.old_start_for(true), layout.old_start_for(true));
            heap.assert_structural_invariants();
        }
        assert!(Heap::compute_layout(usize::MAX).is_err());
    }

    #[test]
    fn llp0028_001_weakmap_ephemeron_chain_converges_minor_and_major() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());

        // Keep the entire chain young and its raw offsets stable until the test's minor GC.
        let stress = heap.gc_stress;
        heap.gc_stress = false;
        // Allocate a chain k0 -> k1 -> k2 -> k3 in reverse insertion order inside a WeakMap.
        let mut keys = Vec::new();
        for i in 0..4 {
            let k = heap.try_alloc_nursery(object_size(0)).unwrap();
            unsafe {
                let obj = heap.ptr_to_raw(k) as *mut ObjectCell;
                (*obj).header = CellHeader::new(CellKind::Object, 0, 0, i as u32 + 1);
                (*obj).overflow = HeapPtr32::NULL;
                (*obj).proto = HeapPtr32::NULL;
            }
            keys.push(k);
        }
        // Only k0 is strongly rooted; k1..k3 survive exclusively through ephemeron fixpoint!
        roots.0.push(Value::from_object(keys[0]));

        let entries = heap.try_alloc_nursery(sv_array_size(6)).unwrap();
        unsafe {
            let p = heap.ptr_to_raw(entries);
            let sva = p as *mut SmallValueArrayCell;
            (*sva).header = CellHeader::new(CellKind::SmallValueArray, FLAG_WEAK_ENTRIES, 0, 6);
            (*sva).len = 6;
            (*sva).pad = 0;
            let slots = p.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue;
            // Reverse order: (k2->k3), (k1->k2), (k0->k1) requires 3 ephemeron passes!
            *slots.add(0) = SmallValue::from_object(keys[2]);
            *slots.add(1) = SmallValue::from_object(keys[3]);
            *slots.add(2) = SmallValue::from_object(keys[1]);
            *slots.add(3) = SmallValue::from_object(keys[2]);
            *slots.add(4) = SmallValue::from_object(keys[0]);
            *slots.add(5) = SmallValue::from_object(keys[1]);
        }
        let wm = heap.try_alloc_nursery(core::mem::size_of::<CollectionCell>()).unwrap();
        unsafe {
            let c = heap.ptr_to_raw(wm) as *mut CollectionCell;
            (*c).header = CellHeader::new(CellKind::WeakMap, 0, 0, 3);
            (*c).proto = HeapPtr32::NULL;
            (*c).entries = entries;
            (*c).props = HeapPtr32::NULL;
            (*c).hash_table = HeapPtr32::NULL;
            (*c).pad = 0;
        }
        roots.0.push(Value::from_object(wm));

        heap.gc_stress = stress;
        heap.collect_minor(&mut roots).unwrap();
        heap.collect_major(&mut roots).unwrap();

        let wm_live = roots.0[1].as_ptr().unwrap();
        unsafe {
            let c = &*(heap.ptr_to_raw(wm_live) as *const CollectionCell);
            assert_eq!(c.header.extra, 3, "all 3 chained WeakMap entries must survive");
            let ep = heap.ptr_to_raw(c.entries);
            let sva = &*(ep as *const SmallValueArrayCell);
            assert_eq!(sva.len, 6);
            let slots = ep.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue;
            for idx in 0..6 {
                let p = (*slots.add(idx)).as_ptr().unwrap();
                assert!(!p.is_null() && !heap.is_nursery(p));
            }
        }
    }

    #[test]
    fn llp0028_001_post_major_verifier_handles_owned_ro_and_detached_buffers() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let mut roots = VecRoots(Vec::new());

        // Reused nursery storage may contain the collector's poison pattern.
        let mut add_buffer = |heap: &mut Heap, ext_id, ept_handle, len| {
            let ab = heap.alloc_gc(core::mem::size_of::<ArrayBufferCell>(), &mut roots).unwrap();
            unsafe {
                heap.ptr_to_raw(ab).cast::<ArrayBufferCell>().write(ArrayBufferCell {
                    header: CellHeader::new(CellKind::ArrayBuffer, FLAG_EXTERNAL, 0, len),
                    ext_id,
                    proto: HeapPtr32::NULL,
                    ept_handle,
                    ept_pad: 0,
                    props: HeapPtr32::NULL,
                    pad: 0,
                });
            }
            roots.0.push(Value::from_object(ab));
        };
        let (ext_rw, h_rw) = heap
            .alloc_external(vec![1u8; 32 * 1024].into_boxed_slice(), EPT_KIND_BUFFER)
            .unwrap();
        add_buffer(&mut heap, ext_rw, h_rw, 32 * 1024);
        let shared: std::sync::Arc<[u8]> = std::sync::Arc::from(vec![2u8; 4096]);
        let (ext_ro, h_ro) = heap.alloc_external_shared(shared).unwrap();
        add_buffer(&mut heap, ext_ro, h_ro, 4096);
        add_buffer(&mut heap, 0, 0, 0); // detached

        heap.collect_major(&mut roots).unwrap();
        assert_eq!(heap.external_bytes(), 32 * 1024);
    }

    #[test]
    fn llp0028_003_unaligned_snapshot_region_returns_err_instead_of_panicking() {
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        let tpl = [0u8; 13];
        let old = [0u8; 16];
        assert!(heap.restore_snapshot_regions(&tpl, false, &old, Vec::new()).is_err());
    }

}

#[cfg(test)]
mod live_cell_index_tests;
