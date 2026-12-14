//! Lazy per-region live-cell start bitmap for O(1) amortized `Heap::validate_live_cell_with_nursery`.
//!
//! Tracks exact 8-byte-aligned live-cell start offsets for the active template, nursery, and old
//! semi-space using 1 bit per 8-byte word (1/64 of walked bytes), allocated lazily on first
//! inspection and reused across GC cycles without adding work to Rust/C/AOT bump allocations.

use crate::cell::checked_cell_byte_size;

/// Cap retained bitmap capacity on full heap/template resets to 512 KiB (covers 32 MiB of cells).
const MAX_RETAINED_WORDS: usize = 65_536;

#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ActiveRegion {
    Template,
    Nursery,
    Old,
}

#[derive(Debug)]
struct RegionIndex {
    /// Start offset of the active region currently indexed in `bits`.
    region_start: u32,
    /// Exclusive byte offset up to which live cells have been verified and marked in `bits`.
    walked_end: u32,
    /// 1 bit per 8-byte word relative to `region_start`; bit `(off - region_start) >> 3` is set
    /// iff `off` is a proven cell start boundary in `[region_start, walked_end)`.
    bits: Vec<u64>,
    /// Number of leading words in `bits` that may hold non-zero bits so resets stay O(dirty).
    dirty_words: usize,
    /// Test-only counter of cells walked during frontier extension (asserts exact O(1) hits).
    #[cfg(test)]
    walk_steps: u64,
}

impl RegionIndex {
    const fn new(region_start: u32) -> Self {
        Self {
            region_start,
            walked_end: region_start,
            bits: Vec::new(),
            dirty_words: 0,
            #[cfg(test)]
            walk_steps: 0,
        }
    }

    fn reset(&mut self, region_start: u32) {
        if self.dirty_words > 0 {
            let n = self.dirty_words.min(self.bits.len());
            self.bits[..n].fill(0);
            self.dirty_words = 0;
        }
        self.region_start = region_start;
        self.walked_end = region_start;
    }

    fn reset_and_trim(&mut self, region_start: u32) {
        self.reset(region_start);
        if self.bits.capacity() > MAX_RETAINED_WORDS {
            self.bits.truncate(MAX_RETAINED_WORDS);
            self.bits.shrink_to(MAX_RETAINED_WORDS);
        }
    }

    #[inline]
    fn set_bit(&mut self, off: u32) -> bool {
        let bit_idx = ((off - self.region_start) >> 3) as usize;
        let word_idx = bit_idx >> 6;
        let mask = 1u64 << (bit_idx & 63);
        if word_idx >= self.bits.len() {
            let new_len = word_idx + 1;
            if self.bits.try_reserve(new_len - self.bits.len()).is_err() {
                return false;
            }
            self.bits.resize(new_len, 0);
        }
        self.bits[word_idx] |= mask;
        if word_idx + 1 > self.dirty_words {
            self.dirty_words = word_idx + 1;
        }
        true
    }

    #[inline]
    fn has_bit(&self, off: u32) -> bool {
        let bit_idx = ((off - self.region_start) >> 3) as usize;
        let word_idx = bit_idx >> 6;
        let mask = 1u64 << (bit_idx & 63);
        self.bits.get(word_idx).is_some_and(|w| (w & mask) != 0)
    }

    /// Validate that `off` is an exact live-cell start boundary in `[region_start, region_end)`.
    ///
    /// # Safety
    /// `base` must point to a readable cage slice covering `[region_start, region_end)`, and
    /// `region_start`, `region_end`, and `off` must be 8-byte aligned with
    /// `region_start <= off < region_end`.
    unsafe fn validate_offset(
        &mut self,
        base: *const u8,
        region_start: u32,
        region_end: u32,
        off: u32,
    ) -> Option<(*const u8, usize)> {
        if self.region_start != region_start || region_end < self.walked_end {
            self.reset(region_start);
        }
        // Incrementally extend the verified frontier until it passes `off`. Every allocated cell
        // in the region is walked at most once between GC/reset cycles, keeping validation O(1)
        // amortized while rejecting forged interior headers and corrupt/truncated predecessors.
        let mut cur = self.walked_end;
        let mut just_matched: Option<(*const u8, usize)> = None;
        while cur <= off && cur < region_end {
            #[cfg(test)]
            {
                self.walk_steps += 1;
            }
            let rem = (region_end - cur) as usize;
            let p = unsafe { base.add(cur as usize) };
            let step = unsafe { checked_cell_byte_size(p, rem) }?;
            let step_u32 = u32::try_from(step).ok()?;
            let next = cur.checked_add(step_u32)?;
            if !self.set_bit(cur) {
                return None;
            }
            self.walked_end = next;
            if cur == off {
                just_matched = Some((p, step));
                break;
            }
            cur = next;
        }
        if let Some(hit) = just_matched {
            return Some(hit);
        }
        if off >= self.walked_end || !self.has_bit(off) {
            return None;
        }
        // Always re-verify the matched cell header in O(1) so in-place header corruption or
        // forwarding bits written after indexing cannot slip through.
        let rem = (region_end - off) as usize;
        let p = unsafe { base.add(off as usize) };
        let step = unsafe { checked_cell_byte_size(p, rem) }?;
        Some((p, step))
    }
}

#[derive(Debug)]
pub(crate) struct LiveCellIndex {
    template: RegionIndex,
    nursery: RegionIndex,
    old: RegionIndex,
}

impl LiveCellIndex {
    pub(crate) const fn new(nursery_start: u32, old_start: u32) -> Self {
        Self {
            template: RegionIndex::new(8),
            nursery: RegionIndex::new(nursery_start),
            old: RegionIndex::new(old_start),
        }
    }

    pub(crate) fn reset_nursery(&mut self, nursery_start: u32) {
        self.nursery.reset(nursery_start);
    }

    pub(crate) fn reset_nursery_and_old(&mut self, nursery_start: u32, old_start: u32) {
        self.nursery.reset(nursery_start);
        self.old.reset(old_start);
    }

    pub(crate) fn reset_all(&mut self, nursery_start: u32, old_start: u32) {
        self.template.reset_and_trim(8);
        self.nursery.reset_and_trim(nursery_start);
        self.old.reset_and_trim(old_start);
    }

    /// Validate that `off` starts a live cell inside one of the three active heap regions.
    ///
    /// Synchronizes region watermarks before range dispatch so an out-of-range lookup observed
    /// after a nursery rewind still clears stale bits immediately.
    ///
    /// # Safety
    /// `base` must point to a readable cage covering `[8, template_end)`,
    /// `[nursery_start, nursery_end)`, and `[old_start, old_end)`, and all offsets must be
    /// 8-byte aligned.
    #[allow(clippy::too_many_arguments)]
    pub(crate) unsafe fn validate_in_regions(
        &mut self,
        base: *const u8,
        template_end: u32,
        nursery_start: u32,
        nursery_end: u32,
        old_start: u32,
        old_end: u32,
        off: u32,
    ) -> Option<(*const u8, usize)> {
        if template_end < self.template.walked_end {
            self.template.reset(8);
        }
        if self.nursery.region_start != nursery_start || nursery_end < self.nursery.walked_end {
            self.nursery.reset(nursery_start);
        }
        if self.old.region_start != old_start || old_end < self.old.walked_end {
            self.old.reset(old_start);
        }
        if off >= 8 && off < template_end {
            unsafe { self.template.validate_offset(base, 8, template_end, off) }
        } else if off >= nursery_start && off < nursery_end {
            unsafe { self.nursery.validate_offset(base, nursery_start, nursery_end, off) }
        } else if off >= old_start && off < old_end {
            unsafe { self.old.validate_offset(base, old_start, old_end, off) }
        } else {
            None
        }
    }

    #[cfg(test)]
    pub(crate) fn walk_steps(&self, region: ActiveRegion) -> u64 {
        match region {
            ActiveRegion::Template => self.template.walk_steps,
            ActiveRegion::Nursery => self.nursery.walk_steps,
            ActiveRegion::Old => self.old.walk_steps,
        }
    }
}
