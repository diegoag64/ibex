//! Contiguous iOS-safe virtual address cage (`cage_base + offset32`) with OS reservations,
//! plus optional 64-bit server hardened 44 GiB (`4 GiB` cage + `40 GiB` inaccessible guard)
//! containment mode (`LLP 0015` `T1b`).
//!
//! @ref LLP 0001#32-ios-safe-heap-cage-and-stop-the-world-generational-gc — iOS-safe sized cage
//! @ref LLP 0015#41-t1b-in-cage-attacker-sandbox-model-primary-host-boundary — 44 GiB server guard cage

use std::ptr::NonNull;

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

impl Drop for Cage {
    fn drop(&mut self) {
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
