use core::ffi::c_void;
use ibex_vm::abi::IbexAotFn;

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const PROT_EXEC: i32 = 4;

#[cfg(target_os = "linux")]
const MAPPING_FLAGS: Option<i32> = Some(0x02 | 0x20); // MAP_PRIVATE | MAP_ANONYMOUS
#[cfg(target_os = "macos")]
const MAPPING_FLAGS: Option<i32> = Some(0x0002 | 0x1000 | 0x0800); // MAP_PRIVATE | MAP_ANON | MAP_JIT
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
const MAPPING_FLAGS: Option<i32> = None;

unsafe extern "C" {
    fn getpagesize() -> core::ffi::c_int;
    fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: isize,
    ) -> *mut c_void;
    #[cfg(not(target_os = "macos"))]
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    #[cfg(target_os = "macos")]
    fn pthread_jit_write_protect_np(enabled: i32);
    #[cfg(target_os = "macos")]
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
}

pub struct ExecSlab {
    ptr: *mut u8,
    pub len: usize,
    used: usize,
    page_size: usize,
}

// SAFETY: Each `ExecSlab` is owned exclusively by a single single-threaded `Vm`.
unsafe impl Send for ExecSlab {}

fn host_page_size() -> Option<usize> {
    static PAGE_SIZE: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    MAPPING_FLAGS?;
    *PAGE_SIZE.get_or_init(|| {
        // SAFETY: getpagesize takes no arguments and returns a process-wide constant.
        usize::try_from(unsafe { getpagesize() })
            .ok()
            .filter(|&size| size > 0)
    })
}

// @ref LLP 0029#3.3 — each publication owns whole protection pages until retirement
fn page_span(bytes: usize, page_size: usize) -> Option<usize> {
    bytes.max(1).checked_next_multiple_of(page_size)
}

// @ref LLP 0029#3.3 — spread entry points across cache lines without
// changing the pages owned by each image. Sub-line bodies would all
// land on the same last line, so leave those at the page boundary.
fn entry_offset(bytes: usize, span: usize) -> usize {
    const LINE: usize = 64;
    if cfg!(all(target_os = "linux", target_arch = "x86_64"))
        && bytes >= LINE
        && std::env::var_os("IBEX_JIT_NO_ENTRY_OFFSET").is_none()
    {
        (span - bytes) & !(LINE - 1)
    } else {
        0
    }
}

// @ref LLP 0029#3.3 — the replacement must reserve the same executable pages.
#[cfg(target_arch = "x86_64")]
pub(crate) fn same_publication_span(left: usize, right: usize) -> bool {
    host_page_size().is_some_and(|page| {
        page_span(left, page).is_some_and(|span| Some(span) == page_span(right, page))
    })
}

impl ExecSlab {
    pub fn allocation_size(min_cap: usize) -> Option<usize> {
        page_span(min_cap.max(super::SLAB_GRANULARITY), host_page_size()?)
    }

    pub fn alloc_empty(min_cap: usize) -> Result<Self, String> {
        let flags = MAPPING_FLAGS.ok_or("unsupported JIT host")?;
        let page_size = host_page_size().ok_or("invalid host page size")?;
        let cap = Self::allocation_size(min_cap).ok_or("JIT slab size overflow")?;
        let raw = unsafe {
            mmap(
                core::ptr::null_mut(),
                cap,
                #[cfg(target_os = "macos")]
                {
                    PROT_READ | PROT_WRITE | PROT_EXEC
                },
                #[cfg(not(target_os = "macos"))]
                {
                    PROT_READ | PROT_WRITE
                },
                flags,
                -1,
                0,
            )
        };
        if raw == (-1isize) as *mut c_void || raw.is_null() {
            return Err("mmap failed for JIT code slab".into());
        }
        Ok(Self {
            ptr: raw as *mut u8,
            len: cap,
            used: 0,
            page_size,
        })
    }

    /// Publish `code` into a fresh aligned page range `[start..end]` inside this slab,
    /// keeping strict W^X on every page (never `PROT_WRITE | PROT_EXEC` simultaneously on Linux!).
    /// Unused tail pages remain `PROT_READ | PROT_WRITE`, while each published function's
    /// page(s) transition once `RW -> RX` (`mprotect` only on the newly-written pages,
    /// amortizing `mmap` syscalls across `64 KiB` slabs!).
    pub fn try_publish_pages(&mut self, code: &[u8]) -> Option<IbexAotFn> {
        let need = page_span(code.len(), self.page_size)?;
        if self.used.checked_add(need)? > self.len {
            return None;
        }
        let offset = entry_offset(code.len(), need);
        // SAFETY: this fresh page range fits the slab and the offset is
        // bounded by its trailing space. Move code and literals together.
        let start = unsafe { self.ptr.add(self.used) };
        let dst = unsafe { start.add(offset) };
        #[cfg(target_os = "macos")]
        unsafe {
            pthread_jit_write_protect_np(0);
            core::ptr::copy_nonoverlapping(code.as_ptr(), dst, code.len());
            pthread_jit_write_protect_np(1);
            sys_icache_invalidate(dst as *mut c_void, code.len());
        }
        #[cfg(not(target_os = "macos"))]
        unsafe {
            core::ptr::copy_nonoverlapping(code.as_ptr(), dst, code.len());
            if mprotect(start as *mut c_void, need, PROT_READ | PROT_EXEC) != 0 {
                return None;
            }
        }
        self.used += need;
        let fn_ptr: IbexAotFn = unsafe { core::mem::transmute(dst) };
        Some(fn_ptr)
    }
}

impl Drop for ExecSlab {
    fn drop(&mut self) {
        if !self.ptr.is_null() && self.len > 0 {
            unsafe {
                let _ = munmap(self.ptr as *mut c_void, self.len);
            }
            self.ptr = core::ptr::null_mut();
            self.len = 0;
        }
    }
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;

    #[test]
    fn rounds_to_whole_host_pages() {
        for page in [4096, 16384, 65536] {
            assert_eq!(page_span(0, page), Some(page));
            assert_eq!(page_span(page, page), Some(page));
            assert_eq!(page_span(page + 1, page), Some(2 * page));
            assert_eq!(page_span(usize::MAX, page), None);
        }
        let page = host_page_size().unwrap();
        assert_eq!(ExecSlab::allocation_size(usize::MAX), None);
        assert!(ExecSlab::allocation_size(1).unwrap().is_multiple_of(page));
    }

    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn shifted_entries_reach_their_own_literals_across_page_boundaries() {
        let page = host_page_size().unwrap();
        let mut slab = ExecSlab::alloc_empty(12 * page).unwrap();
        let mut published = Vec::new();
        let mut used = 0;
        for len in [63, 64, 65, page - 64, page - 1, page, page + 1, 2 * page] {
            // mov eax, [rip + displacement]; ret. The last four bytes
            // distinguish this image from its neighbors.
            let mut code = vec![0x90; len];
            code[..2].copy_from_slice(&[0x8b, 0x05]);
            code[2..6].copy_from_slice(&((len - 10) as i32).to_le_bytes());
            code[6] = 0xc3;
            code[len - 4..].copy_from_slice(&(len as u32).to_le_bytes());
            let entry = slab.try_publish_pages(&code).unwrap();
            let start = slab.ptr as usize + used;
            used += len.next_multiple_of(page);
            let end = slab.ptr as usize + used;
            assert_eq!(slab.used, used);
            assert!((entry as usize).is_multiple_of(64));
            assert!(start <= entry as usize && entry as usize + len <= end);
            if len < 64 || std::env::var_os("IBEX_JIT_NO_ENTRY_OFFSET").is_some() {
                assert_eq!(entry as usize, start);
            } else {
                assert!(end - (entry as usize + len) < 64);
            }
            published.push((entry, len));
        }
        for (entry, len) in published {
            // SAFETY: the live slab owns these leaf functions, which read
            // no arguments and return their embedded u32 in EAX.
            let read: unsafe extern "C" fn() -> u32 = unsafe { core::mem::transmute(entry) };
            assert_eq!(unsafe { read() }, len as u32);
        }
    }

    #[test]
    fn consecutive_publications_occupy_disjoint_host_pages() {
        let page = host_page_size().unwrap();
        let mut slab = ExecSlab::alloc_empty(2 * page).unwrap();
        let first = slab.try_publish_pages(&[0]).unwrap() as usize;
        let second = slab.try_publish_pages(&[0]).unwrap() as usize;
        assert!(first.is_multiple_of(page));
        assert_eq!(second - first, page);
        assert_eq!(slab.used, 2 * page);
    }
}
