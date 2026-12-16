#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct HeapLayout {
    pub max_heap_bytes: usize,
    pub nursery_start: u32,
    pub nursery_end: u32,
    pub old_a_start: u32,
    pub old_b_start: u32,
    pub old_space_size: u32,
    pub cage_len: usize,
}

impl HeapLayout {
    #[inline]
    pub const fn old_start_for(self, old_in_b: bool) -> u32 {
        if old_in_b {
            self.old_b_start
        } else {
            self.old_a_start
        }
    }
}

#[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
impl super::Heap {
    /// @ref LLP 0029#3.5 — batch ordinary faults on a fragmented host.
    pub fn prefault_base_pages(&self) {
        if self.prefault_range().is_none() {
            return;
        }
        self.cage.suppress_hints();
        self.prefault_old.set(true);
        if !self.gc_stress
            && self.max_heap_bytes >= 16 << 20
            && std::env::var_os("IBEX_GC_NO_NURSERY_PREFAULT").is_none()
        {
            self.next_nursery_batch.set(self.nursery_start + super::Cage::BATCH);
        }
    }

    /// Called with the synchronized allocation cursor. Once the first
    /// nursery has been covered, subsequent collections need no more hints.
    #[inline(always)]
    pub fn prefault_nursery(&mut self) {
        if self.nursery_ptr >= self.next_nursery_batch.get() {
            self.populate_nursery_batch();
        }
    }

    #[cold]
    fn populate_nursery_batch(&mut self) {
        let limit = super::TEMPLATE_END + super::DEFAULT_NURSERY_BYTES;
        self.next_nursery_batch.set(u32::MAX);
        if self.nursery_ptr >= limit || self.prefault_range().is_none() || self.is_poisoned() {
            return;
        }
        let start = self.nursery_ptr.next_multiple_of(4096);
        let end = limit.min(start + 512 * 1024);
        let bytes = (end - start) as usize;
        let advance = (end - self.nursery_ptr) as usize;
        if bytes == 0 || advance > self.max_heap_bytes.saturating_sub(self.charged_bytes()) {
            return;
        }
        // SAFETY: prefault_range checked the full initial nursery in the
        // ordinary mapping. Both ends are page aligned. Advice preserves
        // contents and ordinary stores still work if the kernel declines.
        let rc = unsafe {
            libc::madvise(
                self.cage_base().add(start as usize).cast(),
                bytes,
                libc::MADV_POPULATE_WRITE,
            )
        };
        // @ref LLP 0026.001#2.3 — include even a partially populated batch
        // when releasing retired pages. Never advance the allocation cursor.
        self.nursery_hwm = self.nursery_hwm.max(end);
        if rc == 0 && end < limit {
            self.next_nursery_batch.set(end);
        }
    }

    /// @ref LLP 0029#3.5 — leave the initial nursery and both semispace sizes intact.
    /// The caller must use the same layout for snapshot validation and construction.
    pub fn growable_layout(max_heap_bytes: usize) -> Result<HeapLayout, &'static str> {
        let mut layout = Self::compute_layout(max_heap_bytes)?;
        // Keep the widened nursery within one eighth of the heap cap.
        // The separate old-generation collection target need not be active.
        const WIDE: u32 = 8 * super::DEFAULT_NURSERY_BYTES;
        const EXTRA: u32 = WIDE - super::DEFAULT_NURSERY_BYTES;
        if WIDE <= layout.old_space_size / 8 && layout.cage_len <= (u32::MAX - EXTRA) as usize {
            // Both starts are below cage_len. No page is touched by the reservation.
            layout.old_a_start += EXTRA;
            layout.old_b_start += EXTRA;
            layout.cage_len += EXTRA as usize;
        }
        Ok(layout)
    }

    /// Reserve space for nursery growth on large, non-hardened JIT heaps.
    pub fn new_with_nursery_growth(max_heap_bytes: usize) -> Result<Self, &'static str> {
        Self::new_from_layout(Self::growable_layout(max_heap_bytes)?, false)
    }

    /// @ref LLP 0029#3.5 — sample only completed, almost full minor collections.
    pub(super) fn consider_nursery_growth(&mut self, previous_top: u32, scan_start: u32) {
        if self.nursery_end == self.old_a_start {
            return;
        }
        let used = previous_top - self.nursery_start;
        let promoted = self.old_ptr - scan_start;
        // Empty nurseries are already cheap. Near-total survival and old
        // reservations instead favor small pauses and early pretenuring.
        let moderate = !self.gc_stress
            && self.old_reserved == 0
            && used >= 3 * super::DEFAULT_NURSERY_BYTES / 4
            && promoted > used / 4
            && promoted < 3 * used / 4;
        if moderate && self.moderate_survival {
            self.nursery_end = self.old_a_start;
        }
        self.moderate_survival = moderate;
    }

    pub(super) fn reset_growth_after_compaction(&mut self) {
        self.nursery_end = self.old_a_start.min(self.nursery_start + super::DEFAULT_NURSERY_BYTES);
        self.moderate_survival = false;
        self.old_reserved = 0;
        if self.old_gc_target != 0 {
            self.enable_old_growth_gc();
        }
    }
}

#[cfg(all(test, feature = "jit", target_os = "linux", target_arch = "x86_64"))]
mod tests {
    use super::super::{Cage, Heap};

    #[test]
    fn nursery_batches_follow_the_cursor_without_allocating() {
        let mut heap = Heap::new_with_nursery_growth(512 << 20).unwrap();
        heap.gc_stress = false;
        let first = heap.nursery_start + Cage::BATCH;
        heap.prefault_base_pages();
        if std::env::var_os("IBEX_GC_NO_NURSERY_PREFAULT").is_some() {
            assert_eq!(heap.next_nursery_batch.get(), u32::MAX);
            return;
        }
        assert_eq!(heap.next_nursery_batch.get(), first);
        heap.try_alloc_nursery(Cage::BATCH as usize - 8).unwrap();
        heap.prefault_nursery();
        assert_eq!(heap.nursery_hwm, heap.nursery_start);
        heap.try_alloc_nursery(24).unwrap();
        let charged = heap.charged_bytes();
        heap.prefault_nursery();
        let end = first + 4096 + 512 * 1024;
        assert_eq!(heap.nursery_hwm, end);
        assert_eq!(heap.nursery_ptr, first + 16);
        assert_eq!(heap.charged_bytes(), charged);
        // Unsupported advice disables further requests. Exercise the
        // final partial batch on either kind of kernel.
        assert!([end, u32::MAX].contains(&heap.next_nursery_batch.get()));
        heap.next_nursery_batch.set(end);
        heap.prefault_nursery();
        assert_eq!(heap.nursery_hwm, end);
        heap.nursery_ptr = heap.nursery_end - 8192;
        heap.prefault_nursery();
        assert_eq!(heap.nursery_hwm, heap.nursery_end);
        assert!(heap.nursery_end < heap.old_a_start);
        assert_eq!(heap.next_nursery_batch.get(), u32::MAX);
    }

    #[test]
    fn nursery_hints_require_opt_in_and_room_for_the_entire_batch() {
        let heap = Heap::new(8 << 20).unwrap();
        heap.prefault_base_pages();
        assert_eq!(heap.next_nursery_batch.get(), u32::MAX);
        let mut heap = Heap::new(64 << 20).unwrap();
        assert_eq!(heap.next_nursery_batch.get(), u32::MAX);
        heap.gc_stress = true;
        heap.prefault_base_pages();
        assert_eq!(heap.next_nursery_batch.get(), u32::MAX);
        heap.gc_stress = false;
        heap.prefault_base_pages();
        heap.nursery_ptr += Cage::BATCH + 8;
        // The batch alone fits, but the gap to the next page also counts.
        heap.max_heap_bytes = heap.charged_bytes() + 512 * 1024;
        heap.prefault_nursery();
        assert_eq!(heap.nursery_hwm, heap.nursery_start);
        assert_eq!(heap.next_nursery_batch.get(), u32::MAX);
    }
}
