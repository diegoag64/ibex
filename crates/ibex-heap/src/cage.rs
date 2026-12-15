//! Contiguous iOS-safe virtual address cage (`cage_base + offset32`) with OS reservations,
//! plus optional 64-bit server hardened 44 GiB (`4 GiB` cage + `40 GiB` inaccessible guard)
//! containment mode (`LLP 0015` `T1b`).
//!
//! @ref LLP 0001#32-ios-safe-heap-cage-and-stop-the-world-generational-gc — iOS-safe sized cage
//! @ref LLP 0015#41-t1b-in-cage-attacker-sandbox-model-primary-host-boundary — 44 GiB server guard cage

use std::ptr::NonNull;

#[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
mod populate;
#[cfg(all(windows, target_arch = "x86_64"))]
mod windows;

/// 44 GiB virtual address reservation (`4 GiB` 32-bit offset space + `40 GiB` inaccessible guard)
/// covering worst-case scaled indexing (`u32 + 16 + u32 * 8` ≈ 36 GiB) on 64-bit servers.
pub const HARDENED_VA_RESERVATION_BYTES: usize = 44 * 1024 * 1024 * 1024;

pub struct Cage {
    base: NonNull<u8>,
    len: usize,
    reserved_va_len: usize,
    hardened_va: bool,
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    skip_hints: std::cell::Cell<u8>,
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    populated_end: std::cell::Cell<u32>,
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    worker: std::cell::RefCell<populate::Worker>,
}

impl Cage {
    pub fn reserve(byte_size: usize) -> Result<Self, &'static str> {
        Self::reserve_with_mode(byte_size, false)
    }

    /// Optionally reserve 44 GiB and leave the suffix beyond the active cage inaccessible (`LLP 0015` `T1b`).
    pub fn reserve_with_mode(byte_size: usize, hardened_va: bool) -> Result<Self, &'static str> {
        let len = byte_size.max(4 * 1024 * 1024);
        let len = len
            .checked_next_multiple_of(4096)
            .ok_or("cage size overflow")?;
        if len > (u32::MAX as usize) {
            return Err("cage exceeds 32-bit offset space");
        }
        #[cfg(unix)]
        {
            if hardened_va {
                if usize::BITS < 64 {
                    return Err("hardened 44 GiB VA cage requires a 64-bit platform");
                }
                #[cfg(target_os = "linux")]
                let extra_flags = libc::MAP_NORESERVE;
                #[cfg(not(target_os = "linux"))]
                let extra_flags = 0;
                // SAFETY: Anonymous PROT_NONE reservation commits zero physical RAM; active
                // `[0..len)` is unlocked to RW while `[len..44 GiB)` traps any OOB cage offset.
                let ptr = unsafe {
                    libc::mmap(
                        core::ptr::null_mut(),
                        HARDENED_VA_RESERVATION_BYTES,
                        libc::PROT_NONE,
                        libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | extra_flags,
                        -1,
                        0,
                    )
                };
                if ptr == libc::MAP_FAILED || ptr.is_null() {
                    return Err("hardened 44 GiB guard mmap reservation failed");
                }
                let rc = unsafe { libc::mprotect(ptr, len, libc::PROT_READ | libc::PROT_WRITE) };
                if rc != 0 {
                    unsafe { libc::munmap(ptr, HARDENED_VA_RESERVATION_BYTES) };
                    return Err("mprotect active cage region failed");
                }
                return Ok(Self {
                    base: NonNull::new(ptr as *mut u8).unwrap(),
                    len,
                    reserved_va_len: HARDENED_VA_RESERVATION_BYTES,
                    hardened_va: true,
                    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
                    skip_hints: Default::default(),
                    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
                    populated_end: Default::default(),
                    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
                    worker: Default::default(),
                });
            }
            // SAFETY: Anonymous private mapping; OS lazily commits physical pages on touch.
            let ptr = unsafe {
                libc::mmap(
                    core::ptr::null_mut(),
                    len,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            };
            if ptr == libc::MAP_FAILED || ptr.is_null() {
                return Err("mmap cage reservation failed");
            }
            Ok(Self {
                base: NonNull::new(ptr as *mut u8).unwrap(),
                len,
                reserved_va_len: len,
                hardened_va: false,
                #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
                skip_hints: Default::default(),
                #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
                populated_end: Default::default(),
                #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
                worker: Default::default(),
            })
        }
        #[cfg(all(windows, target_arch = "x86_64"))]
        {
            windows::reserve(len, hardened_va)
        }
        #[cfg(not(any(unix, all(windows, target_arch = "x86_64"))))]
        {
            if hardened_va {
                return Err("hardened 44 GiB VA cage requires 64-bit Unix or Windows x64");
            }
            let mut v = vec![0u8; len].into_boxed_slice();
            let ptr = v.as_mut_ptr();
            core::mem::forget(v);
            Ok(Self {
                base: NonNull::new(ptr).unwrap(),
                len,
                reserved_va_len: len,
                hardened_va: false,
            })
        }
    }

    #[inline(always)]
    pub fn base_ptr(&self) -> *mut u8 {
        self.base.as_ptr()
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline(always)]
    pub fn reserved_va_len(&self) -> usize {
        self.reserved_va_len
    }

    #[inline(always)]
    pub fn is_hardened_va(&self) -> bool {
        self.hardened_va
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(super) fn release_old(&self, start: u32, end: u32) {
        // Include any pages requested beyond the retired allocation cursor.
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        let end = match self.worker.borrow_mut().finish() {
            Some((origin, until)) if origin == start => end.max(until),
            _ => end,
        };
        self.advise_dontneed(start as usize, (end - start) as usize);
    }

    /// Advise the OS that whole retired pages can be discarded after compaction.
    /// On Darwin (iOS/macOS), `MADV_DONTNEED` does not reduce `ri_phys_footprint`;
    /// `MADV_FREE_REUSABLE` returns pages cleanly to Jetsam/ledger accounting.
    #[cfg(any(unix, all(windows, target_arch = "x86_64")))]
    pub fn advise_dontneed(&self, start_off: usize, len: usize) {
        let page_start = start_off.saturating_add(4095) & !4095;
        let page_end = (start_off.saturating_add(len)) & !4095;
        if page_end > page_start && page_end <= self.len {
            #[cfg(all(windows, target_arch = "x86_64"))]
            windows::discard(self, page_start, page_end - page_start);
            #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
            self.populated_end.set(0);
            #[cfg(target_vendor = "apple")]
            let advice = libc::MADV_FREE_REUSABLE;
            #[cfg(all(unix, not(target_vendor = "apple")))]
            let advice = libc::MADV_DONTNEED;
            #[cfg(unix)]
            // SAFETY: Range is page-aligned and inside our owned anonymous mapping.
            unsafe {
                libc::madvise(
                    self.base.as_ptr().add(page_start) as *mut libc::c_void,
                    page_end - page_start,
                    advice,
                );
            }
        }
    }

    #[cfg(not(any(unix, all(windows, target_arch = "x86_64"))))]
    pub fn advise_dontneed(&self, _start_off: usize, _len: usize) {}
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
impl Cage {
    pub(super) const BATCH: u32 = 128 * 1024;

    /// @ref LLP 0029#3.5 — batch ordinary page faults during sustained promotion.
    #[cold]
    pub(super) fn prefault_batch(&self, next: u32, old_start: u32, limit: u32, left: usize) {
        let start = next & !(Self::BATCH - 1);
        // Keep short heaps and the initial huge-page range demand paged.
        if start < old_start.saturating_add(Self::HUGE_PAGE as u32)
            || left < Self::BATCH as usize
            || start.checked_add(Self::BATCH).is_none_or(|end| end > limit || end as usize > self.len())
        {
            return;
        }
        #[cfg(feature = "jit")]
        if self.batch_covered(start) {
            return;
        }
        #[cfg(feature = "jit")]
        if self.skip_hints.get() == u8::MAX
            && start.saturating_sub(old_start) >= 32 * 1024 * 1024
            && self.request_pages(old_start, start, limit, left)
        {
            return;
        }
        static DELAY: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let delay = DELAY.get_or_init(|| {
            if std::env::var_os("IBEX_GC_NO_EARLY_HINT").is_some() {
                16 * 1024 * 1024
            } else {
                Self::HUGE_PAGE as u32
            }
        });
        let page = self.promotion_page(start, old_start.saturating_add(*delay), limit, left);
        #[cfg(feature = "jit")]
        let page = page.filter(|_| self.hint_due());
        if let Some(page) = page {
            // SAFETY: this full aligned page lies inside the same old space.
            // Hint before the first write. The ordinary batch also works on
            // systems that ignore the hint or cannot supply large pages.
            unsafe {
                libc::madvise(
                    self.base_ptr().add(page).cast(),
                    Self::HUGE_PAGE,
                    libc::MADV_HUGEPAGE,
                );
            }
        }
        // SAFETY: the aligned batch is wholly inside active old space. Populate
        // changes neither protection nor contents. Ignore unsupported advice.
        let _result = unsafe {
            libc::madvise(
                self.base_ptr().add(start as usize).cast(),
                Self::BATCH as usize,
                libc::MADV_POPULATE_WRITE,
            )
        };
        #[cfg(feature = "jit")]
        if _result == 0 && let Some(page) = page {
            self.sample_promotion_page(page);
        }
    }

    // @ref LLP 0029#3.5 — only suppress optional advice. Normal stores
    // still fault in any missing pages, even if a residency sample goes stale.
    #[cfg(feature = "jit")]
    fn sample_promotion_page(&self, page: usize) {
        static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        if !ENABLED.get_or_init(|| std::env::var_os("IBEX_GC_NO_PAGE_BACKOFF").is_none()) {
            return;
        }
        let end = page + Self::HUGE_PAGE;
        let mut status = 0u8;
        // SAFETY: promotion_page checked the full aligned extent. Query one
        // byte on its last 4 KiB page, which needs exactly one result byte.
        let rc = unsafe {
            libc::mincore(self.base_ptr().add(end - 4096).cast(), 1, &mut status)
        };
        if rc == 0 {
            self.record_tail(end as u32, status & 1 != 0);
        }
    }

    #[cfg(feature = "jit")]
    fn record_tail(&self, end: u32, resident: bool) {
        if resident {
            self.populated_end.set(end);
        } else {
            // Retry after 64 eligible pages, even if collections intervened.
            self.skip_hints.set(64);
        }
    }

    // @ref LLP 0029#3.5 — the CLI selected ordinary pages for this cage.
    #[cfg(feature = "jit")]
    pub(super) fn suppress_hints(&self) {
        self.skip_hints.set(u8::MAX);
    }

    #[cfg(feature = "jit")]
    fn hint_due(&self) -> bool {
        let skip = self.skip_hints.get();
        if skip == 0 {
            return true;
        }
        if skip != u8::MAX {
            self.skip_hints.set(skip - 1);
        }
        false
    }

    #[cfg(feature = "jit")]
    fn batch_covered(&self, start: u32) -> bool {
        // A batch straddling the next virtual page must still get its hint.
        let remaining = self.populated_end.get().saturating_sub(start);
        (Self::BATCH..Self::HUGE_PAGE as u32).contains(&remaining)
    }

    const HUGE_PAGE: usize = 2 * 1024 * 1024;

    // @ref LLP 0029#3.5 — only advise the first batch of each large page
    // after sustained promotion. The cage base need only be 4 KiB aligned.
    fn promotion_page(&self, start: u32, first_batch: u32, limit: u32, left: usize) -> Option<usize> {
        if start < first_batch {
            return None;
        }
        let addr = self.base_ptr() as usize + start as usize;
        let delta = addr.wrapping_neg() & (Self::HUGE_PAGE - 1);
        if delta >= Self::BATCH as usize || left < delta + Self::HUGE_PAGE {
            return None;
        }
        let page = start as usize + delta;
        (page + Self::HUGE_PAGE <= self.len.min(limit as usize)).then_some(page)
    }
}

#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
#[test]
fn promotion_page_respects_alignment_budget_and_space_boundaries() {
    let cage = Cage::reserve(64 * 1024 * 1024).unwrap();
    let base = cage.base_ptr() as usize;
    let first = 2 * Cage::HUGE_PAGE;
    let page = (base + first).next_multiple_of(Cage::HUGE_PAGE) - base;
    let start = page as u32 & !(Cage::BATCH - 1);
    let limit = (page + Cage::HUGE_PAGE) as u32;
    let left = (limit - start) as usize;
    assert_eq!(cage.promotion_page(start, first as u32, limit, left), Some(page));
    assert_eq!(cage.promotion_page(start, start, limit, left), Some(page));
    assert_eq!(cage.promotion_page(start, start + 1, limit, left), None);
    assert_eq!(cage.promotion_page(start, 16 * 1024 * 1024, limit, left), None);
    assert_eq!(cage.promotion_page(start, 0, limit - 1, left), None);
    assert_eq!(cage.promotion_page(start, 0, limit, left - 1), None);
    assert_eq!(cage.promotion_page(start + Cage::BATCH, 0, u32::MAX, left), None);
    assert_eq!(cage.promotion_page(start + 64 * 1024 * 1024, 0, u32::MAX, left), None);
}

#[cfg(all(test, feature = "jit", target_os = "linux", target_arch = "x86_64"))]
#[test]
fn promotion_retries_and_only_skips_whole_interior_batches() {
    let cage = Cage::reserve(64 * 1024 * 1024).unwrap();
    let page = Cage::HUGE_PAGE as u32;
    let end = page * 2 + 4096;
    assert!(!cage.batch_covered(0));
    assert!(cage.hint_due());
    cage.record_tail(end, false);
    for _ in 0..64 {
        assert!(!cage.batch_covered(page + Cage::BATCH));
        assert!(!cage.hint_due());
    }
    assert!(cage.hint_due());
    cage.record_tail(end, true);
    assert!(!cage.batch_covered(page));
    assert!(cage.batch_covered(page + Cage::BATCH));
    assert!(cage.batch_covered(page * 2 - Cage::BATCH));
    assert!(!cage.batch_covered(page * 2));
    assert!(!cage.batch_covered(page * 2 + Cage::BATCH));
    assert!(cage.hint_due());
    cage.advise_dontneed(page as usize, page as usize);
    assert!(!cage.batch_covered(page + Cage::BATCH));
    cage.suppress_hints();
    for _ in 0..512 {
        assert!(!cage.hint_due());
    }
}

impl Drop for Cage {
    fn drop(&mut self) {
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        self.worker.get_mut().finish();
        #[cfg(all(windows, target_arch = "x86_64"))]
        windows::release(self);
        #[cfg(unix)]
        unsafe {
            libc::munmap(
                self.base.as_ptr() as *mut libc::c_void,
                self.reserved_va_len,
            );
        }
        #[cfg(not(any(unix, all(windows, target_arch = "x86_64"))))]
        unsafe {
            let slice = core::slice::from_raw_parts_mut(self.base.as_ptr(), self.len);
            drop(Box::from_raw(slice));
        }
    }
}
