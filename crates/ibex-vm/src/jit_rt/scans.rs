//! @ref LLP 0032.003#2.3 — helper signatures for iteration and string scans.
use crate::abi::VmState;

unsafe extern "C" {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(super) fn ibex_jit_record_compare(
        vm: *mut VmState,
        fp: *mut crate::abi::CallFrame,
        layout: u64,
        extra: u64,
    ) -> u32;
    pub(super) fn ibex_try_iter_open_fast(
        vm: *mut VmState,
        cage: *mut u8,
        src: u64,
        out_iter: *mut u64,
    ) -> i32;
    pub(super) fn ibex_try_iter_close_fast(vm: *const VmState, cage: *const u8, iter: u64) -> i32;
    pub(super) fn ibex_jit_filter_keys(
        vm: *mut VmState,
        regs: *mut u64,
        inputs: u64,
        outputs: u64,
    ) -> i32;
    pub(super) fn ibex_jit_compare_prefix(vm: *mut VmState, regs: *mut u64, args: u64) -> i32;
    pub(super) fn ibex_jit_coll_lookup(
        vm: *mut VmState,
        cage: *mut u8,
        recv: u64,
        args: *const u64,
        bid_argc: u32,
        out: *mut u64,
    ) -> i32;
    pub(super) fn ibex_jit_append_strings(
        vm: *mut VmState,
        cage: *mut u8,
        acc: u64,
        slots: *const u32,
        out: *mut u64,
        count: u32,
    ) -> u32;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(super) fn ibex_jit_append_method(
        vm: *mut VmState,
        fp: *mut crate::abi::CallFrame,
        layout: u64,
        target: u64,
        result: u64,
        postfix: u32,
    ) -> u32;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(super) fn ibex_jit_nullish_scan(
        vm: *mut VmState,
        regs: *mut u64,
        layout: u64,
        guards: u64,
        writes: u64,
    ) -> u32;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    pub(super) fn ibex_jit_rest_index(
        vm: *mut VmState,
        fp: *mut crate::abi::CallFrame,
        out: *mut u64,
        ids: u64,
        slots: u32,
    ) -> i32;
}
