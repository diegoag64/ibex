//! @ref LLP 0032.003#2.3 — predict retention of closed record batches.
//! A prediction only permits trying the ordinary, cap-checked old allocator.

#[derive(Default)]
pub(crate) struct BatchSample {
    minor: u64,
    major: u64,
    baseline: usize,
    remaining: usize,
    renewals: u8,
}

impl BatchSample {
    pub(super) fn allow(&mut self, heap: &ibex_heap::Heap, total: usize) -> bool {
        let capacity = (heap.nursery_end - heap.nursery_start) as usize;
        let used = heap.charged_bytes();
        // Keep the entire inline nursery allowance valid across the old
        // reservation, with another nursery's worth of room before a major.
        if heap.max_heap_bytes.saturating_sub(used) < 2 * capacity + total {
            *self = Self::default();
            return false;
        }
        if self.remaining < total {
            let stats = heap.stats();
            let retained = used - (heap.nursery_ptr - heap.nursery_start) as usize;
            let quota = (32 * capacity).min(heap.max_heap_bytes / 8);
            self.refill(
                stats.minor_gc_count,
                stats.major_gc_count,
                retained,
                capacity,
                quota,
            );
            if self.remaining < total {
                return false;
            }
        }
        self.remaining -= total;
        true
    }

    fn refill(&mut self, minor: u64, major: u64, retained: usize, capacity: usize, quota: usize) {
        self.remaining = 0;
        if self.renewals == 0 && self.baseline != 0 && minor == self.minor {
            return;
        }
        let elapsed = minor.saturating_sub(self.minor);
        let growth = retained.saturating_sub(self.baseline);
        let renew = self.renewals != 0;
        let qualifies = if renew {
            // Require multiple intervening collections and growth beyond
            // this module's full allowance, even if it left a few bytes.
            major == self.major && elapsed >= 2 && growth >= capacity / 4
        } else {
            self.baseline != 0 && elapsed == 1 && growth >= capacity * 3 / 4
        };
        self.minor = minor;
        self.major = major;
        if !qualifies {
            self.baseline = retained.max(1);
            self.renewals = 0;
            return;
        }

        // Other modules, external storage and auxiliary charges also count.
        // Return to nursery sampling after at most four bounded grants.
        if renew {
            self.renewals -= 1;
        } else if quota >= 16 * capacity && std::env::var_os("IBEX_JIT_NO_BATCH_RENEWAL").is_none()
        {
            self.renewals = 3;
        }
        self.baseline = if self.renewals == 0 {
            0
        } else {
            retained + quota
        };
        self.remaining = quota;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPACITY: usize = 4 << 20;
    const QUOTA: usize = 16 * CAPACITY;
    const START: usize = 8 << 20;

    fn admitted() -> BatchSample {
        let mut sample = BatchSample::default();
        sample.refill(0, 0, START - 3 * CAPACITY / 4, CAPACITY, QUOTA);
        assert_eq!(sample.remaining, 0);
        sample.refill(1, 0, START, CAPACITY, QUOTA);
        assert_eq!(sample.remaining, QUOTA);
        let disabled = std::env::var_os("IBEX_JIT_NO_BATCH_RENEWAL").is_some();
        assert_eq!(sample.renewals, if disabled { 0 } else { 3 });
        sample
    }

    #[test]
    fn renewal_requires_two_minors_and_growth_beyond_the_entire_grant() {
        let required = START + QUOTA + CAPACITY / 4;
        for (minor, major, retained) in [(2, 0, required), (3, 0, required - 1), (3, 1, required)] {
            let mut sample = admitted();
            sample.refill(minor, major, retained, CAPACITY, QUOTA);
            assert_eq!(sample.remaining, 0);
            assert_eq!(sample.renewals, 0);
            // More charges in this minor cannot replace a fresh nursery sample.
            sample.refill(minor, major, retained + CAPACITY, CAPACITY, QUOTA);
            assert_eq!(sample.remaining, 0);
            sample.refill(minor + 1, major, retained + CAPACITY, CAPACITY, QUOTA);
            assert_eq!(sample.remaining, QUOTA);
        }
    }

    #[test]
    fn sustained_growth_still_returns_to_nursery_sampling() {
        let mut sample = admitted();
        let rounds = sample.renewals;
        for i in 1..=rounds + 1 {
            let retained = START + usize::from(i) * (QUOTA + CAPACITY / 4);
            sample.refill(1 + u64::from(i) * 2, 0, retained, CAPACITY, QUOTA);
            assert_eq!(sample.remaining, if i <= rounds { QUOTA } else { 0 });
        }
    }

    #[test]
    fn small_grants_do_not_renew_and_headroom_loss_cancels_the_grant() {
        let mut sample = BatchSample::default();
        sample.refill(0, 0, START, CAPACITY, QUOTA - 1);
        sample.refill(1, 0, START + CAPACITY, CAPACITY, QUOTA - 1);
        assert_eq!(sample.remaining, QUOTA - 1);
        assert_eq!(sample.renewals, 0);

        let heap = ibex_heap::Heap::new(32 << 20).unwrap();
        let reserve = 2 * (heap.nursery_end - heap.nursery_start) as usize;
        let fits = heap.max_heap_bytes - heap.charged_bytes() - reserve;
        let mut sample = admitted();
        assert!(sample.allow(&heap, fits));
        assert_eq!(sample.remaining, QUOTA - fits);
        assert!(!sample.allow(&heap, fits + 1));
        assert_eq!(sample.remaining, 0);
        assert_eq!(sample.renewals, 0);
        assert_eq!(sample.baseline, 0);
    }
}
