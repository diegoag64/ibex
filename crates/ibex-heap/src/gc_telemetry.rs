//! Always-on GC pause telemetry (`HeapStats`), cell pointer scanning, and deterministic
//! post-fixpoint `WeakRef` clearing helpers.
//!
//! @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — GC pause telemetry & WeakRef clearing

use crate::cell::{
    ArrayBufferCell, ArrayCell, CellHeader, CellKind, ClosureCell, CollectionCell, FLAG_ENTRIES_TOMBSTONE, FLAG_MARKED,
    FLAG_NF_BOUND_PTR, FLAG_WEAK_ENTRIES,
    NativeFnCell, ObjectCell, PromiseCell, ProxyCell, RegExpCell, SmallValueArrayCell,
    StringSliceCell, TOMBSTONE_KIND_CLEAR, TOMBSTONE_KIND_COMPACT, TOMBSTONE_KIND_GROW,
    TypedArrayCell, UpvalCell, WeakRefCell,
};
use crate::gc::TEMPLATE_END;
use ibex_value::{HeapPtr32, SmallValue, Value};

impl crate::gc::Heap {
    /// Bytes of nursery VA touched since the last major-GC page release (`LLP 0026.001` §2.3).
    pub fn nursery_dirty_bytes(&self) -> usize {
        let hwm = self.nursery_hwm.max(self.nursery_ptr).min(self.nursery_end);
        hwm.saturating_sub(self.nursery_start) as usize
    }

    /// Current live owned external buffer bytes (`LLP 0026.001` §2.3).
    pub fn external_bytes(&self) -> usize {
        self.external_bytes
    }

    /// Monotonic cumulative owned external payload bytes allocated (`LLP 0026.001` §2.3).
    pub fn cumulative_external_alloc_bytes(&self) -> u64 {
        self.cumulative_external_alloc_bytes
    }

    /// Current adaptive external-allocation major-GC trigger threshold in bytes.
    pub fn external_gc_bytes(&self) -> usize {
        self.external_gc_bytes
    }
}

pub trait SlotVisitor {
    fn visit_ptr(&mut self, slot: &mut HeapPtr32);
    fn visit_ptr_slice(&mut self, slots: &mut [HeapPtr32]) {
        for slot in slots {
            self.visit_ptr(slot);
        }
    }
    fn visit_value(&mut self, slot: &mut Value) {
        if let Some(mut p) = slot.as_ptr()
            && !p.is_null()
        {
            let tag = slot.raw() & ibex_value::PTAG_MASK;
            self.visit_ptr(&mut p);
            *slot = Value(tag | (p.raw() as u64));
        }
    }
    #[inline(always)]
    fn visit_small_value(&mut self, slot: &mut SmallValue) {
        if let Some(mut p) = slot.as_ptr()
            && !p.is_null()
        {
            let before = p;
            self.visit_ptr(&mut p);
            if p != before {
                *slot = SmallValue(p.raw() | slot.tag());
            }
        }
    }
}

pub trait RootVisitor {
    fn visit_roots(&mut self, visitor: &mut dyn SlotVisitor);
    /// Only callbacks whose owners are known to be young can be reclaimed
    /// during promotion. Return true to have the heap patch this function's
    /// capture index after successful evacuation. Escalation starts a major
    /// collection with the original indices.
    fn begin_minor_gc(&mut self) {}
    fn on_promoted_native_fn(
        &mut self, _builtin_id: u32, _bound_cap: u32, _visitor: &mut dyn SlotVisitor,
    ) -> bool {
        false
    }
    fn finish_minor_gc(&mut self) -> (usize, Vec<u32>) {
        (0, Vec::new())
    }
    fn begin_major_gc(&mut self) {}
    /// Hand `f` the `(entries, entry index)` of every active native collection cursor (`forEach`,
    /// ES2025 `Set` methods). Major GC re-points each past retired entries before evacuation.
    ///
    /// @ref LLP 0036#22-native-cursors — pre-evacuation cursor collapse
    fn visit_native_cursors(&mut self, _f: &mut dyn FnMut(&mut HeapPtr32, &mut u32)) {}
    /// Invoke `f` with the post-evacuation `HeapPtr32` of every collection currently referenced by
    /// an active native cursor (`forEach` / ES2025 `Set` op) so major GC never clears its
    /// `FLAG_COLL_HAS_ITER` bit.
    fn for_each_active_cursor_col(&self, _f: &mut dyn FnMut(HeapPtr32)) {}
    fn on_live_native_fn(
        &mut self,
        _builtin_id: u32,
        _bound_cap: &mut u32,
        _visitor: &mut dyn SlotVisitor,
    ) {
    }
    fn on_live_host_cap(&mut self, _builtin_id: u32, _slot: u32, _aux: u16) {}
    /// Called at least once per live `CellKind::Object` shape during major GC; must be idempotent.
    fn on_live_object_shape(&mut self, _shape_id: u32) {}
    fn finish_major_gc(&mut self, _commit: bool) {}
}

/// @ref LLP 0005.001#tier-2--heap-reclaimable-native-callback-captures —
/// defer all index changes until promotion, including the ephemeron pass,
/// succeeds. On exhaustion a major collection can still see unpromoted
/// functions using the same old indices as the already promoted ones.
pub(super) struct PromotedCallbacks<'a> {
    pub roots: &'a mut dyn RootVisitor,
    pub owners: Vec<u32>,
}

impl PromotedCallbacks<'_> {
    pub fn finish(self, base: *mut u8) {
        let (start, remap) = self.roots.finish_minor_gc();
        for off in self.owners {
            // Only freshly copied NativeFn cells were recorded, once each.
            // The old generation has not moved since the scan.
            let nf = unsafe { &mut *base.add(off as usize).cast::<NativeFnCell>() };
            nf.bound_cap = remap[nf.bound_cap as usize - start];
        }
    }
}

/// Follow a chain of `FLAG_ENTRIES_TOMBSTONE` `SmallValueArray` cells starting at `(entries, idx)`
/// (following GC forwarding pointers if any hop was already evacuated during major GC) and return
/// the collapsed `(final_entries, remapped_idx)` in entry-index space.
///
/// The walk has no hop bound. A retired cell only ever forwards to the cell that replaced it, so
/// a chain is acyclic (snapshot restore rejects a cyclic one), and a dormant iterator over a
/// small churning collection can sit thousands of hops behind before a major GC collapses it.
///
/// # Safety
/// `cage_base` must point to a valid live cage where `entries` and any chained cells reside.
///
/// @ref LLP 0036#21-zero-bloat-slot-forwarded-tombstones--pre-evacuation-major-gc-chain-collapse — SMI occupancy bitmap cursor forwarding
pub unsafe fn resolve_tombstone_chain(
    cage_base: *const u8,
    mut entries: HeapPtr32,
    mut idx: u32,
) -> (HeapPtr32, u32) {
    while !entries.is_null() {
        let mut p = unsafe { cage_base.add(entries.offset() as usize) };
        let mut hdr = unsafe { *(p as *const CellHeader) };
        while hdr.is_forwarded() {
            let Some(fwd) = HeapPtr32::try_new(hdr.extra) else {
                return (entries, idx);
            };
            entries = fwd;
            p = unsafe { cage_base.add(entries.offset() as usize) };
            hdr = unsafe { *(p as *const CellHeader) };
        }
        if hdr.kind() != Some(CellKind::SmallValueArray)
            || (hdr.flags() & FLAG_ENTRIES_TOMBSTONE) == 0
        {
            break;
        }
        let arr = unsafe { &*(p as *const SmallValueArrayCell) };
        let len = (arr.len as usize).min(hdr.extra as usize);
        if len < 1 {
            break;
        }
        let slots = unsafe {
            core::slice::from_raw_parts(
                p.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
                len,
            )
        };
        let next_sv = slots[0];
        let Some(next_ptr) = next_sv.as_ptr() else {
            break;
        };
        match arr.pad {
            TOMBSTONE_KIND_COMPACT => {
                // Count set bits in `0..idx` across 28-bit SMI bitmap words in `slots[1..len]`.
                let mut rem = idx;
                let mut kept = 0u32;
                for &word_sv in &slots[1..len] {
                    if rem == 0 {
                        break;
                    }
                    let bits = word_sv.as_smi().unwrap_or(0) as u32 & 0x0FFF_FFFF;
                    if rem >= 28 {
                        kept += bits.count_ones();
                        rem -= 28;
                    } else {
                        let mask = (1u32 << rem) - 1;
                        kept += (bits & mask).count_ones();
                        rem = 0;
                    }
                }
                idx = kept;
            }
            TOMBSTONE_KIND_GROW => {
                // 1:1 identity grow: entry index unchanged.
            }
            TOMBSTONE_KIND_CLEAR => {
                idx = 0;
            }
            _ => break,
        }
        entries = next_ptr;
    }
    (entries, idx)
}

/// Pre-evacuation collapse for a built-in Map/Set iterator: if `slots[3]` points to a
/// `FLAG_ENTRIES_TOMBSTONE` array (or chain), advance `(slots[3], slots[1])` to the final live
/// `entries` array before `slots[3]` is evacuated, so no retired entries cell is copied.
///
/// Returns whether `slots[3]` holds a cell pointer. Every iterator that holds an entries cell
/// does (LLP 0036 §2.1), so the collector finds iterators by layout and needs no shape table.
/// A plain object with an accessor pair there also matches. Only a retired entries array is
/// ever rewritten, and only an iterator can point at one, so such an object is never written.
///
/// # Safety
/// `obj_ptr` must be a valid cell in `cage_base`.
pub(crate) unsafe fn collapse_iter_obj_before_scan(cage_base: *mut u8, obj_ptr: HeapPtr32) -> bool {
    let p = unsafe { cage_base.add(obj_ptr.offset() as usize) };
    let hdr = unsafe { *(p as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) || hdr.aux() < 4 {
        return false;
    }
    let slots = unsafe {
        core::slice::from_raw_parts_mut(
            p.add(core::mem::size_of::<ObjectCell>()) as *mut SmallValue,
            4,
        )
    };
    let s3 = slots[3];
    if s3.tag() != ibex_value::STAG_CELL {
        return false;
    }
    let Some(ent_ptr) = s3.as_ptr().filter(|p| !p.is_null()) else {
        return false;
    };
    let ent_hdr = unsafe { *(cage_base.add(ent_ptr.offset() as usize) as *const CellHeader) };
    if ent_hdr.is_forwarded()
        || ent_hdr.kind() != Some(CellKind::SmallValueArray)
        || (ent_hdr.flags() & FLAG_ENTRIES_TOMBSTONE) == 0
    {
        // Live entries, or another object's cell: the scan forwards it like any other slot.
        return true;
    }
    let idx = slots[1].as_smi().unwrap_or(0).max(0) as u32;
    let (final_ent, new_idx) = unsafe { resolve_tombstone_chain(cage_base, ent_ptr, idx) };
    slots[3] = SmallValue::from_cell(final_ent);
    if let Some(smi) = SmallValue::from_smi(new_idx as i32) {
        slots[1] = smi;
    }
    true
}

/// Number of fixed log2 microsecond histogram buckets for GC pause telemetry.
/// - Bucket `0`: `< 1 µs` (`0..1_000 ns`)
/// - Bucket `k` (`1..=22`): `[2^(k-1), 2^k) µs`
/// - Bucket `23`: `>= 2^22 µs` (`>= 4.194 s`)
pub const GC_HIST_BUCKETS: usize = 24;

/// Map a pause duration in whole microseconds to its fixed log2 histogram bucket (`0..24`).
#[inline]
pub const fn pause_bucket_index(us: u64) -> usize {
    if us == 0 {
        0
    } else {
        let idx = (64 - us.leading_zeros()) as usize;
        if idx >= GC_HIST_BUCKETS {
            GC_HIST_BUCKETS - 1
        } else {
            idx
        }
    }
}

/// Compact per-generation always-on GC pause accumulator (zero heap allocations).
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct PauseTelemetry {
    pub count: u64,
    pub total_ns: u64,
    pub max_us: u64,
    pub buckets: [u64; GC_HIST_BUCKETS],
}

impl PauseTelemetry {
    #[inline]
    pub fn record(&mut self, elapsed_ns: u64) {
        let us = elapsed_ns / 1_000;
        self.count = self.count.saturating_add(1);
        self.total_ns = self.total_ns.saturating_add(elapsed_ns);
        if us > self.max_us {
            self.max_us = us;
        }
        self.buckets[pause_bucket_index(us)] += 1;
    }

    #[inline]
    pub fn total_us(&self) -> u64 {
        self.total_ns / 1_000
    }
}

/// Always-on separate minor and major GC pause counters and log2 microsecond histograms
/// reported via `Heap::stats()`, `Vm::heap_stats()`, and `ibex3 --stats`.
#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct HeapStats {
    pub minor_gc_count: u64,
    pub minor_gc_total_ns: u64,
    pub minor_gc_total_us: u64,
    pub minor_gc_max_us: u64,
    pub minor_gc_buckets: [u64; GC_HIST_BUCKETS],
    pub major_gc_count: u64,
    pub major_gc_total_ns: u64,
    pub major_gc_total_us: u64,
    pub major_gc_max_us: u64,
    pub major_gc_buckets: [u64; GC_HIST_BUCKETS],
}

/// Trace all in-cage pointer fields of a single cell.
///
/// Note: `CellKind::WeakRef` traces `target` **strongly** here so allocation-triggered minor/major
/// GCs never clear `WeakRef` targets non-deterministically. Weak clearing runs ONLY in
/// `Heap::collect_major_clearing_weak_refs`.
///
/// # Safety
/// `cell` must point to a valid live cell inside `cage_base`.
pub unsafe fn scan_cell_pointers(cage_base: *mut u8, cell: HeapPtr32, v: &mut dyn SlotVisitor) {
    struct DynRef<'a>(&'a mut dyn SlotVisitor);
    impl SlotVisitor for DynRef<'_> {
        #[inline(always)]
        fn visit_ptr(&mut self, slot: &mut HeapPtr32) {
            self.0.visit_ptr(slot);
        }
        #[inline(always)]
        fn visit_value(&mut self, slot: &mut Value) {
            self.0.visit_value(slot);
        }
        #[inline(always)]
        fn visit_small_value(&mut self, slot: &mut SmallValue) {
            self.0.visit_small_value(slot);
        }
    }
    let mut wrap = DynRef(v);
    let _ = unsafe { scan_cell_slots::<false, false, _>(cage_base, cell, &mut wrap) };
}

/// Monomorphized zero-vtable cell pointer scanner used by `collect_minor` and `collect_major_inner`
/// so LLVM always devirtualizes `MinorEvac` / `MajorEvac` regardless of inline-cost heuristics.
///
/// # Safety
/// `cell` must point to a valid live cell inside `cage_base`.
#[inline(always)]
pub(crate) unsafe fn scan_cell_pointers_with<V: SlotVisitor>(
    cage_base: *mut u8,
    cell: HeapPtr32,
    v: &mut V,
) -> usize {
    // @ref LLP 0028.001#2.2 — advancing the Cheney cursor needs the
    // reserved size, including unused backing capacity. Other visitors
    // ignore this result, so the inlined size calculation drops out.
    unsafe { scan_cell_slots::<true, false, _>(cage_base, cell, v) }.unwrap_or_else(|| unsafe {
        crate::cell::cell_byte_size(cage_base.add(cell.offset() as usize))
    })
}

/// @ref LLP 0028.001#2.2 — all object scans must preserve promotion order.
///
/// # Safety
/// `p` must point to a live, writable object with `cap` inline slots.
#[inline(always)]
pub(crate) unsafe fn scan_object_slots(p: *mut u8, cap: u16, v: &mut impl SlotVisitor) {
    let obj = p.cast::<ObjectCell>();
    unsafe {
        v.visit_ptr(&mut (*obj).overflow);
        v.visit_ptr(&mut (*obj).proto);
        let slots = core::slice::from_raw_parts_mut(obj.add(1).cast::<SmallValue>(), cap as usize);
        for slot in slots {
            v.visit_small_value(slot);
        }
    }
}

/// Evacuation may skip integer groups. Only snapshot relocation includes surviving
/// weak entries, which ordinary collection defers to the ephemeron pass.
///
/// # Safety
/// `cell` must point to a valid live cell inside `cage_base`.
#[inline(always)]
pub(crate) unsafe fn scan_cell_slots<const EVAC: bool, const INCLUDE_WEAK_ENTRIES: bool, V: SlotVisitor>(
    cage_base: *mut u8,
    cell: HeapPtr32,
    v: &mut V,
) -> Option<usize> {
    let p = unsafe { cage_base.add(cell.offset() as usize) };
    let hdr = unsafe { *(p as *const CellHeader) };
    let _ = FLAG_MARKED;
    match hdr.kind().expect("valid cell kind") {
        CellKind::Object => {
            unsafe { scan_object_slots(p, hdr.aux(), v) };
            return Some(crate::cell::object_size(hdr.aux()));
        }
        CellKind::SmallValueArray | CellKind::DictStorage => {
            let size = crate::cell::sv_array_size(hdr.extra);
            if !INCLUDE_WEAK_ENTRIES && (hdr.flags() & FLAG_WEAK_ENTRIES) != 0 {
                return Some(size);
            }
            let arr = unsafe { &*(p as *const SmallValueArrayCell) };
            let len = arr.len as usize;
            let elems = unsafe {
                core::slice::from_raw_parts_mut(
                    p.add(core::mem::size_of::<SmallValueArrayCell>()) as *mut SmallValue,
                    len,
                )
            };
            // A custom visitor can observe integers as well as references.
            if !EVAC {
                for value in elems {
                    v.visit_small_value(value);
                }
                return Some(size);
            }
            // @ref LLP 0028.001#2.2 — no references in an all-integer group.
            let (groups, tail) = elems.as_chunks_mut::<8>();
            for group in groups {
                let mut tags = 0;
                for value in group.iter() {
                    tags |= value.0 ^ ibex_value::STAG_SMI;
                }
                if tags & ibex_value::STAG_MASK != 0 {
                    for value in group {
                        v.visit_small_value(value);
                    }
                }
            }
            for value in tail {
                v.visit_small_value(value);
            }
            return Some(size);
        }
        CellKind::Array => {
            let arr = unsafe { &mut *(p as *mut ArrayCell) };
            v.visit_ptr(&mut arr.proto);
            v.visit_ptr(&mut arr.storage);
            v.visit_ptr(&mut arr.props);
            return Some(core::mem::size_of::<ArrayCell>());
        }
        CellKind::BoxedDouble
        | CellKind::StringInline
        | CellKind::StringExternal
        | CellKind::DoubleArray => {}
        _ => unsafe { scan_other(p, hdr, v) },
    }
    None
}

// Keep the remaining layouts out of the three container scan loops.
#[inline(never)]
unsafe fn scan_other<V: SlotVisitor>(p: *mut u8, hdr: CellHeader, v: &mut V) {
    match hdr.kind().expect("valid cell kind") {
        CellKind::Object | CellKind::Array | CellKind::SmallValueArray | CellKind::DictStorage => {
            unreachable!("container handled by scan_slots")
        }
        CellKind::BoxedDouble | CellKind::StringInline | CellKind::StringExternal | CellKind::DoubleArray => {
            unreachable!("pointer-free layout handled by scan_slots")
        }
        CellKind::StringSlice => {
            let s = unsafe { &mut *(p as *mut StringSliceCell) };
            v.visit_ptr(&mut s.parent);
        }
        CellKind::Closure => {
            let cl = unsafe { &mut *(p as *mut ClosureCell) };
            v.visit_ptr(&mut cl.proto);
            v.visit_ptr(&mut cl.props);
            let n = hdr.aux() as usize;
            let upvals = unsafe {
                core::slice::from_raw_parts_mut(
                    p.add(core::mem::size_of::<ClosureCell>()) as *mut SmallValue,
                    n,
                )
            };
            for u in upvals {
                v.visit_small_value(u);
            }
        }
        CellKind::UpvalCell => {
            let uv = unsafe { &mut *(p as *mut UpvalCell) };
            v.visit_small_value(&mut uv.value);
        }
        CellKind::NativeFn => {
            let nf = unsafe { &mut *(p as *mut NativeFnCell) };
            v.visit_ptr(&mut nf.proto);
            if (hdr.flags() & FLAG_NF_BOUND_PTR) != 0 {
                let mut bp = HeapPtr32::new(nf.bound_cap);
                v.visit_ptr(&mut bp);
                nf.bound_cap = bp.raw();
            }
            v.visit_ptr(&mut nf.props);
            v.visit_ptr(&mut nf.name_str);
        }
        CellKind::ArrayBuffer => {
            let ab = unsafe { &mut *(p as *mut ArrayBufferCell) };
            v.visit_ptr(&mut ab.proto);
            v.visit_ptr(&mut ab.props);
        }
        CellKind::TypedArray => {
            let ta = unsafe { &mut *(p as *mut TypedArrayCell) };
            v.visit_ptr(&mut ta.buffer);
            v.visit_ptr(&mut ta.proto);
            v.visit_ptr(&mut ta.props);
        }
        CellKind::BigInt => {}
        CellKind::Promise => {
            let pr = unsafe { &mut *(p as *mut PromiseCell) };
            v.visit_ptr(&mut pr.proto);
            v.visit_small_value(&mut pr.result);
            v.visit_ptr(&mut pr.reactions);
            v.visit_ptr(&mut pr.props);
        }
        CellKind::Map | CellKind::Set => {
            let col = unsafe { &mut *(p as *mut CollectionCell) };
            v.visit_ptr(&mut col.proto);
            v.visit_ptr(&mut col.entries);
            v.visit_ptr(&mut col.props);
            v.visit_ptr(&mut col.hash_table);
        }
        CellKind::WeakMap | CellKind::WeakSet => {
            let col = unsafe { &mut *(p as *mut CollectionCell) };
            v.visit_ptr(&mut col.proto);
            v.visit_ptr(&mut col.props);
            v.visit_ptr(&mut col.hash_table);
            // Note: entries keys are weak and traced exclusively by the ephemeron pass!
            v.visit_ptr(&mut col.entries);
        }
        CellKind::RegExp => {
            let re = unsafe { &mut *(p as *mut RegExpCell) };
            v.visit_ptr(&mut re.proto);
            v.visit_ptr(&mut re.source);
            v.visit_small_value(&mut re.last_index);
            v.visit_ptr(&mut re.props);
        }
        CellKind::Proxy => {
            let px = unsafe { &mut *(p as *mut ProxyCell) };
            v.visit_ptr(&mut px.target);
            v.visit_ptr(&mut px.handler);
        }
        CellKind::WeakRef => {
            let wr = unsafe { &mut *(p as *mut WeakRefCell) };
            v.visit_ptr(&mut wr.proto);
            v.visit_small_value(&mut wr.target);
            v.visit_ptr(&mut wr.props);
        }
    }
}

/// Read-only post-major pointer-target verifier (`LLP 0028.001` §2.3).
/// Uses a dedicated monomorphized walk (NOT `&mut dyn SlotVisitor` on `scan_cell_pointers`)
/// so LLVM keeps `scan_cell_pointers` devirtualized to `MinorEvac`/`MajorEvac` in release!
///
/// # Safety
/// `cell` must point to a valid compacted live cell inside `cage_base`.
pub(crate) unsafe fn verify_major_cell_pointers(
    cage_base: *mut u8,
    cell: HeapPtr32,
    template_ptr: u32,
    to_start: u32,
    to_ptr: u32,
) {
    let owner = cell.raw();
    unsafe {
        visit_cell_ptrs_readonly(cage_base, cell, |raw| {
            let valid = (raw & 7) == 0
                && ((raw >= 8 && raw < template_ptr) || (raw >= to_start && raw < to_ptr));
            assert!(
                valid,
                "post-major dangling/unaligned ptr 0x{raw:08x} inside cell 0x{owner:08x} (template=[8..0x{template_ptr:x}), to=[0x{to_start:x}..0x{to_ptr:x}))"
            );
        });
    }
}

/// Read-only post-minor pointer-target verifier for newly promoted cells (`LLP 0028.001` §2.3).
/// Asserts no newly promoted cell points back into `[nursery_start, nursery_end)`.
///
/// # Safety
/// `cell` must point to a valid newly promoted cell inside `cage_base`.
pub(crate) unsafe fn verify_minor_promoted_cell_pointers(
    cage_base: *mut u8,
    cell: HeapPtr32,
    nursery_start: u32,
    nursery_end: u32,
) {
    let owner = cell.raw();
    unsafe {
        visit_cell_ptrs_readonly(cage_base, cell, |raw| {
            assert!(
                (raw & 7) == 0 && !(raw >= nursery_start && raw < nursery_end),
                "post-minor promoted cell 0x{owner:08x} retains nursery/unaligned ptr 0x{raw:08x} (nursery=[0x{nursery_start:x}..0x{nursery_end:x}))"
            );
        });
    }
}

#[cold]
#[inline(never)]
unsafe fn visit_cell_ptrs_readonly<F: Fn(u32)>(cage_base: *mut u8, cell: HeapPtr32, check: F) {
    let chk_ptr = |p: HeapPtr32| {
        if !p.is_null() {
            check(p.raw());
        }
    };
    let chk_sv = |s: SmallValue| {
        if let Some(p) = s.as_ptr()
            && !p.is_null()
        {
            check(p.raw());
        }
    };
    let p = unsafe { cage_base.add(cell.offset() as usize) };
    let hdr = unsafe { *(p as *const CellHeader) };
    match hdr.kind().expect("valid cell kind") {
        CellKind::BoxedDouble
        | CellKind::StringInline
        | CellKind::StringExternal
        | CellKind::DoubleArray
        | CellKind::BigInt => {}
        CellKind::StringSlice => {
            chk_ptr(unsafe { (*(p as *const StringSliceCell)).parent });
        }
        CellKind::Object => {
            let obj = unsafe { &*(p as *const ObjectCell) };
            chk_ptr(obj.overflow);
            chk_ptr(obj.proto);
            let slots = unsafe {
                core::slice::from_raw_parts(
                    p.add(core::mem::size_of::<ObjectCell>()) as *const SmallValue,
                    hdr.aux() as usize,
                )
            };
            for &s in slots {
                chk_sv(s);
            }
        }
        CellKind::SmallValueArray | CellKind::DictStorage => {
            if (hdr.flags() & FLAG_WEAK_ENTRIES) != 0 {
                return;
            }
            let arr = unsafe { &*(p as *const SmallValueArrayCell) };
            let elems = unsafe {
                core::slice::from_raw_parts(
                    p.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue,
                    arr.len as usize,
                )
            };
            for &s in elems {
                chk_sv(s);
            }
        }
        CellKind::Array => {
            let arr = unsafe { &*(p as *const ArrayCell) };
            chk_ptr(arr.proto);
            chk_ptr(arr.storage);
            chk_ptr(arr.props);
        }
        CellKind::Closure => {
            let cl = unsafe { &*(p as *const ClosureCell) };
            chk_ptr(cl.proto);
            chk_ptr(cl.props);
            let upvals = unsafe {
                core::slice::from_raw_parts(
                    p.add(core::mem::size_of::<ClosureCell>()) as *const SmallValue,
                    hdr.aux() as usize,
                )
            };
            for &u in upvals {
                chk_sv(u);
            }
        }
        CellKind::UpvalCell => chk_sv(unsafe { (*(p as *const UpvalCell)).value }),
        CellKind::NativeFn => {
            let nf = unsafe { &*(p as *const NativeFnCell) };
            chk_ptr(nf.proto);
            if (hdr.flags() & FLAG_NF_BOUND_PTR) != 0 {
                chk_ptr(HeapPtr32::new(nf.bound_cap));
            }
            chk_ptr(nf.props);
            chk_ptr(nf.name_str);
        }
        CellKind::ArrayBuffer => {
            let ab = unsafe { &*(p as *const ArrayBufferCell) };
            chk_ptr(ab.proto);
            chk_ptr(ab.props);
        }
        CellKind::TypedArray => {
            let ta = unsafe { &*(p as *const TypedArrayCell) };
            chk_ptr(ta.buffer);
            chk_ptr(ta.proto);
            chk_ptr(ta.props);
        }
        CellKind::Promise => {
            let pr = unsafe { &*(p as *const PromiseCell) };
            chk_ptr(pr.proto);
            chk_sv(pr.result);
            chk_ptr(pr.reactions);
            chk_ptr(pr.props);
        }
        CellKind::Map | CellKind::Set | CellKind::WeakMap | CellKind::WeakSet => {
            let col = unsafe { &*(p as *const CollectionCell) };
            chk_ptr(col.proto);
            chk_ptr(col.entries);
            chk_ptr(col.props);
            chk_ptr(col.hash_table);
        }
        CellKind::RegExp => {
            let re = unsafe { &*(p as *const RegExpCell) };
            chk_ptr(re.proto);
            chk_ptr(re.source);
            chk_sv(re.last_index);
            chk_ptr(re.props);
        }
        CellKind::Proxy => {
            let px = unsafe { &*(p as *const ProxyCell) };
            chk_ptr(px.target);
            chk_ptr(px.handler);
        }
        CellKind::WeakRef => {
            let wr = unsafe { &*(p as *const WeakRefCell) };
            chk_ptr(wr.proto);
            chk_sv(wr.target);
            chk_ptr(wr.props);
        }
    }
}

/// Post-fixpoint pass for `Heap::collect_major_clearing_weak_refs`:
/// - Surviving (template or evacuated to-space) `WeakRef` targets are updated to their new address.
/// - Unmarked `WeakRef` targets are cleared to `SmallValue::UNDEFINED`.
///
/// Returns the number of `WeakRef` cells cleared during this checkpoint.
///
/// # Safety
/// Must be called after the major GC strong + ephemeron fixpoint has converged and BEFORE
/// from-space / nursery are poisoned or advised away.
pub(crate) unsafe fn resolve_weak_refs_after_major(
    cage_base: *mut u8,
    cage_len: usize,
    weak_refs: &[u32],
    to_start: u32,
    to_end: u32,
) -> Result<usize, crate::gc::OutOfMemory> {
    let mut cleared = 0usize;
    for &w_off in weak_refs {
        let wr = unsafe { &mut *(cage_base.add(w_off as usize) as *mut WeakRefCell) };
        let Some(tp) = wr.target.as_ptr() else {
            // Non-pointer target (already UNDEFINED or a non-registered Symbol) stays untouched.
            continue;
        };
        if tp.is_null() {
            continue;
        }
        let off = tp.offset();
        if off < TEMPLATE_END || (off >= to_start && off < to_end) {
            // Target already resides in template space or to-space -> survives!
            continue;
        }
        if (off as usize) >= cage_len {
            debug_assert!(false, "corrupt WeakRef target offset 0x{off:08x}");
            return Err(crate::gc::OutOfMemory);
        }
        let hdr = unsafe { *(cage_base.add(off as usize) as *const CellHeader) };
        if hdr.is_forwarded() {
            let Some(mut fwd) = HeapPtr32::try_new(hdr.extra)
                .filter(|p| !p.is_null() && (p.raw() as usize) < cage_len)
            else {
                debug_assert!(false, "corrupt WeakRef forwarding ptr 0x{:08x}", hdr.extra);
                return Err(crate::gc::OutOfMemory);
            };
            let foff = fwd.offset();
            if !(foff >= to_start && foff < to_end) {
                let fh = unsafe { *(cage_base.add(foff as usize) as *const CellHeader) };
                if fh.is_forwarded() {
                    let Some(fwd2) = HeapPtr32::try_new(fh.extra)
                        .filter(|p| !p.is_null() && (p.raw() as usize) < cage_len)
                    else {
                        debug_assert!(false, "corrupt WeakRef chained forwarding ptr 0x{:08x}", fh.extra);
                        return Err(crate::gc::OutOfMemory);
                    };
                    fwd = fwd2;
                }
            }
            let final_off = fwd.offset();
            if final_off >= to_start && final_off < to_end {
                wr.target = SmallValue(final_off | wr.target.tag());
                continue;
            }
        }
        wr.target = SmallValue::UNDEFINED;
        cleared += 1;
    }
    Ok(cleared)
}

/// Turn-scoped host arena backing zero-copy ASCII nursery strings and COW buffers.
pub struct HostArena {
    pub bytes: Vec<Box<[u8]>>,
    pub(crate) slabs: Vec<Vec<u8>>,
    pub total_bytes: usize,
    allocated_bytes: usize,
}

impl HostArena {
    pub fn new() -> Self {
        Self { bytes: Vec::new(), slabs: Vec::new(), total_bytes: 0, allocated_bytes: 0 }
    }

    #[inline]
    pub fn allocated_bytes(&self) -> usize { self.allocated_bytes }

    #[inline]
    pub(crate) fn additional_bytes_for_slice(&self, len: usize) -> usize {
        if len > 32 * 1024 {
            len
        } else if self.slabs.last().is_none_or(|s| s.capacity() - s.len() < len) {
            64 * 1024
        } else {
            0
        }
    }

    pub fn push_bytes(&mut self, data: Box<[u8]>) -> (*const u8, usize) {
        let ptr = data.as_ptr();
        let len = data.len();
        self.total_bytes += len;
        self.allocated_bytes += len;
        self.bytes.push(data);
        (ptr, len)
    }

    /// Copy `data` into a contiguous 64 KiB arena slab without per-string `malloc` overhead.
    /// Returned pointer stays pinned for the lifetime of this `HostArena` (slabs never reallocate).
    #[inline]
    pub fn push_slice(&mut self, data: &[u8]) -> (*const u8, usize) {
        let len = data.len();
        if len > 32 * 1024 {
            return self.push_bytes(data.to_vec().into_boxed_slice());
        }
        if self.slabs.last().is_none_or(|s| s.capacity() - s.len() < len) {
            self.slabs.push(Vec::with_capacity(64 * 1024));
            self.allocated_bytes += 64 * 1024;
        }
        let slab = self.slabs.last_mut().unwrap();
        let off = slab.len();
        slab.extend_from_slice(data);
        self.total_bytes += len;
        (unsafe { slab.as_ptr().add(off) }, len)
    }
}

impl Default for HostArena {
    fn default() -> Self {
        Self::new()
    }
}
