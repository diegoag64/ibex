use super::{Cage, HARDENED_VA_RESERVATION_BYTES};
use std::ptr::{NonNull, null};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, MEM_RESET, PAGE_NOACCESS, PAGE_READWRITE, VirtualAlloc,
    VirtualFree,
};

pub(super) fn reserve(len: usize, hardened_va: bool) -> Result<Cage, &'static str> {
    let reserved = if hardened_va {
        HARDENED_VA_RESERVATION_BYTES
    } else {
        len
    };
    reserve_with(len, reserved, hardened_va, |base| {
        // SAFETY: Only the active prefix of this reservation becomes accessible.
        unsafe { !VirtualAlloc(base.cast(), len, MEM_COMMIT, PAGE_READWRITE).is_null() }
    })
}

fn reserve_with(
    len: usize,
    reserved_va_len: usize,
    hardened_va: bool,
    commit: impl FnOnce(*mut u8) -> bool,
) -> Result<Cage, &'static str> {
    // SAFETY: Windows chooses a free, allocation-granularity aligned range.
    let ptr = unsafe { VirtualAlloc(null(), reserved_va_len, MEM_RESERVE, PAGE_NOACCESS) };
    let base = NonNull::new(ptr.cast()).ok_or("VirtualAlloc cage reservation failed")?;
    // Take ownership before committing so Drop releases the reservation on failure.
    let cage = Cage {
        base,
        len,
        reserved_va_len,
        hardened_va,
    };
    if !commit(cage.base_ptr()) {
        return Err("VirtualAlloc active cage commit failed");
    }
    Ok(cage)
}

pub(super) fn discard(cage: &Cage, start: usize, len: usize) {
    // SAFETY: The caller rounds inward to whole retired pages inside the committed prefix.
    // MEM_RESET is advisory. Reuse must tolerate old contents and unchanged commit charge.
    unsafe {
        VirtualAlloc(
            cage.base_ptr().add(start).cast(),
            len,
            MEM_RESET,
            PAGE_NOACCESS,
        );
    }
}

pub(super) fn release(cage: &Cage) {
    // SAFETY: Drop owns the original reservation. MEM_RELEASE requires its base and zero size.
    unsafe { VirtualFree(cage.base_ptr().cast(), 0, MEM_RELEASE) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::Memory::{MEM_FREE, MEMORY_BASIC_INFORMATION, VirtualQuery};

    fn region(ptr: *mut u8) -> MEMORY_BASIC_INFORMATION {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        let size = size_of_val(&info);
        // SAFETY: VirtualQuery inspects the address without dereferencing it.
        assert_eq!(unsafe { VirtualQuery(ptr.cast(), &mut info, size) }, size);
        info
    }

    #[test]
    fn reservation_and_commit_fail_closed() {
        assert!(Cage::reserve(usize::MAX).is_err());
        assert!(reserve_with(4096, usize::MAX, true, |_| panic!("unexpected commit")).is_err());
        let mut address = None;
        let result = reserve_with(4096, HARDENED_VA_RESERVATION_BYTES, true, |base| {
            address = Some(base.wrapping_add(HARDENED_VA_RESERVATION_BYTES - 1));
            false
        });
        assert!(result.is_err());
        assert_eq!(region(address.unwrap()).State, MEM_FREE);
    }

    #[test]
    fn only_the_active_prefix_is_committed() {
        for hardened in [false, true] {
            let cage = Cage::reserve_with_mode(4 * 1024 * 1024 + 1, hardened).unwrap();
            let base = cage.base_ptr();
            let active = region(base);
            assert_eq!(active.State, MEM_COMMIT);
            assert_eq!(active.Protect, PAGE_READWRITE);
            assert_eq!(active.RegionSize, cage.len());
            if hardened {
                let guard = region(base.wrapping_add(cage.len()));
                assert_eq!(guard.AllocationBase, base.cast());
                assert_eq!(guard.State, MEM_RESERVE);
                assert_eq!(guard.RegionSize, HARDENED_VA_RESERVATION_BYTES - cage.len());
            } else {
                assert_eq!(cage.reserved_va_len(), cage.len());
            }
            let last = base.wrapping_add(cage.reserved_va_len() - 1);
            drop(cage);
            assert_eq!(region(last).State, MEM_FREE);
        }
    }
}
