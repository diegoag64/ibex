use core::ffi::c_void;
use ibex_vm::abi::IbexAotFn;

const PROT_READ: i32 = 1;
const PROT_WRITE: i32 = 2;
const PROT_EXEC: i32 = 4;

#[cfg(target_os = "linux")]
const MAP_PRIVATE_ANON: i32 = 0x02 | 0x20;
#[cfg(target_os = "macos")]
const MAP_PRIVATE_ANON: i32 = 0x0002 | 0x1000 | 0x0800; // MAP_PRIVATE | MAP_ANON | MAP_JIT

unsafe extern "C" {
    fn mmap(
        addr: *mut c_void,
        len: usize,
        prot: i32,
        flags: i32,
        fd: i32,
        offset: isize,
    ) -> *mut c_void;
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
    #[cfg(target_os = "macos")]
    fn pthread_jit_write_protect_np(enabled: i32);
    #[cfg(target_os = "macos")]
    fn sys_icache_invalidate(start: *mut c_void, len: usize);
}

pub struct ExecSlab {
    pub ptr: *mut u8,
    pub len: usize,
    pub used: usize,
}

// SAFETY: Each `ExecSlab` is owned exclusively by a single single-threaded `Vm`.
unsafe impl Send for ExecSlab {}

impl ExecSlab {
    pub fn alloc_empty(min_cap: usize) -> Result<Self, String> {
        let cap = (min_cap.max(super::SLAB_GRANULARITY) + 4095) & !4095;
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
                MAP_PRIVATE_ANON,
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
        })
    }

    /// Publish `code` into a fresh aligned page range `[start..end]` inside this slab,
    /// keeping strict W^X on every page (never `PROT_WRITE | PROT_EXEC` simultaneously on Linux!).
    /// Unused tail pages remain `PROT_READ | PROT_WRITE`, while each published function's
    /// page(s) transition once `RW -> RX` (`mprotect` only on the newly-written pages,
    /// amortizing `mmap` syscalls across `64 KiB` slabs!).
    pub fn try_publish_pages(&mut self, code: &[u8]) -> Option<IbexAotFn> {
        let need = (code.len().max(1) + 4095) & !4095;
        if self.used.checked_add(need)? > self.len {
            return None;
        }
        let dst = unsafe { self.ptr.add(self.used) };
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
            if mprotect(dst as *mut c_void, need, PROT_READ | PROT_EXEC) != 0 {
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
