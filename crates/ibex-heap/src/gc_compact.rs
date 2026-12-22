//! Cheney minor scan, including runs of records, dense arrays and numeric backing stores.

use super::*;

const PAIR_META: u32 = CellHeader::new(CellKind::Object, 0, 2, 0).meta;
const RECORD_META: u32 = CellHeader::new(CellKind::Object, 0, 4, 0).meta;

impl Heap {
    /// # Safety
    /// The cursor and header identify the first live cell in the unscanned
    /// part of the minor collector's Cheney queue.
    #[inline(always)]
    pub(super) unsafe fn scan_run(
        &mut self,
        scan: u32,
        header: CellHeader,
        records: bool,
        status: &mut u8,
    ) -> u32 {
        if records && header.meta == RECORD_META {
            unsafe { self.scan_records(scan, status) }
        } else if header.meta == PAIR_META
            || matches!(
                header.kind(),
                Some(CellKind::Array | CellKind::SmallValueArray)
            )
        {
            unsafe { self.scan_compact(scan, status) }
        } else {
            scan
        }
    }

    pub(super) fn compact_scan_enabled(&self) -> bool {
        // Fault injection counts individual evacuation attempts.
        #[cfg(test)]
        if self.evac_fault.is_some() {
            return false;
        }
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *ENABLED.get_or_init(|| std::env::var_os("IBEX_GC_NO_PAIR_SCAN").is_none())
    }

    /// Return the first cell for the ordinary scanner, or the end of the queue.
    /// No new weak collections are discovered in these layouts.
    ///
    /// # Safety
    /// `scan` must be a cell boundary in the minor collector's live Cheney queue.
    /// The caller checks status before processing another cell.
    /// @ref LLP 0028.001#2.2 — preserve promotion order and partial OOM recovery.
    #[inline(never)]
    pub(super) unsafe fn scan_compact(&mut self, mut scan: u32, status: &mut u8) -> u32 {
        use crate::cell::{ArrayCell, ObjectCell, object_size};
        const BYTES: usize = object_size(2);
        const _: () = assert!(size_of::<ArrayCell>() == BYTES);
        const _: () = assert!(ibex_value::STAG_OBJECT == 0);
        let base = self.cage_base();
        while scan < self.old_ptr {
            let ptr = unsafe { base.add(scan as usize) };
            let header = unsafe { *ptr.cast::<CellHeader>() };
            // @ref LLP 0028.001#2.2 — no pointers in a double store.
            // Capacity includes any spare words before the next queued cell.
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if header.kind() == Some(CellKind::DoubleArray) {
                scan += crate::cell::double_array_size(header.extra) as u32;
                continue;
            }
            if header.kind() == Some(CellKind::SmallValueArray)
                && header.flags() & FLAG_WEAK_ENTRIES == 0
            {
                let storage = ptr.cast::<SmallValueArrayCell>();
                let len = unsafe { (*storage).len } as usize;
                if !(8..=16).contains(&len) || len > header.extra as usize {
                    break;
                }
                // Two possibly overlapping groups cover only initialized, live
                // slots. A mixed group falls back before any slot changes.
                let slots = unsafe { storage.add(1).cast::<SmallValue>() };
                let mut tags = 0;
                for i in 0..8 {
                    tags |= unsafe { (*slots.add(i)).0 ^ ibex_value::STAG_SMI };
                    tags |= unsafe { (*slots.add(len - 8 + i)).0 ^ ibex_value::STAG_SMI };
                }
                if tags & ibex_value::STAG_MASK != 0 {
                    break;
                }
                scan += crate::cell::sv_array_size(header.extra) as u32;
                continue;
            }
            if header.kind() == Some(CellKind::Array) {
                // Skip proto and props only when neither needs updating.
                let array = unsafe { &mut *ptr.cast::<ArrayCell>() };
                if self.is_nursery(array.proto)
                    || !array.props.is_null()
                    || !self.is_nursery(array.storage)
                {
                    break;
                }
                let src = self.raw_unchecked(array.storage);
                let storage = unsafe { *src.cast::<CellHeader>() };
                // Copy the capacity, including spare slots and weak flags.
                #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
                let bytes = {
                    if storage.is_forwarded() {
                        break;
                    }
                    match storage.kind() {
                        Some(CellKind::SmallValueArray) => {
                            crate::cell::sv_array_size(storage.extra)
                        }
                        Some(CellKind::DoubleArray) => {
                            crate::cell::double_array_size(storage.extra)
                        }
                        _ => break,
                    }
                };
                #[cfg(not(all(target_os = "macos", target_arch = "aarch64")))]
                let bytes = {
                    if storage.kind() != Some(CellKind::SmallValueArray) || storage.is_forwarded() {
                        break;
                    }
                    crate::cell::sv_array_size(storage.extra)
                };
                let Ok(dst) = (unsafe { self.copy_to_old(src, bytes) }) else {
                    break;
                };
                array.storage = dst;
                scan += BYTES as u32;
                continue;
            }
            if header.meta != PAIR_META {
                break;
            }
            let obj = unsafe { &*ptr.cast::<ObjectCell>() };
            if !obj.overflow.is_null() || self.is_nursery(obj.proto) {
                break;
            }
            // PAIR_META proves two initialized slots. The parent's copy is
            // disjoint from nursery sources and future old-space allocations.
            let [a, b] =
                unsafe { &mut *ptr.add(size_of::<ObjectCell>()).cast::<[SmallValue; 2]>() };
            if a.tag() != ibex_value::STAG_OBJECT
                || a.0 < self.nursery_start
                || a.0 >= self.nursery_end
            {
                break;
            }
            let left = unsafe { base.add(a.0 as usize) };
            if b.tag() == ibex_value::STAG_OBJECT
                && b.0 >= self.nursery_start
                && b.0 < self.nursery_end
                && a.0 != b.0
            {
                let right = unsafe { base.add(b.0 as usize) };
                let (l, r) = unsafe { (*left.cast::<CellHeader>(), *right.cast::<CellHeader>()) };
                if l.meta != PAIR_META || r.meta != PAIR_META {
                    break;
                }
                // Both distinct nursery records are fresh at this point.
                // If only one would fit, let the scalar visitor do that copy.
                let Some(dst) = self.alloc_old_raw(BYTES * 2) else {
                    break;
                };
                for (src, off, slot) in [(left, dst.raw(), a), (right, dst.raw() + BYTES as u32, b)]
                {
                    unsafe {
                        core::ptr::copy_nonoverlapping(src, base.add(off as usize), BYTES);
                        *src.cast::<CellHeader>() = CellHeader {
                            meta: PAIR_META | FLAG_FORWARDED,
                            extra: off,
                        };
                    }
                    *slot = SmallValue(off);
                }
            } else {
                let l = unsafe { *left.cast::<CellHeader>() };
                if l.kind() != Some(CellKind::Array) || l.is_forwarded() {
                    break;
                }
                let Ok(dst) = (unsafe { self.copy_to_old(left, BYTES) }) else {
                    break;
                };
                *a = SmallValue(dst.raw());
                // Check after forwarding the array. Aliased slots may now
                // name its copy. Keep invalid and second hops on the checked path.
                if let Some(source) = b.as_ptr()
                    && self.is_nursery(source)
                {
                    let sh = unsafe { *self.raw_unchecked(source).cast::<CellHeader>() };
                    if sh.is_forwarded()
                        && let Some(alias) = self.checked_fwd_ptr(sh.extra)
                        && alias.raw() >= self.active_old_start()
                        && alias.raw() < self.old_ptr
                    {
                        *b = SmallValue(alias.raw() | b.tag());
                    } else {
                        MinorEvac::new(self, status).visit_small_value(b);
                    }
                }
                if *status != GC_STATUS_OK {
                    break;
                }
            }
            scan += BYTES as u32;
        }
        scan
    }
}

// @ref LLP 0028.001#2.2 — macOS ARM64 shares the scan without x86 prefetch.
pub(super) fn record_scan_enabled() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(any(
        target_arch = "x86_64",
        all(target_os = "macos", target_arch = "aarch64")
    )) && *ENABLED.get_or_init(|| std::env::var_os("IBEX_GC_NO_RECORD_SCAN").is_none())
}

impl Heap {
    /// Scan consecutive four-slot records. Only the read cursor can get ahead
    /// of the collector. No forwarding decisions are cached across slots.
    ///
    /// # Safety
    /// The cursor starts at a promoted record with RECORD_META in the live queue.
    /// @ref LLP 0028.001#2.2 — keep minor promotion order and OOM behavior.
    #[inline(never)]
    unsafe fn scan_records(&mut self, scan: u32, status: &mut u8) -> u32 {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if *ENABLED.get_or_init(|| std::env::var_os("IBEX_GC_NO_RECORD_BATCH").is_none()) {
            static LOCAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *LOCAL.get_or_init(|| std::env::var_os("IBEX_GC_NO_RECORD_LOCAL").is_none()) {
                unsafe { self.scan_record_run::<true, true>(scan, status) }
            } else {
                unsafe { self.scan_record_run::<true, false>(scan, status) }
            }
        } else {
            unsafe { self.scan_record_run::<false, false>(scan, status) }
        }
    }

    // @ref LLP 0028.001#2.2 — read-ahead already checked RECORD_META.
    // The queued object keeps its layout while its children move.
    #[inline(never)]
    unsafe fn mixed_record(&mut self, p: *mut u8, status: &mut u8) {
        let mut evac = MinorEvac::new(self, status);
        unsafe { crate::gc_telemetry::scan_object_slots(p, 4, &mut evac) };
    }

    #[inline(never)]
    fn mixed_slot(&mut self, slot: &mut SmallValue, status: &mut u8) {
        MinorEvac::new(self, status).visit_small_value(slot);
    }

    // SAFETY: same initial cursor and visit order as scan_records.
    // Keep mixed layouts and general evacuation outside the hot loop.
    // The disabled version retains the original scanner for comparison.
    #[inline(never)]
    unsafe fn scan_record_run<const BATCH: bool, const LOCAL: bool>(
        &mut self,
        mut scan: u32,
        status: &mut u8,
    ) -> u32 {
        use crate::cell::{ObjectCell, object_size};
        const BYTES: u32 = object_size(4) as u32;
        // Bound read-ahead to six cache lines of queued records.
        const WINDOW: u32 = 12 * BYTES;
        let base = self.cage_base();
        let start = self.nursery_start;
        let size = self.nursery_end - start;
        let mut ready = scan;
        // @ref LLP 0028.001#2.2 — keep the queue end local across
        // direct copies. Publish before every call that can allocate
        // or follow a forwarding pointer and before leaving the run.
        let mut top = self.old_ptr;
        // @ref LLP 0029#3.5 — crossing into another page batch can
        // trigger advice. Leave every crossing to the old allocator.
        let ceiling = |heap: &Self| {
            #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
            {
                heap.old_limit.min(heap.old_ptr | (Cage::BATCH - 1))
            }
            #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
            {
                heap.old_limit
            }
        };
        // The limit, nursery and active space cannot change during
        // Cheney scanning. An intervening ordinary promotion can only
        // move the cursor forward, making an older bound conservative.
        let mut last_start = ceiling(self).saturating_sub(BYTES);
        loop {
            let end = top.min(scan.saturating_add(WINDOW));
            while ready < end {
                let ptr = unsafe { base.add(ready as usize).cast::<ObjectCell>() };
                if unsafe { (*ptr.cast::<CellHeader>()).meta } != RECORD_META {
                    break;
                }
                // For values outside the nursery range, hint the record
                // itself. Both alternatives are always inside the cage.
                #[cfg(target_arch = "x86_64")]
                for value in unsafe { *ptr.add(1).cast::<[SmallValue; 2]>() } {
                    use core::arch::x86_64::{_MM_HINT_T0, _mm_prefetch};
                    let young = if LOCAL {
                        // This hint is safe at any byte inside the nursery.
                        // Test the actual tag only on the current cell.
                        value.0.wrapping_sub(start) < size
                    } else if BATCH {
                        // The aligned nursery bounds make a nonzero tag
                        // rotate above every possible in-range index.
                        const {
                            assert!(ibex_value::STAG_MASK == 7 && ibex_value::STAG_OBJECT == 0);
                        }
                        debug_assert_eq!((start | size) & 7, 0);
                        value.0.wrapping_sub(start).rotate_right(3) < (size >> 3)
                    } else {
                        (value.0.wrapping_sub(start) < size)
                            & (value.tag() == ibex_value::STAG_OBJECT)
                    };
                    let off = if young { value.0 } else { ready };
                    unsafe { _mm_prefetch::<_MM_HINT_T0>(base.add(off as usize).cast()) };
                }
                ready += BYTES;
            }
            if ready == scan {
                self.old_ptr = top;
                return scan;
            }
            let ptr = unsafe { base.add(scan as usize).cast::<ObjectCell>() };
            let obj = unsafe { &*ptr };
            let [a, b, c, d] = unsafe { &mut *ptr.add(1).cast::<[SmallValue; 4]>() };
            // @ref LLP 0028.001#2.2 — clearing the tag cannot cross an
            // aligned nursery bound. An in-range immediate just takes the visitor.
            let young_tail = (c.0.wrapping_sub(start) < size) | (d.0.wrapping_sub(start) < size);
            if !obj.overflow.is_null() || self.is_nursery(obj.proto) || young_tail {
                self.old_ptr = top;
                if BATCH {
                    unsafe { self.mixed_record(ptr.cast(), status) };
                } else {
                    let mut evac = MinorEvac::new(self, status);
                    unsafe { scan_cell_pointers_with(base, HeapPtr32::new(scan), &mut evac) };
                }
                if *status != GC_STATUS_OK {
                    return scan;
                }
                top = self.old_ptr;
                scan += BYTES;
                continue;
            }
            // The nursery bounds are tag-aligned. Check each child again
            // because the preceding visit may have installed its forwarding.
            for slot in [a, b] {
                if slot.0.wrapping_sub(start) >= size {
                    continue;
                }
                if LOCAL && top > last_start {
                    self.old_ptr = top;
                    self.mixed_slot(slot, status);
                    if *status != GC_STATUS_OK {
                        return scan;
                    }
                    top = self.old_ptr;
                    last_start = ceiling(self).saturating_sub(BYTES);
                    continue;
                }
                if slot.tag() == ibex_value::STAG_OBJECT {
                    let src = unsafe { base.add(slot.0 as usize) };
                    if unsafe { (*src.cast::<CellHeader>()).meta } == RECORD_META {
                        if BATCH && top <= last_start {
                            // A complete, unforwarded four-slot record fits.
                            // The source is in the nursery, the destination
                            // follows every initialized cell in the queue.
                            let dst = top;
                            top += BYTES;
                            if !LOCAL {
                                self.old_ptr = top;
                            }
                            self.clear_fresh_header(dst);
                            unsafe {
                                core::ptr::copy_nonoverlapping(
                                    src,
                                    base.add(dst as usize),
                                    BYTES as usize,
                                );
                                *src.cast::<CellHeader>() = CellHeader {
                                    meta: RECORD_META | FLAG_FORWARDED,
                                    extra: dst,
                                };
                            }
                            *slot = SmallValue(dst);
                            continue;
                        }
                        self.old_ptr = top;
                        let Ok(dst) = (unsafe { self.copy_to_old(src, BYTES as usize) }) else {
                            *status = GC_STATUS_OOM;
                            return scan;
                        };
                        top = self.old_ptr;
                        if BATCH {
                            last_start = ceiling(self).saturating_sub(BYTES);
                        }
                        *slot = SmallValue::from_object(dst);
                        continue;
                    }
                }
                self.old_ptr = top;
                if BATCH {
                    self.mixed_slot(slot, status)
                } else {
                    MinorEvac::new(self, status).visit_small_value(slot);
                }
                top = self.old_ptr;
                if *status != GC_STATUS_OK {
                    return scan;
                }
            }
            scan += BYTES;
        }
    }
}

/// One span covers the initialized references of a queued cell, in the
/// same order as scan_cell_slots. Raw heap pointers have tag zero, so
/// they can share a visit loop with compressed values. Never include a
/// shape ID, spare capacity, weak entries or scalar length in that span.
/// @ref LLP 0028.001#2.4 — contiguous reference spans in the minor queue
#[derive(Clone, Copy)]
struct ReferenceSpan {
    bytes: u32,
    offset: usize,
    count: usize,
}

impl ReferenceSpan {
    /// # Safety
    /// p starts a live queue cell with the supplied unforwarded header.
    #[inline(always)]
    unsafe fn read(p: *const u8, header: CellHeader) -> Option<Self> {
        use crate::cell::{
            ArrayCell, BoxedDoubleCell, ObjectCell, StringSliceCell, UpvalCell, double_array_size,
            object_size, sv_array_size,
        };
        use core::mem::offset_of;
        const {
            assert!(ibex_value::STAG_OBJECT == 0);
            assert!(size_of::<HeapPtr32>() == size_of::<SmallValue>());
            assert!(offset_of!(ObjectCell, proto) == offset_of!(ObjectCell, overflow) + 4);
            assert!(size_of::<ObjectCell>() == offset_of!(ObjectCell, proto) + 4);
            assert!(offset_of!(ArrayCell, storage) == offset_of!(ArrayCell, proto) + 4);
            assert!(offset_of!(ArrayCell, props) == offset_of!(ArrayCell, storage) + 4);
        }
        let (bytes, offset, count) = match header.kind()? {
            CellKind::Object => (
                object_size(header.aux()),
                offset_of!(ObjectCell, overflow),
                header.aux() as usize + 2,
            ),
            CellKind::SmallValueArray | CellKind::DictStorage => {
                let count = if header.flags() & FLAG_WEAK_ENTRIES != 0 {
                    0
                } else {
                    // SAFETY: both backings store length at this offset.
                    unsafe { (*p.cast::<SmallValueArrayCell>()).len as usize }
                };
                (
                    sv_array_size(header.extra),
                    size_of::<SmallValueArrayCell>(),
                    count,
                )
            }
            CellKind::Array => (size_of::<ArrayCell>(), offset_of!(ArrayCell, proto), 3),
            CellKind::StringSlice => (
                size_of::<StringSliceCell>(),
                offset_of!(StringSliceCell, parent),
                1,
            ),
            CellKind::UpvalCell => (size_of::<UpvalCell>(), offset_of!(UpvalCell, value), 1),
            CellKind::StringInline => {
                // SAFETY: the reserved byte length determines the next cell.
                let n = unsafe { (*p.cast::<StringInlineCell>()).byte_len as usize };
                (string_inline_size(n), 0, 0)
            }
            CellKind::BoxedDouble => (size_of::<BoxedDoubleCell>(), 0, 0),
            CellKind::DoubleArray => (double_array_size(header.extra), 0, 0),
            _ => return None,
        };
        Some(Self {
            bytes: bytes as u32,
            offset,
            count,
        })
    }
}

/// # Safety
/// src starts a complete unforwarded nursery cell with this header.
/// Exclude cells that need external ownership changes or conversion.
#[inline(always)]
unsafe fn small_copy_bytes(src: *const u8, address: HeapPtr32, header: CellHeader) -> usize {
    use crate::cell::{
        ArrayCell, BoxedDoubleCell, ObjectCell, StringSliceCell, UpvalCell, double_array_size,
        object_size, sv_array_size,
    };
    match header.kind() {
        Some(CellKind::Object) => {
            if header.aux() == 4 {
                // SAFETY: these four slots are initialized. Preserve the
                // adjacent-number promotion in evacuate_cell and its order.
                let first = unsafe { *src.add(size_of::<ObjectCell>()).cast::<SmallValue>() };
                if first.0.wrapping_sub(address.raw())
                    == object_size(4) as u32 + ibex_value::STAG_BOXED_DOUBLE
                {
                    return 0;
                }
            }
            object_size(header.aux())
        }
        Some(CellKind::SmallValueArray | CellKind::DictStorage) => sv_array_size(header.extra),
        Some(CellKind::Array) => size_of::<ArrayCell>(),
        Some(CellKind::BoxedDouble) => size_of::<BoxedDoubleCell>(),
        Some(CellKind::StringSlice) => size_of::<StringSliceCell>(),
        Some(CellKind::UpvalCell) => size_of::<UpvalCell>(),
        Some(CellKind::DoubleArray) => double_array_size(header.extra),
        Some(CellKind::StringInline) => {
            // SAFETY: this is a complete inline string.
            string_inline_size(unsafe { (*src.cast::<StringInlineCell>()).byte_len as usize })
        }
        _ => 0,
    }
}

impl Heap {
    /// Scan a run of mixed cells. Keep a local queue end only across
    /// non-failing copies. The ordinary visitor handles chained forwarding,
    /// external payloads, adjacent boxed numbers and any lack of room.
    ///
    /// # Safety
    /// scan is the first unscanned minor queue cell. The heap is exclusively
    /// held, status is OK and no fault injection or page crossing hook is active.
    /// @ref LLP 0028.001#2.4 — preserve alias and failure behavior across spans
    #[inline(never)]
    pub(super) unsafe fn scan_spans(&mut self, mut scan: u32, status: &mut u8) -> u32 {
        let base = self.cage_base();
        let start = self.nursery_start;
        let young_bytes = self.nursery_end - start;
        let (old_base, old_end) = self.active_old_bounds();
        let mut top = self.old_ptr;
        while scan < top {
            // SAFETY: scan advances only by the current cell's reserved size.
            let p = unsafe { base.add(scan as usize) };
            let header = unsafe { *p.cast::<CellHeader>() };
            let Some(span) = (unsafe { ReferenceSpan::read(p, header) }) else {
                break;
            };
            // SAFETY: the span includes only initialized 32-bit reference
            // fields. The current cell precedes all new copies in the queue.
            let slots = unsafe { p.add(span.offset).cast::<u32>() };
            for i in 0..span.count {
                let slot = unsafe { slots.add(i) };
                let sv = SmallValue(unsafe { *slot });
                // Both nursery bounds are aligned. A tag cannot move an
                // aligned address across either bound.
                if sv.0.wrapping_sub(start) >= young_bytes {
                    continue;
                }
                let Some(mut address) = sv.as_ptr() else {
                    continue;
                };
                // SAFETY: a live pointer slot identifies a nursery cell.
                let src = unsafe { base.add(address.raw() as usize) };
                let h = unsafe { *src.cast::<CellHeader>() };
                if h.is_forwarded() {
                    if h.extra >= old_base && h.extra < old_end && h.extra & 7 == 0 {
                        unsafe { *slot = h.extra | sv.tag() };
                        continue;
                    }
                } else {
                    let bytes = unsafe { small_copy_bytes(src, address, h) };
                    if (16..=64).contains(&bytes) && bytes as u32 <= self.old_limit - top {
                        // SAFETY: the source cell is disjoint from the
                        // reservation. Both copies stay inside it, including
                        // any overlap in the middle. Forward before the next
                        // slot can encounter this source again.
                        unsafe {
                            let dst = base.add(top as usize);
                            if bytes <= 32 {
                                core::ptr::copy_nonoverlapping(src, dst, 16);
                                core::ptr::copy_nonoverlapping(
                                    src.add(bytes - 16),
                                    dst.add(bytes - 16),
                                    16,
                                );
                            } else {
                                core::ptr::copy_nonoverlapping(src, dst, 32);
                                core::ptr::copy_nonoverlapping(
                                    src.add(bytes - 32),
                                    dst.add(bytes - 32),
                                    32,
                                );
                            }
                            *src.cast::<CellHeader>() = CellHeader {
                                meta: h.meta | FLAG_FORWARDED,
                                extra: top,
                            };
                            *slot = top | sv.tag();
                        }
                        top += bytes as u32;
                        continue;
                    }
                }
                self.old_ptr = top;
                MinorEvac::new(self, status).visit_ptr(&mut address);
                if *status != GC_STATUS_OK {
                    return scan;
                }
                // SAFETY: ordinary evacuation only appends to this queue.
                unsafe { *slot = address.raw() | sv.tag() };
                top = self.old_ptr;
            }
            scan += span.bytes;
        }
        self.old_ptr = top;
        scan
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cell::{ArrayCell, ObjectCell, object_size, sv_array_size};

    fn record<const N: usize>(heap: &mut Heap, slots: [SmallValue; N], id: u32) -> HeapPtr32 {
        let cap = u16::try_from(N).unwrap();
        let p = heap.try_alloc_nursery(object_size(cap)).unwrap();
        unsafe {
            let raw = heap.ptr_to_raw(p).cast::<ObjectCell>();
            *raw = ObjectCell {
                header: CellHeader::new(CellKind::Object, 0, cap, id),
                overflow: HeapPtr32::NULL,
                proto: HeapPtr32::NULL,
            };
            *raw.add(1).cast::<[SmallValue; N]>() = slots;
        }
        p
    }

    #[test]
    fn record_scan_preserves_order_and_stops_before_other_layouts() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let child = record(&mut heap, [SmallValue::EMPTY; 4], 1);
        let alias = SmallValue::from_object(child);
        let proto = record(
            &mut heap,
            [alias, alias, SmallValue::EMPTY, SmallValue::NULL],
            2,
        );
        let pair = record(&mut heap, [SmallValue::NULL; 2], 3);
        let spill = heap.try_alloc_nursery(sv_array_size(0)).unwrap();
        unsafe {
            *heap.ptr_to_raw(spill).cast::<SmallValueArrayCell>() = SmallValueArrayCell {
                header: CellHeader::new(CellKind::SmallValueArray, 0, 0, 0),
                len: 0,
                pad: 0,
            };
        }
        let root = record(
            &mut heap,
            [child, child, pair, proto].map(SmallValue::from_object),
            4,
        );
        unsafe {
            let obj = heap.ptr_to_raw(root).cast::<ObjectCell>();
            (*obj).overflow = spill;
            (*obj).proto = proto;
        }
        let dst = heap.evacuate_cell(root).unwrap();
        let boundary = heap.old_ptr;
        let mut status = GC_STATUS_OK;
        assert_eq!(
            unsafe { heap.scan_records(dst.raw(), &mut status) },
            boundary
        );
        assert_eq!(status, GC_STATUS_OK);
        let obj = heap.ptr_to_raw(dst).cast::<ObjectCell>();
        let proto = boundary + sv_array_size(0) as u32;
        let child = proto + object_size(4) as u32;
        let pair = child + object_size(4) as u32;
        assert_eq!(unsafe { (*obj).overflow.raw() }, boundary);
        assert_eq!(unsafe { (*obj).proto.raw() }, proto);
        let moved = unsafe { *obj.add(1).cast::<[SmallValue; 4]>() };
        assert_eq!(moved.map(|v| v.0), [child, child, pair, proto]);
        assert_eq!(unsafe { heap.scan_records(proto, &mut status) }, pair);
        assert_eq!(status, GC_STATUS_OK);
        let obj = heap.ptr_to_raw(HeapPtr32::new(proto)).cast::<ObjectCell>();
        let aliases = unsafe { *obj.add(1).cast::<[SmallValue; 4]>() };
        assert_eq!(
            aliases.map(|v| v.0),
            [child, child, SmallValue::EMPTY.0, SmallValue::NULL.0]
        );
        assert_eq!(heap.old_ptr, pair + object_size(2) as u32);
    }

    #[test]
    fn record_scan_follows_aliases_and_preserves_tagged_values_across_batches() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        const BYTES: u32 = object_size(4) as u32;
        // A 128 KiB page-prefault boundary falls inside these promotions.
        let mut parents = Vec::new();
        let mut expected = Vec::new();
        for n in 0..4100 {
            let item = record(&mut heap, [SmallValue::NULL; 4], n);
            let edge = SmallValue::from_object(item);
            let value = SmallValue::from_smi((item.raw() / 8) as i32).unwrap();
            assert!(value.0 >= heap.nursery_start && value.0 < heap.nursery_end);
            let slots = [
                edge,
                if n % 2 == 0 { edge } else { value },
                SmallValue::EMPTY,
                SmallValue::NULL,
            ];
            parents.push(record(&mut heap, slots, 1));
            expected.push((item, value));
        }
        let start = heap.old_ptr;
        for parent in parents {
            heap.evacuate_cell(parent).unwrap();
        }
        let first = heap.old_ptr;
        heap.gc_stress = true;
        let mut status = GC_STATUS_OK;
        // SAFETY: the queue contains only the freshly promoted parents.
        let end = unsafe { heap.scan_records(start, &mut status) };
        assert_eq!(status, GC_STATUS_OK);
        assert_eq!(end, heap.old_ptr);
        assert_eq!(end - first, first - start);
        for (i, (source, immediate)) in expected.into_iter().enumerate() {
            let offset = i as u32 * BYTES;
            let parent = HeapPtr32::new(start + offset);
            let child = HeapPtr32::new(first + offset);
            let edge = SmallValue::from_object(child);
            let entries = slots(&heap, parent);
            assert_eq!(entries, [edge, if i % 2 == 0 { edge } else { immediate }]);
            // Inspect the forwarding header before this nursery is reset.
            let old = unsafe { *heap.raw_unchecked(source).cast::<CellHeader>() };
            assert!(old.is_forwarded());
            assert_eq!(old.extra, child.raw());
            let saved = unsafe { *heap.ptr_to_raw(child).cast::<CellHeader>() };
            assert_eq!(saved.extra, i as u32);
        }
    }

    #[test]
    fn record_scan_oom_keeps_first_copy_and_unvisited_slots() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let first = record(&mut heap, [SmallValue::EMPTY; 4], 1);
        let second = record(&mut heap, [SmallValue::EMPTY; 4], 2);
        let root = record(
            &mut heap,
            [
                SmallValue::from_object(first),
                SmallValue::from_object(second),
                SmallValue::EMPTY,
                SmallValue::NULL,
            ],
            3,
        );
        let dst = heap.evacuate_cell(root).unwrap();
        let copy = heap.old_ptr;
        heap.old_limit = copy + object_size(4) as u32;
        let mut status = GC_STATUS_OK;
        unsafe { heap.scan_records(dst.raw(), &mut status) };
        assert_eq!(status, GC_STATUS_OOM);
        let obj = heap.ptr_to_raw(dst).cast::<ObjectCell>();
        let slots = unsafe { *obj.add(1).cast::<[SmallValue; 4]>() };
        assert_eq!(
            slots.map(|v| v.0),
            [copy, second.raw(), SmallValue::EMPTY.0, SmallValue::NULL.0]
        );
        assert_eq!(heap.old_ptr, heap.old_limit);
        let original = heap.ptr_to_raw(second).cast::<ObjectCell>();
        assert!(!unsafe { (*original).header.is_forwarded() });
        // The major collector can recover from the partially promoted root.
        heap.old_limit = heap.active_old_start() + heap.old_space_size;
        let mut root = Root(dst);
        heap.collect_major(&mut root).unwrap();
        let obj = heap.ptr_to_raw(root.0).cast::<ObjectCell>();
        let [a, b, _, _] = unsafe { *obj.add(1).cast::<[SmallValue; 4]>() };
        for (slot, id) in [(a, 1), (b, 2)] {
            let ptr = slot.as_ptr().unwrap();
            assert!(!heap.is_nursery(ptr));
            let child = heap.ptr_to_raw(ptr).cast::<ObjectCell>();
            assert_eq!(unsafe { (*child).header.extra }, id);
        }
    }

    #[test]
    fn record_scan_distinguishes_old_and_young_trailing_slots() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let young = record(&mut heap, [SmallValue::NULL; 4], 1);
        let anchor = record(&mut heap, [SmallValue::NULL; 4], 2);
        let old = SmallValue::from_object(heap.evacuate_cell(anchor).unwrap());
        let edge = SmallValue::from_object(young);
        let int = SmallValue::from_smi((young.raw() / 8) as i32).unwrap();
        let roots = [[edge, old, old, old], [old, old, int, edge], [old, old, edge, old]]
            .map(|slots| record(&mut heap, slots, 3))
            .map(|p| heap.evacuate_cell(p).unwrap());
        let moved = SmallValue::from_object(HeapPtr32::new(heap.old_ptr));
        let mut status = GC_STATUS_OK;
        // SAFETY: the three promoted parents are consecutive four-slot records.
        let end = unsafe { heap.scan_records(roots[0].raw(), &mut status) };
        assert_eq!((status, end), (GC_STATUS_OK, moved.0 + object_size(4) as u32));
        let slots = roots.map(|p| unsafe {
            *heap.ptr_to_raw(p).cast::<ObjectCell>().add(1).cast::<[SmallValue; 4]>()
        });
        assert_eq!(slots[0], [moved, old, old, old]);
        assert_eq!(slots[1], [old, old, int, moved]);
        assert_eq!(slots[2], [old, old, moved, old]);
    }

    #[test]
    fn mixed_record_oom_stops_before_a_forwarded_tail_alias() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let [a, b] = [1, 2].map(|id| record(&mut heap, [SmallValue::NULL; 4], id));
        let root = record(&mut heap, [a, a, b, a].map(SmallValue::from_object), 3);
        let dst = heap.evacuate_cell(root).unwrap();
        let copy = heap.old_ptr;
        heap.old_limit = copy + object_size(4) as u32;
        let mut status = GC_STATUS_OK;
        // SAFETY: dst is the first promoted four-slot object in the queue.
        let stop = unsafe { heap.scan_records(dst.raw(), &mut status) };
        assert_eq!((stop, status), (dst.raw(), GC_STATUS_OOM));
        assert_eq!(heap.old_ptr, heap.old_limit);
        let obj = heap.ptr_to_raw(dst).cast::<ObjectCell>();
        let slots = unsafe { *obj.add(1).cast::<[SmallValue; 4]>() };
        // Slot two cannot be promoted. Even the alias after it must stay untouched.
        assert_eq!(slots.map(|v| v.0), [copy, copy, b.raw(), a.raw()]);
    }

    #[test]
    fn record_scan_publishes_promotions_before_mixed_records_slots_and_stop() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let mut child = |id| record(&mut heap, [SmallValue::EMPTY; 4], id);
        let [a, b, proto, extra, tail] = [1, 2, 3, 4, 9].map(&mut child);
        let short = record(&mut heap, [SmallValue::NULL; 2], 5);
        let parent = |x, y| {
            [
                SmallValue::from_object(x),
                SmallValue::from_object(y),
                SmallValue::EMPTY,
                SmallValue::EMPTY,
            ]
        };
        let first = record(&mut heap, parent(a, b), 6);
        let mixed = record(&mut heap, parent(b, a), 7);
        let small = record(&mut heap, parent(extra, short), 8);
        let last = record(&mut heap, parent(short, tail), 10);
        unsafe {
            (*heap.ptr_to_raw(mixed).cast::<ObjectCell>()).proto = proto;
        }
        let [first, mixed, small, last] =
            [first, mixed, small, last].map(|p| heap.evacuate_cell(p).unwrap());
        let start = heap.old_ptr;
        let step = object_size(4) as u32;
        let pair = start + 4 * step;
        let after = pair + object_size(2) as u32;
        let mut status = GC_STATUS_OK;
        // SAFETY: the four promoted parents start the Cheney queue.
        let stop = unsafe { heap.scan_records(first.raw(), &mut status) };
        assert_eq!(status, GC_STATUS_OK);
        assert_eq!(stop, pair);
        assert_eq!(heap.old_ptr, after + step);
        assert_eq!(slots(&heap, first), [start, start + step].map(SmallValue));
        assert_eq!(slots(&heap, mixed), [start + step, start].map(SmallValue));
        let p = heap.ptr_to_raw(mixed).cast::<ObjectCell>();
        assert_eq!(unsafe { (*p).proto.raw() }, start + 2 * step);
        assert_eq!(
            slots(&heap, small),
            [start + 3 * step, pair].map(SmallValue)
        );
        assert_eq!(slots(&heap, last), [pair, after].map(SmallValue));
    }

    fn slots(heap: &Heap, p: HeapPtr32) -> [SmallValue; 2] {
        unsafe {
            *heap
                .ptr_to_raw(p)
                .cast::<ObjectCell>()
                .add(1)
                .cast::<[SmallValue; 2]>()
        }
    }

    #[test]
    fn partial_room_or_repeated_child_leaves_record_for_regular_scan() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let left = record(&mut heap, [SmallValue::EMPTY; 2], 1);
        let right = record(&mut heap, [SmallValue::EMPTY; 2], 2);
        let children = [left, right].map(SmallValue::from_object);
        let src = record(&mut heap, children, 3);
        let dst = heap.evacuate_cell(src).unwrap();
        let limit = heap.old_limit;
        let start = heap.old_ptr;
        heap.old_limit = start + object_size(2) as u32;
        let mut status = GC_STATUS_OK;
        assert_eq!(
            unsafe { heap.scan_compact(dst.raw(), &mut status) },
            dst.raw()
        );
        assert_eq!(heap.old_ptr, start);
        assert_eq!(slots(&heap, dst), children);
        heap.old_limit = limit;
        let second = unsafe {
            heap.ptr_to_raw(dst)
                .cast::<ObjectCell>()
                .add(1)
                .cast::<[SmallValue; 2]>()
        };
        unsafe {
            (*second)[1] = children[0];
        }
        assert_eq!(
            unsafe { heap.scan_compact(dst.raw(), &mut status) },
            dst.raw()
        );
        assert_eq!(heap.old_ptr, start);
        unsafe {
            (*second)[1] = children[1];
        }
        assert_eq!(unsafe { heap.scan_compact(dst.raw(), &mut status) }, start);
        assert_eq!(status, GC_STATUS_OK);
        assert_eq!(
            slots(&heap, dst).map(|s| s.0),
            [start, start + object_size(2) as u32]
        );
        assert_eq!(heap.old_ptr, start + 2 * object_size(2) as u32);
    }

    struct Root(HeapPtr32);
    impl RootVisitor for Root {
        fn visit_native_cursors(&mut self, _f: &mut dyn FnMut(&mut HeapPtr32, &mut u32)) {}
        fn for_each_active_cursor_col(&self, _f: &mut dyn FnMut(HeapPtr32)) {}
        fn visit_roots(&mut self, visitor: &mut dyn SlotVisitor) {
            visitor.visit_ptr(&mut self.0);
        }
    }

    #[test]
    fn double_storage_waits_for_full_capacity_and_forwards_once() {
        use crate::cell::{DoubleArrayCell, ElementsKind, double_array_size};
        const CAP: u32 = 5;
        const LEN: u32 = 3;
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let bytes = double_array_size(CAP);
        let storage = heap.try_alloc_nursery(bytes).unwrap();
        let array = heap.try_alloc_nursery(size_of::<ArrayCell>()).unwrap();
        // Preserve the sign bit, a NaN payload and both spare words.
        let data = [(-0.0f64).to_bits(), 0x7ff8_0000_0000_0001, 1, 2, 3];
        unsafe {
            let p = heap.ptr_to_raw(storage).cast::<DoubleArrayCell>();
            *p = DoubleArrayCell {
                header: CellHeader::new(CellKind::DoubleArray, 0, 0, CAP),
                len: LEN,
                pad: 0,
            };
            *p.add(1).cast::<[u64; CAP as usize]>() = data;
            *heap.ptr_to_raw(array).cast::<ArrayCell>() = ArrayCell {
                header: CellHeader::new(CellKind::Array, 0, ElementsKind::PackedDouble as u16, LEN),
                storage,
                proto: HeapPtr32::NULL,
                props: HeapPtr32::NULL,
                shape_id: 1,
            };
        }
        let dst = heap.evacuate_cell(array).unwrap();
        let limit = heap.old_limit;
        let start = heap.old_ptr;
        let mut status = GC_STATUS_OK;
        heap.old_limit = start + double_array_size(LEN) as u32;
        assert_eq!(
            unsafe { heap.scan_compact(dst.raw(), &mut status) },
            dst.raw()
        );
        assert_eq!(heap.old_ptr, start);
        assert_eq!(
            unsafe { (*heap.ptr_to_raw(dst).cast::<ArrayCell>()).storage },
            storage
        );
        heap.old_limit = limit;
        let end = start + bytes as u32;
        let next = unsafe { heap.scan_compact(dst.raw(), &mut status) };
        if !cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            assert_eq!(next, dst.raw());
            assert_eq!(heap.old_ptr, start);
            assert_eq!(heap.evacuate_cell(storage).unwrap().raw(), start);
            assert_eq!(heap.old_ptr, end);
            return;
        }
        assert_eq!(next, end);
        assert_eq!(status, GC_STATUS_OK);
        let moved = unsafe { (*heap.ptr_to_raw(dst).cast::<ArrayCell>()).storage };
        assert_eq!(moved.raw(), start);
        assert_eq!(heap.evacuate_cell(storage).unwrap(), moved);
        assert_eq!(heap.old_ptr, end);
        unsafe {
            let p = heap.ptr_to_raw(moved).cast::<DoubleArrayCell>();
            assert_eq!((*p).header.extra, CAP);
            assert_eq!((*p).len, LEN);
            assert_eq!(*p.add(1).cast::<[u64; CAP as usize]>(), data);
        }
    }

    #[test]
    fn aliased_arrays_keep_spare_capacity_and_trace_every_live_slot() {
        for len in [7, 8, 11, 16, 17] {
            for mixed in [false, true] {
                let mut heap = Heap::new(8 << 20).unwrap();
                let stress = heap.gc_stress;
                heap.gc_stress = false;
                const CAP: u32 = 19;
                let storage = heap.try_alloc_nursery(sv_array_size(CAP)).unwrap();
                let array = heap.try_alloc_nursery(size_of::<ArrayCell>()).unwrap();
                let child = record(&mut heap, [SmallValue::EMPTY; 2], 27);
                let mut data = [SmallValue::from_smi(31).unwrap(); CAP as usize];
                if mixed {
                    data[len as usize - 1] = SmallValue::from_object(child);
                }
                unsafe {
                    let p = heap.ptr_to_raw(storage).cast::<SmallValueArrayCell>();
                    *p = SmallValueArrayCell {
                        header: CellHeader::new(CellKind::SmallValueArray, 0, 0, CAP),
                        len,
                        pad: 0,
                    };
                    *p.add(1).cast::<[SmallValue; CAP as usize]>() = data;
                    *heap.ptr_to_raw(array).cast::<ArrayCell>() = ArrayCell {
                        header: CellHeader::new(CellKind::Array, 0, 0, len),
                        storage,
                        proto: HeapPtr32::NULL,
                        props: HeapPtr32::NULL,
                        shape_id: 1,
                    };
                }
                let mut root = Root(record(&mut heap, [SmallValue::from_object(array); 2], 16));
                heap.gc_stress = stress;
                heap.collect_minor(&mut root).unwrap();
                let [a, b] = slots(&heap, root.0);
                assert_eq!(a, b);
                let storage =
                    unsafe { (*heap.ptr_to_raw(a.as_ptr().unwrap()).cast::<ArrayCell>()).storage };
                let saved = unsafe {
                    *heap
                        .ptr_to_raw(storage)
                        .cast::<SmallValueArrayCell>()
                        .add(1)
                        .cast::<[SmallValue; CAP as usize]>()
                };
                if mixed {
                    let index = len as usize - 1;
                    let moved = saved[index].as_ptr().unwrap();
                    assert_eq!(moved.raw(), storage.raw() + sv_array_size(CAP) as u32);
                    assert_eq!(
                        unsafe { (*heap.ptr_to_raw(moved).cast::<CellHeader>()).extra },
                        27
                    );
                    data[index] = SmallValue::from_object(moved);
                }
                assert_eq!(saved, data);
                heap.collect_major(&mut root).unwrap();
                let [a, b] = slots(&heap, root.0);
                assert_eq!(a, b);
            }
        }
    }

    /// Compare the exact queue contents and order, including tagged aliases,
    /// overlapping copies, empty slots, a weak table and unused storage.
    fn span_queue(use_spans: bool) -> Vec<u8> {
        use crate::cell::{
            BoxedDoubleCell, DoubleArrayCell, StringSliceCell, UpvalCell, double_array_size,
        };
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let empty = SmallValue::EMPTY;
        let child = record(&mut heap, [empty; 2], 12);
        let ignored = record(&mut heap, [empty; 2], 13);
        let alias = SmallValue::from_object(child);
        let untraced = SmallValue::from_object(ignored);
        let text = heap.try_alloc_nursery(string_inline_size(16)).unwrap();
        let slice = heap
            .try_alloc_nursery(size_of::<StringSliceCell>())
            .unwrap();
        let capture = heap.try_alloc_nursery(size_of::<UpvalCell>()).unwrap();
        let data = heap.try_alloc_nursery(sv_array_size(6)).unwrap();
        let weak = heap.try_alloc_nursery(sv_array_size(2)).unwrap();
        let array = heap.try_alloc_nursery(size_of::<ArrayCell>()).unwrap();
        let large = heap.try_alloc_nursery(double_array_size(7)).unwrap();
        let adjacent = record(&mut heap, [empty; 4], 14);
        let number = heap
            .try_alloc_nursery(size_of::<BoxedDoubleCell>())
            .unwrap();
        // SAFETY: each allocation has exactly its initialized size. Initialize
        // all bytes, including the unused storage, before comparing the copies.
        unsafe {
            let s = heap.raw_unchecked(text).cast::<StringInlineCell>();
            *s = StringInlineCell {
                header: CellHeader::new(CellKind::StringInline, 0, 0, 16),
                hash: 0,
                byte_len: 16,
            };
            *s.add(1).cast::<[u8; 16]>() = *b"ordinary strings";
            *heap.raw_unchecked(slice).cast::<StringSliceCell>() = StringSliceCell {
                header: CellHeader::new(CellKind::StringSlice, 0, 0, 3),
                hash: 0,
                byte_offset: 2,
                byte_len: 3,
                parent: text,
            };
            *heap.raw_unchecked(capture).cast::<UpvalCell>() = UpvalCell {
                header: CellHeader::new(CellKind::UpvalCell, 0, 0, 0),
                value: alias,
                pad: 0,
            };
            let values = heap.raw_unchecked(data).cast::<SmallValueArrayCell>();
            *values = SmallValueArrayCell {
                header: CellHeader::new(CellKind::SmallValueArray, 0, 0, 6),
                len: 5,
                pad: u32::MAX,
            };
            *values.add(1).cast::<[SmallValue; 6]>() = [
                alias,
                SmallValue::from_cell(capture),
                SmallValue::from_string(slice),
                empty,
                SmallValue::from_smi((ignored.raw() >> 3) as i32).unwrap(),
                untraced,
            ];
            let weak_slots = heap.raw_unchecked(weak).cast::<SmallValueArrayCell>();
            *weak_slots = SmallValueArrayCell {
                header: CellHeader::new(CellKind::SmallValueArray, FLAG_WEAK_ENTRIES, 0, 2),
                len: 2,
                pad: 0,
            };
            *weak_slots.add(1).cast::<[SmallValue; 2]>() = [untraced, alias];
            *heap.raw_unchecked(array).cast::<ArrayCell>() = ArrayCell {
                header: CellHeader::new(CellKind::Array, 0, 2, 5),
                proto: child,
                storage: data,
                props: child,
                shape_id: ignored.raw(),
            };
            let doubles = heap.raw_unchecked(large).cast::<DoubleArrayCell>();
            *doubles = DoubleArrayCell {
                header: CellHeader::new(CellKind::DoubleArray, 0, 0, 7),
                len: 2,
                pad: 0,
            };
            *doubles.add(1).cast::<[u64; 7]>() =
                [(-0.0f64).to_bits(), 0x7ff8_0000_0000_0001, 0, 1, 2, 3, 4];
            *heap.raw_unchecked(number).cast::<BoxedDoubleCell>() = BoxedDoubleCell {
                header: CellHeader::new(CellKind::BoxedDouble, 0, 0, 0),
                value: -0.0,
            };
            *heap
                .raw_unchecked(adjacent)
                .cast::<ObjectCell>()
                .add(1)
                .cast::<SmallValue>() = SmallValue::from_boxed_double(number);
        }
        let parent = record(
            &mut heap,
            [
                SmallValue::from_object(array),
                SmallValue::from_object(adjacent),
                SmallValue::from_cell(large),
                SmallValue::from_cell(weak),
                SmallValue::from_boxed_double(number),
                SmallValue::from_cell(data),
            ],
            15,
        );
        let mut scan = heap.evacuate_cell(parent).unwrap().raw();
        let mut status = GC_STATUS_OK;
        if use_spans {
            scan = unsafe { heap.scan_spans(scan, &mut status) };
        } else {
            while scan < heap.old_ptr {
                let p = unsafe { heap.cage_base().add(scan as usize) };
                let header = unsafe { *p.cast::<CellHeader>() };
                let bytes = unsafe { cell_byte_size(p) };
                heap.scan_minor_cell(scan, header, &mut Vec::new(), &mut status, None);
                scan += bytes as u32;
            }
        }
        assert_eq!(scan, heap.old_ptr);
        assert_eq!(status, GC_STATUS_OK);
        for src in [
            child, capture, slice, text, data, weak, array, large, adjacent, number,
        ] {
            assert!(unsafe { (*heap.raw_unchecked(src).cast::<CellHeader>()).is_forwarded() });
        }
        assert!(!unsafe { (*heap.raw_unchecked(ignored).cast::<CellHeader>()).is_forwarded() });
        heap.old_space_snapshot().2.to_vec()
    }

    #[test]
    fn spans_preserve_queue_order_and_skip_untraced_slots() {
        assert_eq!(span_queue(true), span_queue(false));
    }

    #[test]
    fn span_failure_publishes_previous_copies_and_preserves_remaining_slots() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let first = record(&mut heap, [SmallValue::EMPTY; 2], 4);
        let second = record(&mut heap, [SmallValue::EMPTY; 2], 5);
        let src = record(&mut heap, [first, second].map(SmallValue::from_object), 6);
        let dst = heap.evacuate_cell(src).unwrap();
        let start = heap.old_ptr;
        let limit = heap.old_limit;
        heap.old_limit = start + object_size(2) as u32;
        let mut status = GC_STATUS_OK;
        assert_eq!(
            unsafe { heap.scan_spans(dst.raw(), &mut status) },
            dst.raw()
        );
        assert_eq!(status, GC_STATUS_OOM);
        assert_eq!(heap.old_ptr, heap.old_limit);
        assert_eq!(slots(&heap, dst).map(|v| v.0), [start, second.raw()]);
        assert!(!unsafe { (*heap.raw_unchecked(second).cast::<CellHeader>()).is_forwarded() });
        heap.old_limit = limit;
        assert_eq!(heap.evacuate_cell(first).unwrap().raw(), start);
    }

    #[test]
    fn spans_stop_before_a_callback_owner() {
        let mut heap = Heap::new(8 << 20).unwrap();
        heap.gc_stress = false;
        let src = heap.try_alloc_nursery(size_of::<NativeFnCell>()).unwrap();
        unsafe {
            *heap.raw_unchecked(src).cast::<NativeFnCell>() = NativeFnCell {
                header: CellHeader::new(CellKind::NativeFn, 0, 0, 1),
                proto: HeapPtr32::NULL,
                bound_cap: 0,
                props: HeapPtr32::NULL,
                name_str: HeapPtr32::NULL,
            };
        }
        let dst = heap.evacuate_cell(src).unwrap();
        let old = heap.old_ptr;
        let mut status = GC_STATUS_OK;
        assert_eq!(
            unsafe { heap.scan_spans(dst.raw(), &mut status) },
            dst.raw()
        );
        assert_eq!((status, heap.old_ptr), (GC_STATUS_OK, old));
    }
}
