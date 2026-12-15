use super::*;
use crate::tests::VecRoots;
use ibex_value::{HeapPtr32, Value};

#[test]
fn validate_live_cell_rejects_forged_interior_headers_and_stale_pointers() {
    let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
    let mut roots = VecRoots(Vec::new());

    // Allocate a live `StringInlineCell` with a 64-byte payload and plant a forged,
    // 8-byte-aligned `StringInlineCell` header inside its payload bytes.
    let outer_len = 64usize;
    let outer = heap.alloc_gc(string_inline_size(outer_len), &mut roots).unwrap();
    unsafe {
        let p = heap.ptr_to_raw(outer) as *mut StringInlineCell;
        (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, outer_len as u32);
        (*p).hash = 0;
        (*p).byte_len = outer_len as u32;
        let payload = (p as *mut u8).add(core::mem::size_of::<StringInlineCell>());
        core::ptr::write_bytes(payload, b'x', outer_len);
        // Plant a valid-looking StringInlineCell header at +16 (8-byte aligned interior offset).
        let forged = payload as *mut StringInlineCell;
        (*forged).header = CellHeader::new(CellKind::StringInline, 0, 0, 4);
        (*forged).hash = 0;
        (*forged).byte_len = 4;
        core::ptr::copy_nonoverlapping(b"fake".as_ptr(), payload.add(16), 4);
    }
    let interior = HeapPtr32::new(outer.raw() + 16);

    // Live boundary succeeds; forged interior header, unaligned, null, and OOB fail closed.
    let (raw, sz) = heap
        .validate_live_cell_with_nursery(outer, heap.nursery_ptr)
        .expect("outer live cell must validate");
    assert_eq!(raw, heap.ptr_to_raw(outer) as *const u8);
    assert_eq!(sz, string_inline_size(outer_len));
    assert!(heap.validate_live_cell_with_nursery(interior, heap.nursery_ptr).is_none());
    assert!(heap.validate_live_cell_with_nursery(HeapPtr32::NULL, heap.nursery_ptr).is_none());
    let unaligned_ptr: HeapPtr32 = unsafe { core::mem::transmute(outer.raw() + 4) };
    assert!(
        heap.validate_live_cell_with_nursery(unaligned_ptr, heap.nursery_ptr)
            .is_none()
    );
    assert!(
        heap.validate_live_cell_with_nursery(
            HeapPtr32::new(heap.nursery_ptr),
            heap.nursery_ptr,
        )
        .is_none()
    );

    // Simulate a live C-side bump-allocated cell above `heap.nursery_ptr`.
    let c_off = heap.nursery_ptr;
    let c_ptr = HeapPtr32::new(c_off);
    let c_sz = string_inline_size(3) as u32;
    unsafe {
        let p = heap.cage_base().add(c_off as usize) as *mut StringInlineCell;
        (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, 3);
        (*p).hash = 0;
        (*p).byte_len = 3;
        core::ptr::copy_nonoverlapping(b"abc".as_ptr(), (p as *mut u8).add(16), 3);
    }
    assert!(heap.validate_live_cell_with_nursery(c_ptr, c_off).is_none());
    assert!(heap.validate_live_cell_with_nursery(c_ptr, c_off + c_sz).is_some());

    // Promote `outer` to old space via minor GC, then flip semi-spaces via major GC.
    roots.0.push(Value::from_string(outer));
    heap.collect_minor(&mut roots).unwrap();
    let old1 = roots.0[0].as_ptr().unwrap();
    assert!(heap.validate_live_cell_with_nursery(outer, heap.nursery_ptr).is_none());
    assert!(heap.validate_live_cell_with_nursery(old1, heap.nursery_ptr).is_some());
    assert!(
        heap.validate_live_cell_with_nursery(
            HeapPtr32::new(old1.raw() + 16),
            heap.nursery_ptr,
        )
        .is_none()
    );

    heap.collect_major(&mut roots).unwrap();
    let old2 = roots.0[0].as_ptr().unwrap();
    assert!(heap.validate_live_cell_with_nursery(old1, heap.nursery_ptr).is_none());
    assert!(heap.validate_live_cell_with_nursery(old2, heap.nursery_ptr).is_some());

    // Poisoned heap rejects all cells.
    heap.poison();
    assert!(heap.validate_live_cell_with_nursery(old2, heap.nursery_ptr).is_none());

    // `checked_cell_byte_size` rejects truncated, forwarded, and poisoned/unknown headers.
    let trunc = [0u8; 4];
    assert!(unsafe { checked_cell_byte_size(trunc.as_ptr(), trunc.len()) }.is_none());
    let mut bad_hdr = CellHeader::new(CellKind::BoxedDouble, FLAG_FORWARDED, 0, 0);
    assert!(
        unsafe { checked_cell_byte_size(&bad_hdr as *const CellHeader as *const u8, 16) }
            .is_none()
    );
    bad_hdr = CellHeader { meta: 0xDE, extra: 0 };
    assert!(
        unsafe { checked_cell_byte_size(&bad_hdr as *const CellHeader as *const u8, 16) }
            .is_none()
    );
}

#[test]
fn live_cell_index_o1_on_50k_cells_and_sound_across_gc_rewind_corrupt_and_restore() {
    use crate::live_cell_index::ActiveRegion;
    use ibex_value::Value;

    fn init_inline_str(heap: &Heap, ptr: HeapPtr32, bytes: &[u8]) {
        unsafe {
            let p = heap.ptr_to_raw(ptr) as *mut StringInlineCell;
            (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, bytes.len() as u32);
            (*p).hash = 0;
            (*p).byte_len = bytes.len() as u32;
            let payload = (p as *mut u8).add(core::mem::size_of::<StringInlineCell>());
            core::ptr::copy_nonoverlapping(bytes.as_ptr(), payload, bytes.len());
        }
    }

    // 32 MiB cage holds 55k+ live cells comfortably across nursery & both old semi-spaces.
    let mut heap = Heap::new(32 * 1024 * 1024).unwrap();
    // This test collects explicitly. It needs a whole nursery wave before
    // promotion and stable unrooted offsets for the later rewind checks.
    heap.gc_stress = false;
    let mut roots = VecRoots(Vec::new());

    // 1. Allocate a template cell and validate it twice (2nd hit must do zero extra walks).
    let tmpl = heap.alloc_template(string_inline_size(4)).unwrap();
    init_inline_str(&heap, tmpl, b"tmpl");
    assert!(heap.validate_live_cell_with_nursery(tmpl, heap.nursery_ptr).is_some());
    let tmpl_steps = heap.live_cells.borrow().walk_steps(ActiveRegion::Template);
    assert_eq!(tmpl_steps, 1);
    assert!(heap.validate_live_cell_with_nursery(tmpl, heap.nursery_ptr).is_some());
    assert_eq!(heap.live_cells.borrow().walk_steps(ActiveRegion::Template), tmpl_steps);

    // 2. Allocate 50,000 live strings + 1 wide string with a forged interior header, then
    //    promote all 50,001 into old-gen via minor GC.
    const INITIAL_CELLS: usize = 50_000;
    roots.0.reserve(INITIAL_CELLS + 1_001);
    for _ in 0..INITIAL_CELLS {
        let p = heap.alloc_gc(string_inline_size(8), &mut roots).unwrap();
        init_inline_str(&heap, p, b"abcdefgh");
        roots.0.push(Value::from_string(p));
    }
    let forged_host_len = 48usize;
    let forged_host = heap.alloc_gc(string_inline_size(forged_host_len), &mut roots).unwrap();
    unsafe {
        let p = heap.ptr_to_raw(forged_host) as *mut StringInlineCell;
        (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, forged_host_len as u32);
        (*p).hash = 0;
        (*p).byte_len = forged_host_len as u32;
        let payload = (p as *mut u8).add(core::mem::size_of::<StringInlineCell>());
        core::ptr::write_bytes(payload, b'z', forged_host_len);
        let fake = payload as *mut StringInlineCell;
        (*fake).header = CellHeader::new(CellKind::StringInline, 0, 0, 4);
        (*fake).hash = 0;
        (*fake).byte_len = 4;
        core::ptr::copy_nonoverlapping(b"fake".as_ptr(), payload.add(16), 4);
    }
    roots.0.push(Value::from_string(forged_host));
    heap.collect_minor(&mut roots).unwrap();

    let first_old = roots.0[0].as_ptr().unwrap();
    let mid_old = roots.0[INITIAL_CELLS / 2].as_ptr().unwrap();
    let last_old = roots.0[INITIAL_CELLS].as_ptr().unwrap();
    let forged_interior = HeapPtr32::new(last_old.raw() + 16);

    // First lookup of the tail cell walks all 50,001 old-gen cells once.
    let (last_raw, last_sz) = heap
        .validate_live_cell_with_nursery(last_old, heap.nursery_ptr)
        .expect("tail old-gen cell must validate");
    assert_eq!(last_raw, heap.ptr_to_raw(last_old) as *const u8);
    assert_eq!(last_sz, string_inline_size(forged_host_len));
    let steps_after_prime = heap.live_cells.borrow().walk_steps(ActiveRegion::Old);
    assert_eq!(steps_after_prime, (INITIAL_CELLS + 1) as u64);

    // 50,001 more lookups (every live cell + repeated tail + forged interior) must do ZERO
    // additional frontier walks (exact O(1)).
    for v in &roots.0 {
        let p = v.as_ptr().unwrap();
        assert!(heap.validate_live_cell_with_nursery(p, heap.nursery_ptr).is_some());
    }
    for _ in 0..1_000 {
        assert!(heap.validate_live_cell_with_nursery(last_old, heap.nursery_ptr).is_some());
        assert!(heap.validate_live_cell_with_nursery(mid_old, heap.nursery_ptr).is_some());
        assert!(heap.validate_live_cell_with_nursery(first_old, heap.nursery_ptr).is_some());
        assert!(heap.validate_live_cell_with_nursery(forged_interior, heap.nursery_ptr).is_none());
    }
    assert_eq!(
        heap.live_cells.borrow().walk_steps(ActiveRegion::Old),
        steps_after_prime,
        "indexed lookups must perform zero extra cell walks"
    );

    // 3. Second minor GC promotes 1,000 more nursery cells into old-gen: old-gen bitmap stays
    //    warm so only the 1,000 newly promoted cells are walked!
    const WAVE2_CELLS: usize = 1_000;
    for _ in 0..WAVE2_CELLS {
        let p = heap.alloc_gc(string_inline_size(8), &mut roots).unwrap();
        init_inline_str(&heap, p, b"wave2str");
        roots.0.push(Value::from_string(p));
    }
    let wave2_nursery_stale = roots.0.last().unwrap().as_ptr().unwrap();
    assert!(heap.validate_live_cell_with_nursery(wave2_nursery_stale, heap.nursery_ptr).is_some());
    let nursery_steps = heap.live_cells.borrow().walk_steps(ActiveRegion::Nursery);
    assert_eq!(nursery_steps, WAVE2_CELLS as u64);
    assert!(heap.validate_live_cell_with_nursery(wave2_nursery_stale, heap.nursery_ptr).is_some());
    assert_eq!(heap.live_cells.borrow().walk_steps(ActiveRegion::Nursery), nursery_steps);
    heap.collect_minor(&mut roots).unwrap();
    // Old nursery pointer is invalid after minor GC.
    assert!(heap.validate_live_cell_with_nursery(wave2_nursery_stale, heap.nursery_ptr).is_none());
    let wave2_tail_old = roots.0.last().unwrap().as_ptr().unwrap();
    assert!(heap.validate_live_cell_with_nursery(wave2_tail_old, heap.nursery_ptr).is_some());
    assert_eq!(
        heap.live_cells.borrow().walk_steps(ActiveRegion::Old) - steps_after_prime,
        WAVE2_CELLS as u64,
        "minor GC should keep existing old-gen bitmap warm and walk only newly promoted cells"
    );

    // 4. Snapshot export/restore resets all region bitmaps cleanly.
    let tmpl_snap = heap.template_snapshot().to_vec();
    let (_old_start_snap, old_in_b_snap, old_snap_ref) = heap.old_space_snapshot();
    let old_snap = old_snap_ref.to_vec();

    // 5. In-place header corruption after indexing is caught in O(1) by header re-verification.
    let mid_raw = heap.ptr_to_raw(mid_old) as *mut CellHeader;
    let saved_hdr = unsafe { *mid_raw };
    unsafe {
        (*mid_raw).meta |= FLAG_FORWARDED;
    }
    assert!(heap.validate_live_cell_with_nursery(mid_old, heap.nursery_ptr).is_none());
    unsafe {
        *mid_raw = saved_hdr;
    }
    assert!(heap.validate_live_cell_with_nursery(mid_old, heap.nursery_ptr).is_some());

    // 6. Speculative nursery rewind + re-allocation at a shifted boundary resets stale bits.
    let n0 = heap.alloc_gc(string_inline_size(8), &mut roots).unwrap();
    init_inline_str(&heap, n0, b"first123");
    let n1 = heap.alloc_gc(string_inline_size(8), &mut roots).unwrap();
    init_inline_str(&heap, n1, b"second12");
    assert!(heap.validate_live_cell_with_nursery(n1, heap.nursery_ptr).is_some());
    // Simulate speculative rollback back to `n0`, then write one wide 48-byte cell spanning `n1`.
    heap.nursery_ptr = n0.raw();
    assert!(heap.validate_live_cell_with_nursery(n1, heap.nursery_ptr).is_none());
    let wide = heap.alloc_gc(string_inline_size(48), &mut roots).unwrap();
    assert_eq!(wide, n0);
    init_inline_str(&heap, wide, &[b'w'; 48]);
    // Plant a valid forged StringInlineCell right at the stale `n1` offset inside `wide`
    // so rejection proves the stale bitmap bit was genuinely cleared, not merely header failure.
    unsafe {
        let fake = heap.cage_base().add(n1.raw() as usize) as *mut StringInlineCell;
        (*fake).header = CellHeader::new(CellKind::StringInline, 0, 0, 4);
        (*fake).hash = 0;
        (*fake).byte_len = 4;
        core::ptr::copy_nonoverlapping(b"fake".as_ptr(), (fake as *mut u8).add(16), 4);
    }
    assert!(heap.validate_live_cell_with_nursery(wide, heap.nursery_ptr).is_some());
    assert!(
        heap.validate_live_cell_with_nursery(n1, heap.nursery_ptr).is_none(),
        "stale pre-rewind cell boundary now inside wide cell must be rejected"
    );

    // 7. Corrupt predecessor halts frontier advance without invalidating earlier cells.
    let bad_cell = heap.alloc_gc(string_inline_size(8), &mut roots).unwrap();
    let after_bad = heap.alloc_gc(string_inline_size(8), &mut roots).unwrap();
    init_inline_str(&heap, after_bad, b"afterbad");
    let bad_raw = unsafe { heap.cage_base().add(bad_cell.raw() as usize) };
    unsafe {
        *(bad_raw as *mut CellHeader) = CellHeader { meta: 0xDE, extra: 0 };
    }
    assert!(heap.validate_live_cell_with_nursery(wide, heap.nursery_ptr).is_some());
    assert!(heap.validate_live_cell_with_nursery(bad_cell, heap.nursery_ptr).is_none());
    assert!(heap.validate_live_cell_with_nursery(after_bad, heap.nursery_ptr).is_none());
    // Repair `bad_cell` before major GC.
    unsafe {
        let p = bad_raw as *mut StringInlineCell;
        (*p).header = CellHeader::new(CellKind::StringInline, 0, 0, 8);
        (*p).hash = 0;
        (*p).byte_len = 8;
        core::ptr::copy_nonoverlapping(
            b"repaired".as_ptr(),
            bad_raw.add(core::mem::size_of::<StringInlineCell>()),
            8,
        );
    }
    assert!(heap.validate_live_cell_with_nursery(after_bad, heap.nursery_ptr).is_some());

    // 8. Major GC flips semi-spaces and invalidates retired old-space pointers; a second
    //    major GC flips back and cleanly resets the reused semi-space bitmap.
    heap.collect_major(&mut roots).unwrap();
    assert!(heap.validate_live_cell_with_nursery(last_old, heap.nursery_ptr).is_none());
    let major1_last = roots.0[INITIAL_CELLS].as_ptr().unwrap();
    assert!(heap.validate_live_cell_with_nursery(major1_last, heap.nursery_ptr).is_some());
    assert!(
        heap.validate_live_cell_with_nursery(
            HeapPtr32::new(major1_last.raw() + 16),
            heap.nursery_ptr,
        )
        .is_none()
    );
    heap.collect_major(&mut roots).unwrap();
    let major2_last = roots.0[INITIAL_CELLS].as_ptr().unwrap();
    assert!(heap.validate_live_cell_with_nursery(major1_last, heap.nursery_ptr).is_none());
    assert!(heap.validate_live_cell_with_nursery(major2_last, heap.nursery_ptr).is_some());

    // 9. Restoring the snapshot resets all region bitmaps and restores exact old boundaries.
    heap.restore_snapshot_regions(&tmpl_snap, old_in_b_snap, &old_snap, Vec::new())
        .unwrap();
    assert!(heap.validate_live_cell_with_nursery(tmpl, heap.nursery_ptr).is_some());
    assert!(heap.validate_live_cell_with_nursery(last_old, heap.nursery_ptr).is_some());
    assert!(heap.validate_live_cell_with_nursery(forged_interior, heap.nursery_ptr).is_none());
    assert!(heap.validate_live_cell_with_nursery(wide, heap.nursery_ptr).is_none());
}
