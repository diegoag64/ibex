//! Regression tests for Cheney scanning and forwarding across collections.

use super::*;

// @ref LLP 0028.001#2.2 — a second root would normally separate the
// first record from its boxed field. All aliases must move exactly once.
#[test]
fn adjacent_number_preserves_aliases_and_partial_minor_recovery() {
    struct Roots(Vec<HeapPtr32>);
    impl RootVisitor for Roots {
        fn visit_native_cursors(&mut self, _f: &mut dyn FnMut(&mut HeapPtr32, &mut u32)) {}
        fn for_each_active_cursor_col(&self, _f: &mut dyn FnMut(HeapPtr32)) {}
        fn visit_roots(&mut self, v: &mut dyn SlotVisitor) {
            for ptr in &mut self.0 {
                v.visit_ptr(ptr);
            }
        }
    }

    for (box_first, major, fail) in [
        (false, false, false),
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let first = heap.try_alloc_nursery(object_size(4)).unwrap();
        let number = heap.try_alloc_nursery(size_of::<BoxedDoubleCell>()).unwrap();
        let other = heap.try_alloc_nursery(object_size(4)).unwrap();
        let value = SmallValue::from_boxed_double(number);
        // SAFETY: the three disjoint reservations match the layouts
        // written here. There is no intervening collection.
        unsafe {
            heap.ptr_to_raw(number).cast::<BoxedDoubleCell>().write(BoxedDoubleCell {
                header: CellHeader::new(CellKind::BoxedDouble, 0, 0, 0),
                value: -0.0,
            });
            for ptr in [first, other] {
                let p = heap.ptr_to_raw(ptr).cast::<ObjectCell>();
                p.write(ObjectCell {
                    header: CellHeader::new(CellKind::Object, 0, 4, 17),
                    overflow: HeapPtr32::NULL,
                    proto: HeapPtr32::NULL,
                });
                p.add(1).cast::<[SmallValue; 4]>().write([value; 4]);
            }
        }
        let mut roots = Roots(vec![first, other]);
        if box_first {
            roots.0.insert(0, number);
        }
        if fail {
            heap.evac_fault = Some(gc::EvacFault::OnceAfter(1));
        }
        heap.gc_stress = true;
        for use_major in [major, true] {
            if use_major {
                heap.collect_major(&mut roots).unwrap();
            } else {
                heap.collect_minor(&mut roots).unwrap();
                assert_eq!(heap.old_in_b, fail);
            }
            let i = usize::from(box_first);
            let fields = |ptr| {
                // SAFETY: the live record has four inline fields.
                let p = heap.ptr_to_raw(ptr).cast::<ObjectCell>();
                unsafe { *p.add(1).cast::<[SmallValue; 4]>() }
            };
            let slots = fields(roots.0[i]);
            let key = slots[0].as_ptr().unwrap();
            assert_eq!(slots, [SmallValue::from_boxed_double(key); 4]);
            assert_eq!(slots, fields(roots.0[i + 1]));
            if box_first {
                assert_eq!(key, roots.0[0]);
            } else if !use_major && !fail {
                let adjacent = key.raw() == roots.0[0].raw() + object_size(4) as u32;
                assert_eq!(adjacent, std::env::var_os("IBEX_GC_NO_ADJACENT_NUMBER").is_none());
            }
            // SAFETY: the live number occupies a complete boxed cell.
            let cell = unsafe { &*heap.ptr_to_raw(key).cast::<BoxedDoubleCell>() };
            assert_eq!(cell.header.kind(), Some(CellKind::BoxedDouble));
            assert_eq!(cell.value.to_bits(), (-0.0f64).to_bits());
        }
    }
}

#[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
#[test]
fn growth_reserve_keeps_old_geometry_and_hard_cap() {
    // @ref LLP 0029#3.5 — two moderately productive scans can expand the
    // allocation window, including past the first write-barrier boundary.
    const CAP: usize = 768 << 20;
    for cap in [DEFAULT_MAX_HEAP_BYTES, (256 << 20) - 1, 2040 << 20] {
        assert_eq!(Heap::growable_layout(cap), Heap::compute_layout(cap));
    }
    for cap in [256 << 20, 512 << 20, 640 << 20] {
        let mut heap = Heap::new_with_nursery_growth(cap).unwrap();
        heap.enable_old_growth_gc();
        assert_eq!(heap.old_gc_target, 0);
        assert_eq!(heap.old_start_for(false) - heap.nursery_start, 32 << 20);
        assert_eq!(heap.nursery_end - heap.nursery_start, DEFAULT_NURSERY_BYTES);
        assert_eq!(heap.max_heap_bytes, cap);
        assert_eq!(heap.old_start_for(true) - heap.old_start_for(false), cap as u32);
    }
    let mut heap = Heap::new_with_nursery_growth(CAP).unwrap();
    heap.gc_stress = false;
    let start = heap.nursery_start;
    let initial_end = heap.nursery_end;
    let old = heap.old_start_for(false);
    assert_eq!(old - start, 32 << 20);
    let mut roots = VecRoots(vec![]);

    fn array(heap: &mut Heap, bytes: usize) -> HeapPtr32 {
        let capacity = ((bytes - size_of::<DoubleArrayCell>()) / 8) as u32;
        assert_eq!(double_array_size(capacity), bytes);
        let ptr = heap.try_alloc_nursery(bytes).unwrap();
        // SAFETY: this new cell has room for the header and the full backing.
        unsafe {
            heap.ptr_to_raw(ptr).cast::<DoubleArrayCell>().write(DoubleArrayCell {
                header: CellHeader::new(CellKind::DoubleArray, 0, 0, capacity),
                len: 0,
                pad: 0,
            });
        }
        ptr
    }
    let sample = |heap: &mut Heap, live| {
        assert_eq!(heap.nursery_end, initial_end);
        let mut roots = VecRoots(vec![]);
        for i in 0..4 {
            let ptr = array(heap, 1 << 20);
            if i < live {
                roots.0.push(Value::from_cell(ptr));
            }
        }
        heap.collect_minor(&mut roots).unwrap();
    };

    let template = heap.template_snapshot().to_vec();
    let reset = |heap: &mut Heap| {
        heap.restore_snapshot_regions(&template, false, &[], vec![]).unwrap();
        assert_eq!(heap.nursery_end, initial_end);
        assert_eq!(heap.old_reserved, 0);
    };
    sample(&mut heap, 2);
    reset(&mut heap);
    sample(&mut heap, 2);
    assert_eq!(heap.nursery_end, initial_end);
    // A direct old reservation suppresses growth even without the
    // independent old-generation collection target.
    let ptr = heap.try_alloc_old(size_of::<BoxedDoubleCell>()).unwrap();
    // SAFETY: the aligned reservation holds exactly one boxed double.
    unsafe {
        heap.ptr_to_raw(ptr).cast::<BoxedDoubleCell>().write(BoxedDoubleCell {
            header: CellHeader::new(CellKind::BoxedDouble, 0, 0, 0),
            value: 1.0,
        });
    }
    sample(&mut heap, 2);
    assert_eq!(heap.nursery_end, initial_end);
    reset(&mut heap);
    sample(&mut heap, 2);
    sample(&mut heap, 2);
    assert_eq!(heap.nursery_end, old);
    reset(&mut heap);
    heap.enable_old_growth_gc();
    for live in [2, 0, 2, 4, 2, 2] {
        sample(&mut heap, live);
    }
    assert_eq!(heap.nursery_end, old);
    assert_eq!(heap.nursery_cell_limit(), 1 << 20);
    assert_eq!(heap.nursery_ptr, start);
    let charge = CAP - heap.charged_bytes() - 8;
    heap.charge_aux(charge).unwrap();
    assert!(heap.try_alloc_nursery(16).is_none());
    heap.release_aux(charge);

    array(&mut heap, DEFAULT_NURSERY_BYTES as usize);
    let child = array(&mut heap, 128);
    assert_eq!(child.raw(), initial_end);
    let parent = heap.try_alloc_old(object_size(1)).unwrap();
    let cell = heap.ptr_to_raw(parent).cast::<ObjectCell>();
    let value = SmallValue::from_cell(child);
    // SAFETY: a fresh one-slot record, rooted below before any collection.
    unsafe {
        cell.write(ObjectCell {
            header: CellHeader::new(CellKind::Object, 0, 1, 0),
            overflow: HeapPtr32::NULL,
            proto: HeapPtr32::NULL,
        });
        cell.add(1).cast::<SmallValue>().write(value);
    }
    roots.0 = vec![Value::from_object(parent)];
    heap.write_barrier_sv(parent, value);
    heap.collect_minor(&mut roots).unwrap();
    // SAFETY: the live old record did not move during the minor collection.
    let moved = unsafe { *cell.add(1).cast::<SmallValue>() }.as_ptr().unwrap();
    assert!(moved.raw() >= old);
    assert_eq!(heap.old_start_for(false), old);
    heap.old_gc_target = 16;
    array(&mut heap, (old - start) as usize);
    let fresh = heap.alloc_gc(size_of::<BoxedDoubleCell>(), &mut roots).unwrap();
    assert_eq!(fresh.raw(), start);
    assert_eq!(heap.major_gcs, 1);
    assert_eq!(heap.old_reserved, 0);
    assert_eq!(heap.nursery_end, initial_end);
    assert_eq!(heap.nursery_dirty_bytes(), size_of::<BoxedDoubleCell>());
    assert_eq!(heap.old_start_for(false), old);
}

#[test]
fn llp0028_001_cheney_scan_dedups_shapes_forwards_shared_cells_and_clears_remembered() {
    struct ShapeCounter {
        roots: Vec<Value>,
        seen: Vec<u32>,
    }
    impl RootVisitor for ShapeCounter {
        fn visit_native_cursors(&mut self, _f: &mut dyn FnMut(&mut HeapPtr32, &mut u32)) {}
        fn for_each_active_cursor_col(&self, _f: &mut dyn FnMut(HeapPtr32)) {}
        fn visit_roots(&mut self, v: &mut dyn SlotVisitor) {
            for r in &mut self.roots {
                v.visit_value(r);
            }
        }
        fn on_live_object_shape(&mut self, shape_id: u32) {
            self.seen.push(shape_id);
        }
    }

    let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
    heap.gc_stress = false;
    let mut roots = ShapeCounter {
        roots: Vec::new(),
        seen: Vec::new(),
    };

    // Shared inline string & leaf cells (DoubleArray, BoxedDouble) referenced by multiple objects
    // to exercise the inline already-forwarded fast path and pointer-free leaf skips.
    let s_ptr = heap.alloc_gc(string_inline_size(5), &mut roots).unwrap();
    unsafe {
        let s = heap.ptr_to_raw(s_ptr) as *mut StringInlineCell;
        (*s).header = CellHeader::new(CellKind::StringInline, 0, 0, 0);
        (*s).hash = 123;
        (*s).byte_len = 5;
        core::ptr::copy_nonoverlapping(
            b"hello".as_ptr(),
            (s as *mut u8).add(core::mem::size_of::<StringInlineCell>()),
            5,
        );
    }
    let da_ptr = heap.alloc_gc(double_array_size(4), &mut roots).unwrap();
    unsafe {
        let d = heap.ptr_to_raw(da_ptr) as *mut DoubleArrayCell;
        (*d).header = CellHeader::new(CellKind::DoubleArray, 0, 0, 4);
        (*d).len = 2;
    }
    let bd_ptr = heap
        .alloc_gc(core::mem::size_of::<BoxedDoubleCell>(), &mut roots)
        .unwrap();
    unsafe {
        let b = heap.ptr_to_raw(bd_ptr) as *mut BoxedDoubleCell;
        (*b).header = CellHeader::new(CellKind::BoxedDouble, 0, 0, 0);
        (*b).value = 3.25;
    }

    // Template object with shape 5 (tests dedup across template + old-gen).
    let tpl_obj = heap.alloc_template(object_size(1)).unwrap();
    unsafe {
        let o = heap.ptr_to_raw(tpl_obj) as *mut ObjectCell;
        (*o).header = CellHeader::new(CellKind::Object, 0, 1, 5);
    }

    // Nursery objects sharing shapes 5, 1023 (< 1024, deduped) and 1024, 1500 (>= 1024, reported)
    // plus shared pointers to `s_ptr`, `da_ptr`, `bd_ptr`.
    let shapes = [5u32, 5, 1023, 1023, 1024, 1500, 1500];
    let mut arr_elems = Vec::new();
    for &shape in &shapes {
        let obj = heap.alloc_gc(object_size(3), &mut roots).unwrap();
        unsafe {
            let raw = heap.ptr_to_raw(obj);
            let o = raw as *mut ObjectCell;
            (*o).header = CellHeader::new(CellKind::Object, 0, 3, shape);
            (*o).overflow = HeapPtr32::NULL;
            (*o).proto = HeapPtr32::NULL;
            let slots = core::slice::from_raw_parts_mut(
                raw.add(core::mem::size_of::<ObjectCell>()) as *mut SmallValue,
                3,
            );
            slots[0] = SmallValue::from_string(s_ptr);
            slots[1] = SmallValue::from_object(da_ptr);
            slots[2] = SmallValue::from_boxed_double(bd_ptr);
        }
        arr_elems.push(obj);
    }
    let sv_arr = heap.alloc_gc(sv_array_size(8), &mut roots).unwrap();
    unsafe {
        let raw = heap.ptr_to_raw(sv_arr);
        let a = raw as *mut SmallValueArrayCell;
        (*a).header = CellHeader::new(CellKind::SmallValueArray, 0, 0, 8);
        (*a).len = arr_elems.len() as u32;
        let elems = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
            arr_elems.len(),
        );
        for (slot, &p) in elems.iter_mut().zip(&arr_elems) {
            *slot = SmallValue::from_object(p);
        }
    }
    let arr = heap
        .alloc_gc(core::mem::size_of::<ArrayCell>(), &mut roots)
        .unwrap();
    unsafe {
        let a = heap.ptr_to_raw(arr) as *mut ArrayCell;
        (*a).header = CellHeader::new(CellKind::Array, 0, 0, 0);
        (*a).proto = HeapPtr32::NULL;
        (*a).storage = sv_arr;
        (*a).props = HeapPtr32::NULL;
    }
    roots.roots.push(Value::from_object(arr));

    // Promote via minor GC (exercises `scan_cheney::<false>`), mark an old object remembered,
    // then compact via major GC (exercises `scan_cheney::<true>` + `record_live_shape`).
    heap.collect_minor(&mut roots).unwrap();
    let arr_after_minor = roots.roots[0].as_ptr().unwrap();
    let sv_after_minor =
        unsafe { (*(heap.ptr_to_raw(arr_after_minor) as *const ArrayCell)).storage };
    let first_obj = unsafe {
        let elems = core::slice::from_raw_parts(
            heap.ptr_to_raw(sv_after_minor)
                .add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
            shapes.len(),
        );
        elems[0].as_ptr().unwrap()
    };
    heap.remember_container(first_obj);
    let remembered = |heap: &Heap, ptr| unsafe {
        (*(heap.ptr_to_raw(ptr) as *const CellHeader)).meta & FLAG_REMEMBERED != 0
    };
    assert!(remembered(&heap, first_obj));

    heap.collect_major(&mut roots).unwrap();
    assert_eq!(
        roots.seen.iter().filter(|&&id| id == 5).count(),
        1,
        "shape 5 (< 1024) must be deduplicated across template and old-gen"
    );
    assert_eq!(
        roots.seen.iter().filter(|&&id| id == 1023).count(),
        1,
        "shape 1023 (bitset upper boundary) must be deduplicated"
    );
    assert!(
        roots.seen.contains(&1024) && roots.seen.contains(&1500),
        "shapes >= 1024 must still be reported at least once"
    );

    // Verify shared references still point to the exact same compacted cells after major GC.
    let arr_after_major = roots.roots[0].as_ptr().unwrap();
    let sv_after_major =
        unsafe { (*(heap.ptr_to_raw(arr_after_major) as *const ArrayCell)).storage };
    unsafe {
        let elems = core::slice::from_raw_parts(
            heap.ptr_to_raw(sv_after_major)
                .add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
            shapes.len(),
        );
        assert!(!remembered(&heap, elems[0].as_ptr().unwrap()));
        let s0 = *(heap
            .ptr_to_raw(elems[0].as_ptr().unwrap())
            .add(core::mem::size_of::<ObjectCell>()) as *const SmallValue);
        let s1 = *(heap
            .ptr_to_raw(elems[1].as_ptr().unwrap())
            .add(core::mem::size_of::<ObjectCell>()) as *const SmallValue);
        assert_eq!(
            s0, s1,
            "shared StringInline must forward to identical compacted address"
        );
        let str_raw = heap.ptr_to_raw(s0.as_ptr().unwrap());
        let bytes =
            core::slice::from_raw_parts(str_raw.add(core::mem::size_of::<StringInlineCell>()), 5);
        assert_eq!(bytes, b"hello");
    }
}

fn run_corrupt_forwarding_case(corrupt_extra: impl FnOnce(&Heap, HeapPtr32) -> u32) {
    let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
    heap.gc_stress = false;
    let mut roots = VecRoots(Vec::new());
    let obj = heap.alloc_gc(object_size(0), &mut roots).unwrap();
    unsafe {
        let o = heap.ptr_to_raw(obj) as *mut ObjectCell;
        (*o).header = CellHeader::new(CellKind::Object, 0, 0, 1);
        (*o).overflow = HeapPtr32::NULL;
        (*o).proto = HeapPtr32::NULL;
    }
    roots.0.push(Value::from_object(obj));
    // Promote to old-space first so major GC's `Evac<true>` inspects the cell in from-space.
    heap.collect_minor(&mut roots).unwrap();
    let old_obj = roots.0[0].as_ptr().unwrap();
    let bad_extra = corrupt_extra(&heap, old_obj);
    unsafe {
        let hdr = heap.cage_base().add(old_obj.raw() as usize) as *mut CellHeader;
        (*hdr).meta |= FLAG_FORWARDED;
        (*hdr).extra = bad_extra;
    }
    let res = heap.collect_major(&mut roots);
    assert!(res.is_err(), "corrupt forwarding pointer must fail GC");
    assert!(
        heap.is_poisoned(),
        "corrupt forwarding pointer must terminally poison heap"
    );
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "corrupt/poisoned forwarding ptr")
)]
fn llp0028_001_corrupt_forwarding_null_poisons_heap() {
    run_corrupt_forwarding_case(|_, _| 0);
}

#[test]
#[cfg_attr(
    debug_assertions,
    should_panic(expected = "corrupt/poisoned forwarding ptr")
)]
fn llp0028_001_corrupt_forwarding_unaligned_to_space_poisons_heap() {
    run_corrupt_forwarding_case(|heap, _| heap.old_start_for(!heap.old_in_b) + 4);
}

#[test]
#[cfg_attr(debug_assertions, should_panic(expected = "self-forwarding cycle"))]
fn llp0028_001_corrupt_forwarding_self_cycle_poisons_heap() {
    run_corrupt_forwarding_case(|_, old_obj| old_obj.raw());
}

// @ref LLP 0004#adaptive-nursery — grow on low survival, shrink on high survival and after a major
#[test]
fn adaptive_nursery_follows_survival_within_its_reserve() {
    for cap in [8 << 20, 32 << 20, 2040 << 20] {
        assert_eq!(Heap::adaptive_layout(cap), Heap::compute_layout(cap));
    }
    let mut heap = Heap::new_with_adaptive_nursery(128 << 20).unwrap();
    heap.gc_stress = false;
    const MB: u32 = 1 << 20;
    let size = |heap: &Heap| heap.nursery_end - heap.nursery_start;
    let reserve = heap.old_start_for(false) - heap.nursery_start;
    assert_eq!((size(&heap), reserve), (4 * MB, 16 * MB));
    assert_eq!(heap.old_start_for(true) - heap.old_start_for(false), 128 * MB);

    // Allocate up to `count` arrays of 64 KiB, as many as fit, and keep the first `live` of them.
    fn cycle(heap: &mut Heap, count: u32, live: u32) {
        let capacity = ((64 << 10) - size_of::<DoubleArrayCell>() as u32) / 8;
        let bytes = double_array_size(capacity);
        let mut roots = VecRoots(vec![]);
        for _ in 0..count {
            let Some(ptr) = heap.try_alloc_nursery(bytes) else { break };
            // SAFETY: this new cell has room for the header and the full backing.
            unsafe {
                heap.ptr_to_raw(ptr).cast::<DoubleArrayCell>().write(DoubleArrayCell {
                    header: CellHeader::new(CellKind::DoubleArray, 0, 0, capacity),
                    len: 0,
                    pad: 0,
                });
            }
            if (roots.0.len() as u32) < live {
                roots.0.push(Value::from_cell(ptr));
            }
        }
        heap.collect_minor(&mut roots).unwrap();
    }

    for _ in 0..4 {
        cycle(&mut heap, u32::MAX, 0);
    }
    assert_eq!(size(&heap), 4 * MB, "minors that copy nothing need no larger nursery");
    for _ in 0..4 {
        cycle(&mut heap, 1, 1);
    }
    assert_eq!(size(&heap), 4 * MB, "minors of a nearly empty nursery say nothing");
    for expected in [4, 4, 8, 8, 8, 16, 16, 16, 16] {
        cycle(&mut heap, u32::MAX, 1);
        assert_eq!(size(&heap), expected * MB);
    }
    assert_eq!(heap.nursery_cell_limit(), MB as usize);
    cycle(&mut heap, u32::MAX, 64);
    assert_eq!(size(&heap), 16 * MB, "a quarter of the nursery survived");
    cycle(&mut heap, u32::MAX, 130);
    assert_eq!(size(&heap), 4 * MB);
    assert_eq!(heap.nursery_dirty_bytes(), 4 * MB as usize);

    for _ in 0..3 {
        cycle(&mut heap, u32::MAX, 1);
    }
    assert_eq!(size(&heap), 8 * MB);
    heap.collect_major(&mut VecRoots(vec![])).unwrap();
    assert_eq!((size(&heap), heap.nursery_dirty_bytes()), (4 * MB, 0));
}
