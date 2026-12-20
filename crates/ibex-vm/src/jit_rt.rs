//! Runtime VM hooks for `crates/ibex-ssa` (shared between Arm A AOT `.o` and Arm B opt-in JIT).
//!
//! Separated into its own module to keep `vm.rs`, `aot_rt.rs`, and `dispatch_abi.h` cleanly under
//! the 1,500-line cap while keeping every `--features jit` runtime hook `0 B` in default/iOS builds.
//!
//! @ref LLP 0029#31-dedicated-vm-owned-jit_root_stack-never-extending-fp-regsbc_num_regs — dedicated GC-traced jit_root_stack
//! @ref LLP 0029#32-explicit-deopt-trampoline-osr-entry-leaf-entry-fuel--jit_depth-fallback — explicit deopt trampoline

use crate::abi::{
    CallFrame, DISPATCH_BUDGET, DISPATCH_OK, DISPATCH_OOM, DISPATCH_THROW, DISPATCH_VERIFY_ERR, VmState,
};
#[cfg(feature = "jit")]
use crate::abi::IbexAotFn;
use crate::vm::Vm;
use ibex_value::Value;

// @ref LLP 0032.002#2.4 — entry markers match dispatch_direct.h.
#[cfg(feature = "jit")]
pub const READ_PROBE: u8 = 6;
#[cfg(feature = "jit")]
pub const PRIMITIVE_WRITER: u8 = 15;

/// @ref LLP 0032.002#2.4 — prove an intrinsic method at compilation.
/// The caller must still check the receiver for shadows and prototype changes.
#[cfg(feature = "jit")]
pub fn fixed_intrinsic_slot(
    vm: &Vm,
    module: u32,
    atom: u16,
    bid: crate::builtin_ids::BuiltinId,
    shape: u32,
    slot: u16,
) -> bool {
    use crate::builtin_ids::BuiltinId;
    use crate::shape::{PROP_ACCESSOR, PROP_CONFIGURABLE, PROP_WRITABLE};
    use ibex_heap::{CellHeader, CellKind};

    // A template reset can rewind even frozen objects while retaining loop code.
    // Avoid publishing this assumption in a VM with a prior checkpoint.
    if vm.last_template_id != 0 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
        return false;
    }
    let holder = match bid {
        BuiltinId::ArrayPop => vm.state.array_proto,
        BuiltinId::ArrayIsArray => {
            let ctor = vm.roots.intrinsics.array_ctor;
            if ctor.is_null() || !vm.locked_down {
                return false;
            }
            // SAFETY: this live intrinsic root is the native Array constructor.
            let array = unsafe { &*vm.heap.ptr_to_raw(ctor).cast::<ibex_heap::NativeFnCell>() };
            if array.header.kind() != Some(CellKind::NativeFn) || !array.header.is_frozen_cell() {
                return false;
            }
            array.props
        }
        BuiltinId::FunctionCall | BuiltinId::FunctionApply => vm.state.function_proto,
        _ => return false,
    };
    let Some(&key) = vm.modules.get(module as usize)
        .and_then(|m| m.mod_str_atoms.get(atom as usize)) else {
        return false;
    };
    if holder.is_null() || key == u32::MAX {
        return false;
    }
    // SAFETY: this holder is a live intrinsic root. Check its inline capacity
    // and the actual bytecode key before accepting the cached slot.
    let hdr = unsafe { &*vm.heap.ptr_to_raw(holder).cast::<CellHeader>() };
    if hdr.kind() != Some(CellKind::Object) || hdr.extra != shape || slot >= hdr.aux()
        || !hdr.is_frozen_cell() || !hdr.has_immutable_proto()
    {
        return false;
    }
    let Some(desc) = vm.shapes.lookup(shape, key) else {
        return false;
    };
    if desc.slot != u32::from(slot)
        || desc.attrs & (PROP_ACCESSOR | PROP_CONFIGURABLE | PROP_WRITABLE) != 0
    {
        return false;
    }
    let value = crate::object::read_own_slot(vm, holder, desc.slot);
    crate::collections::collections_builtins::is_intrinsic_native(vm, value, bid)
}

/// Dedicated GC-traced temporary root stack length for SSA/JIT compiled frames (`8,192` slots = 64 KiB, demand-zeroed).
pub const DEFAULT_JIT_ROOT_STACK_LEN: usize = 8_192;

/// Number of C/Rust runtime helper slots exposed in `VmState::jit_helpers` (`LLP 0029` §4, `LLP 0032.000`–`.002`).
pub const JIT_HELPER_COUNT: usize = 60
    + 9 * cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64")) as usize
    + 16 * cfg!(feature = "jit") as usize
    + 2 * cfg!(all(unix, feature = "jit", target_arch = "aarch64")) as usize
    + 4 * cfg!(all(unix, feature = "jit", target_arch = "x86_64")) as usize;

/// Shared x86-64 stubs in `VmState::jit_stubs` (LLP 0032.001 §2.3, AOT and JIT).
pub const JIT_STUB_COUNT: usize = 13;

/// Fixed indices into `VmState::jit_stubs` (`*const *const core::ffi::c_void`).
#[repr(usize)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum JitStubId {
    UnpackSv = 0,
    PackSv = 1,
    StrictEq = 2,
    StoreCell = 3,
    GetById = 4,
    PutById = 5,
    GetByVal = 6,
    PutByVal = 7,
    /// Shared cold `GetById` / `GetGlobalById` / `CallProp` slow wrapper (`CompactGetById` -> `CompactGetIdSlow` / `SlowGetGlobalById`).
    GetByIdSlow = 8,
    /// Cold `CompactPutById` probe. A miss returns to dispatch at the original write.
    PutByIdSlow = 9,
    /// Shared cold `GetByVal` slow wrapper (`CompactGetByVal` -> `SlowGetByVal`).
    GetByValSlow = 10,
    /// Shared cold `PutByVal` slow wrapper (`CompactPutByVal` -> `SlowPutByVal`).
    PutByValSlow = 11,
    /// Shared cold `Call` slow wrapper (`CompactCallRegNoleaf` / `CompactCallNoleaf` for `argc <= 8`).
    CallSlow = 12,
}

/// Fixed indices into `VmState::jit_helpers` (`*const *const core::ffi::c_void`) so generated
/// position-independent machine code (both Arm A `.o` and Arm B JIT) never bakes raw addresses.
#[repr(usize)]
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum JitHelperId {
    DeoptToInterp = 0,
    SlowBudget = 1,
    SlowThrow = 2,
    SlowStackOverflow = 3,
    SlowWriteBarrier = 4,
    SlowBoxDouble = 5,
    SlowAdd = 6,
    SlowNumBinop = 7,
    SlowNumUnop = 8,
    SlowToNumber = 9,
    SlowToBool = 10,
    SlowStrictEq = 11,
    SlowAbstractEq = 12,
    SlowLt = 13,
    SlowLe = 14,
    SlowGt = 15,
    SlowGe = 16,
    SlowTypeof = 17,
    SlowInstanceof = 18,
    SlowIn = 19,
    SlowLoadStr = 20,
    SlowGetLength = 21,
    SlowGetById = 22,
    SlowGetGlobalById = 23,
    SlowPutById = 24,
    SlowGetByVal = 25,
    SlowPutByVal = 26,
    SlowNewObject = 27,
    SlowNewObjectBuf = 28,
    SlowNewArray = 29,
    SlowNewArrayBuf = 30,
    SlowArrayPush = 31,
    SlowNewClosure = 32,
    SlowNewClosure1 = 33,
    SlowNewCell = 34,
    SlowStoreCell = 35,
    SlowCallNative = 36,
    SlowConstruct = 37,
    SlowCallBuiltin = 38,
    SlowVerifyFn = 39,
    CompactGetById = 40,
    CompactPutById = 41,
    CompactGetByVal = 42,
    CompactPutByVal = 43,
    CompactCallRegNoleaf = 44,
    CompactCallNoleaf = 45,
    CompactConstruct = 46,
    TryCallNativeFast = 47,
    SlowPutOwnSlot = 48,
    TryAddStrFast = 49,
    ThrowToInterp = 50,
    JitIterOpen = 51,
    JitIterNext = 52,
    JitIterClose = 53,
    SlowDefineOwn = 54,
    CompactGetIdSlow = 55,
    EnterInterpPrepared = 56,
    HandleExit = 57,
    // @ref LLP 0032.003#2.3 — only the raw path may advance a native loop iterator
    TryIterNextRaw = 58,
    // @ref LLP 0032.002#2.4 — retain allocation order for forwarded rest arguments
    TryNewRestArray = 59,
    #[cfg(feature = "jit")]
    DeoptWithReason = 60,
    #[cfg(feature = "jit")]
    TryIterOpen = 61,
    #[cfg(feature = "jit")]
    TryIterClose = 62,
    #[cfg(feature = "jit")]
    FilterKeys = 63,
    #[cfg(feature = "jit")]
    ComparePrefix = 64,
    #[cfg(feature = "jit")]
    TryCollLookup = 65,
    #[cfg(feature = "jit")]
    AppendStrings = 66,
    #[cfg(feature = "jit")]
    TryAwait = 67,
    #[cfg(feature = "jit")]
    TryResolve = 68,
    #[cfg(feature = "jit")]
    TryCreateDataProperty = 69,
    #[cfg(feature = "jit")]
    ConcatStrings = 70,
    #[cfg(feature = "jit")]
    RegExpScan = 71,
    #[cfg(feature = "jit")]
    TryInstanceof = 72,
    // @ref LLP 0032.002#2.1 — probe a verified factory before initializing the frame.
    #[cfg(feature = "jit")]
    InitFactory = 73,
    #[cfg(feature = "jit")]
    TryOldBatch = 74,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    PositivePower = 75,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    ParentRun = 76,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    ParentEntry = 77,
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    PaidContinue = 78,
    // @ref LLP 0032.001#2.3 — the target-specific suffix starts after TryOldBatch.
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    TryStoreSlot = 75,
    // @ref LLP 0032.003#2.3 — append after the target-specific helpers.
    #[cfg(feature = "jit")]
    StringFold,
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    TryInlineCharge,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    RecordTree,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    CompactPair,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    TryObjectTemplate,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    AppendMethod,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    NullishScan,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    AsciiScan,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    ByteString,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    ByteReader,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    RestIndex,
}

#[cfg(feature = "jit")]
pub(crate) mod regexp_scan;
#[cfg(feature = "jit")]
mod scans;
#[cfg(feature = "jit")]
mod string_fold;
#[cfg(feature = "jit")]
mod batch;
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
mod tree;
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
mod byte_reader;
#[cfg(feature = "jit")]
pub(crate) use batch::BatchSample;

/// @ref LLP 0032.003#2.3 — the batch owns all its references except
/// intrinsic prototypes. Never collect while guest scratch is unpublished.
#[cfg(feature = "jit")]
unsafe extern "C" fn try_old_batch(state: *mut VmState, tag: u64, prefix: u32, suffix: u32, bytes: u32) -> u64 {
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    reserve_batch::<false>(&mut vm, Value(tag), prefix, suffix, bytes, true)
}

// @ref LLP 0032.003#2.3 — the reservation and its one immutable string
// must stay in the same generation. Neither allocator may collect.
#[cfg(feature = "jit")]
fn reserve_batch<const NURSERY: bool>(
    vm: &mut Vm, tag: Value, prefix: u32, suffix: u32, bytes: u32, allow_old: bool,
) -> u64 {
    use ibex_heap::{CellHeader, CellKind, FLAG_TWO_BYTE, StringInlineCell, string_inline_size};
    if !tag.is_string() { return 0; }
    let old_safe = !vm.heap.is_nursery(vm.state.array_proto)
        && !vm.heap.is_nursery(vm.state.object_proto);
    if !NURSERY && !old_safe { return 0; }
    let Some(middle) = tag.as_ptr() else { return 0 };
    // Empty module slots must still be initialized by the usual LoadStr.
    let id = vm.state.cur_module_id as usize;
    let Some(strings) = vm.roots.mod_strings.get(id) else { return 0 };
    let (Some(&first), Some(&last)) = (strings.get(prefix as usize), strings.get(suffix as usize))
    else { return 0 };
    let mut joined = [0u8; 64];
    let mut len = 0;
    for part in [first, middle, last] {
        let available = vm.state.cage_size.saturating_sub(part.raw()) as usize;
        if part.is_null() || available < string_inline_size(joined.len()) {
            return 0;
        }
        // SAFETY: the tagged argument and both module roots are live strings.
        // Read inline payload only after checking representation and length.
        let raw = vm.heap.ptr_to_raw(part);
        let header = unsafe { &*raw.cast::<CellHeader>() };
        if header.kind() != Some(CellKind::StringInline) || header.flags() & FLAG_TWO_BYTE != 0 {
            return 0;
        }
        let cell = raw.cast::<StringInlineCell>();
        let n = header.extra as usize;
        if n == 0 || n > joined.len() - len || unsafe { (*cell).byte_len } != header.extra {
            return 0;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(cell.add(1).cast::<u8>(), joined.as_mut_ptr().add(len), n);
        }
        len += n;
    }

    let size = string_inline_size(len);
    let total = size + bytes as usize;
    let Some(module) = vm.modules.get_mut(id) else { return 0 };
    let heap = &mut vm.heap;
    let start = if old_safe && allow_old && module.batch_sample.allow(heap, total) {
        heap.try_alloc_old(total)
    } else {
        None
    };
    let start = match start {
        Some(p) => p,
        None if NURSERY && total <= vm.state.nursery_end.saturating_sub(heap.nursery_ptr) as usize => {
            let Some(p) = heap.try_alloc_nursery(total) else { return 0 };
            p
        }
        None => return 0,
    };
    // SAFETY: size covers the header, payload and alignment. The compiled
    // loop fills exactly the rest of the span, with no possible side exits.
    let dst = heap.ptr_to_raw(start).cast::<StringInlineCell>();
    unsafe {
        dst.write(StringInlineCell {
            header: CellHeader::new(CellKind::StringInline, 0, 0, len as u32),
            hash: 0,
            byte_len: len as u32,
        });
        // Snapshots include padding. Copy the zeroed tail of the aligned payload.
        let payload = size - core::mem::size_of::<StringInlineCell>();
        core::ptr::copy_nonoverlapping(joined.as_ptr(), dst.add(1).cast::<u8>(), payload);
    }
    u64::from(start.raw()) | (u64::from(start.raw() + size as u32) << 32)
}

/// @ref LLP 0032.003#2.3 — allocating fallback for string additions in a key walk.
/// The caller has published the active frame and guarded both string operands.
/// On success, write the result before the next possible collection.
#[cfg(feature = "jit")]
unsafe extern "C" fn concat_strings(
    state: *mut VmState,
    left: u64,
    right: u64,
    out: *mut u64,
) -> i32 {
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    match crate::string_ops::string_concat_values(&mut vm, Value(left), Value(right)) {
        Ok(v) => {
            unsafe { *out = v.raw() };
            DISPATCH_OK
        }
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            DISPATCH_OOM
        }
    }
}

/// Optional runtime JIT compiler callback registered by `crates/ibex-ssa` when `--features jit` is enabled.
///
/// Called synchronously on the VM thread when a function's hotness counter reaches 0.
/// Returns `Some(fn_ptr)` if compiled and installed into `LoadedModule::jit_fns[fn_id]`.
#[cfg(feature = "jit")]
pub type JitCompileHook = Box<dyn FnMut(&mut Vm, u32, u32) -> Option<IbexAotFn>>;

/// Optional selective loop-header OSR compiler callback (`LLP 0032.003` §2.3, `0 B` when `jit` disabled).
#[cfg(feature = "jit")]
pub type JitOsrHook = Box<dyn FnMut(&mut Vm, u32, u32, u32) -> Option<IbexAotFn>>;

/// Optional runtime JIT turn-boundary / reset callback (retires dead code slabs safely at `jit_depth == 0`).
#[cfg(feature = "jit")]
pub type JitLifecycleHook = Box<dyn FnMut(&mut Vm, bool)>;

/// Single deopt trampoline shared by Arm A (build-time `.o`) and Arm B (runtime W^X JIT).
///
/// Resumes the *current* frame `fp` in `dispatch.c` starting at `deopt_ip` (`fm->code + deopt_pc`),
/// setting `entry_fp = fp` so `OP_RET`, `OP_THROW`, `DISPATCH_BUDGET`, and `DISPATCH_OOM` return
/// cleanly to the compiled caller with zero caller-side awareness.
///
/// @ref LLP 0029#32-explicit-deopt-trampoline-osr-entry-leaf-entry-fuel--jit_depth-fallback — ibex_jit_deopt_to_interp
#[allow(clippy::missing_safety_doc)]
#[cfg_attr(feature = "ssa-abi", unsafe(no_mangle))]
pub unsafe extern "C" fn ibex_jit_deopt_to_interp(
    state: *mut VmState,
    fp: *mut CallFrame,
    deopt_pc: u32,
    out_ret: *mut u64,
) -> i32 {
    unsafe {
        ibex_jit_deopt_to_interp_with_reason(
            state,
            fp,
            deopt_pc,
            crate::jit_exit::JIT_EXIT_REASON_SPEC_GUARD,
            out_ret,
        )
    }
}

/// Deopt trampoline carrying explicit exit `reason` (`LLP 0032.000` §2.3, `LLP 0032.001` §2.2):
/// only `JIT_EXIT_REASON_SPEC_GUARD` (`0`) increments eviction / records `jit_despec_pcs`;
/// fuel exhaustion, cold unsupported ops, and root-stack overflow NEVER evict compiled code!
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_jit_deopt_to_interp_with_reason(
    state: *mut VmState,
    fp: *mut CallFrame,
    deopt_pc: u32,
    reason: u8,
    out_ret: *mut u64,
) -> i32 {
    #[cfg(not(feature = "jit"))]
    let _ = reason;
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    let fn_id = unsafe { (*fp).fn_id };
    static TRACE_DEOPT: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *TRACE_DEOPT.get_or_init(|| std::env::var_os("IBEX_JIT_TRACE_DEOPT").is_some()) {
        eprintln!("[ibex-jit] DEOPT fn#{fn_id} pc={deopt_pc}");
    }
    let code_ptr = match vm.ensure_verified(fn_id) {
        Ok(p) => p,
        Err(_) => {
            vm.state.status = DISPATCH_VERIFY_ERR;
            return DISPATCH_VERIFY_ERR;
        }
    };
    let ics_ptr = unsafe { (*vm.state.funcs.add(fn_id as usize)).ics };
    let regs_ptr = unsafe { (*fp).regs };
    let budget = vm.state.fuel_budget_left;
    let prev_entry_fp = vm.state.entry_fp;
    let deopt_ip = unsafe { code_ptr.add(deopt_pc as usize) };
    vm.state.entry_fp = fp;
    vm.state.fp = fp;
    vm.state.cur_ip = deopt_ip;
    vm.state.status = DISPATCH_OK;
    let cage_ptr = vm.state.cage_base;
    let status = unsafe { vm.enter_c_dispatch(deopt_ip, regs_ptr, cage_ptr, ics_ptr, budget) };
    vm.state.entry_fp = prev_entry_fp;
    if status == DISPATCH_OK && !out_ret.is_null() {
        unsafe { *out_ret = vm.state.return_val.raw() };
    }
    // Hot-deopt adaptive recompile / eviction (`LLP 0032.000` §2.3):
    // Evict stale JIT code after 8 speculation deopts (NEVER on fuel/budget pause or throw!),
    // recording the deopting `bc_pc` so recompile de-speculates specifically that site!
    #[cfg(feature = "jit")]
    if reason == crate::jit_exit::JIT_EXIT_REASON_SPEC_GUARD
        && status != DISPATCH_BUDGET
        && status != DISPATCH_THROW
        && status != DISPATCH_OOM
    {
        let mod_id = vm.active_module;
        // Record any same-module closure parameters on `fp->regs[0..argc]` BEFORE eviction so
        // 2-way polymorphic callback callers (e.g. `RBush.quickselect` `compareMinX`/`compareMinY`)
        // capture BOTH observed comparator `fn_id`s on recompile (`LLP 0032.003` §2.1.4)!
        let mut obs_param_cls: Vec<(u8, u32)> = Vec::new();
        let argc = (unsafe { (*fp).argc } as usize).min(8);
        let cage = vm.heap.cage_base();
        let cl_len = vm.heap.cage_len();
        if !regs_ptr.is_null() {
            for r in 0..argc {
                let v = unsafe { *regs_ptr.add(r) };
                if (v & ibex_value::value_core::PTAG_MASK) == ibex_value::value_core::PTAG_OBJECT {
                    let off = (v as u32) as usize;
                    if off != 0 && off + 24 <= cl_len {
                        let h = unsafe { *(cage.add(off) as *const ibex_heap::CellHeader) };
                        let cmod = unsafe { *(cage.add(off + 20) as *const u32) };
                        if h.kind() == Some(ibex_heap::CellKind::Closure) && cmod == mod_id {
                            obs_param_cls.push((r as u8, h.extra));
                        }
                    }
                }
            }
        }
        let ptrs = if let Some(m) = vm.modules.get_mut(mod_id as usize)
            && (fn_id as usize) < m.jit_fns.len()
        {
            // Retire any active OSR entry for `fn_id` immediately on first speculation deopt so
            // a deopting OSR loop can NEVER self-reenter on the next budget refill (`LLP 0032.003` §2.3.1)!
            for entry in &mut m.jit_osr_fns {
                if entry.0 == fn_id && entry.2.is_some() {
                    entry.2 = None;
                }
            }
            if m.jit_fns[fn_id as usize].is_some() {
                if let Some(poly) = m.jit_param_poly2.get_mut(fn_id as usize) {
                    for &(pr, cfid) in &obs_param_cls {
                        if poly.len() < 8 && !poly.contains(&(pr, cfid)) {
                            poly.push((pr, cfid));
                        }
                    }
                }
                if let Some(pcs) = m.jit_despec_pcs.get_mut(fn_id as usize)
                    && pcs.len() < 8
                    && !pcs.contains(&deopt_pc)
                {
                    pcs.push(deopt_pc);
                }
                let hc = m.jit_hotness[fn_id as usize];
                if hc > 0xFFF7 {
                    m.jit_hotness[fn_id as usize] = hc - 1;
                    None
                } else {
                    m.jit_fns[fn_id as usize] = None;
                    let prev_ev = m.jit_evictions.get(fn_id as usize).copied().unwrap_or(2);
                    if let Some(e) = m.jit_evictions.get_mut(fn_id as usize) {
                        *e = e.saturating_add(1);
                    }
                    m.jit_hotness[fn_id as usize] = if prev_ev == 0 { 8 } else { u16::MAX };
                    Some((m.jit_fns.as_mut_ptr(), m.jit_hotness.as_mut_ptr()))
                }
            } else {
                None
            }
        } else {
            None
        };
        if let Some((fp_ptr, hp_ptr)) = ptrs {
            vm.state.jit_fns = fp_ptr;
            vm.state.jit_hotness = hp_ptr;
        }
    }
    status
}

/// Exception-handler trampoline for JIT-compiled frames with `exc_count > 0` (`try/catch`, `for..of` finally).
///
/// Called ONLY when an exception (`vm->status == DISPATCH_THROW`) was raised inside a compiled
/// frame AFTER all live bytecode registers at `throw_pc` were materialized into `fp->regs`.
/// Looks up an enclosing handler for `(fp->fn_id, throw_pc)`:
/// - If NO handler covers `throw_pc`: leaves `vm->status == DISPATCH_THROW` and returns `DISPATCH_THROW`
///   so the caller unwinds normally.
/// - If a handler covers `throw_pc`: stores `vm->exception` into `fp->regs[h.exc_reg]`, resets
///   `vm->status = DISPATCH_OK`, and resumes `fp` in `dispatch.c` at `h.handler_pc`!
#[allow(clippy::missing_safety_doc)]
#[cfg_attr(feature = "ssa-abi", unsafe(no_mangle))]
pub unsafe extern "C" fn ibex_jit_throw_to_interp(
    state: *mut VmState,
    fp: *mut CallFrame,
    throw_pc: u32,
    out_ret: *mut u64,
) -> i32 {
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    let fn_id = unsafe { (*fp).fn_id };
    let Some(h) = vm.lookup_exception_handler(fn_id, throw_pc) else {
        return DISPATCH_THROW;
    };
    let code_ptr = match vm.ensure_verified(fn_id) {
        Ok(p) => p,
        Err(_) => {
            vm.state.status = DISPATCH_VERIFY_ERR;
            return DISPATCH_VERIFY_ERR;
        }
    };
    let exc_val = vm.state.exception;
    let regs_ptr = unsafe { (*fp).regs };
    unsafe { *regs_ptr.add(h.exc_reg as usize) = exc_val.raw() };
    let ics_ptr = unsafe { (*vm.state.funcs.add(fn_id as usize)).ics };
    let mut budget = vm.state.fuel_budget_left;
    let prev_entry_fp = vm.state.entry_fp;
    let handler_ip = unsafe { code_ptr.add(h.handler_pc as usize) };
    vm.state.entry_fp = fp;
    vm.state.fp = fp;
    vm.state.cur_ip = handler_ip;
    vm.state.status = DISPATCH_OK;
    // Match `dispatch.c` `L_handle_throw` exact fuel parity: every exception handler transition
    // consumes 1 fuel tick (refilling via `ibex_slow_budget` if `budget <= 1`, pausing cleanly on 0!).
    if budget <= 1 {
        vm.state.fuel_budget_left = 0;
        budget = unsafe { crate::slow::ibex_slow_budget(state) };
        if budget == 0 {
            vm.state.paused_regs = regs_ptr;
            vm.state.paused_ics = ics_ptr;
            vm.state.fuel_budget_left = 0;
            vm.state.entry_fp = prev_entry_fp;
            return vm.state.status;
        }
    } else {
        budget -= 1;
    }
    vm.state.fuel_budget_left = budget;
    let cage_ptr = vm.state.cage_base;
    let status = unsafe { vm.enter_c_dispatch(handler_ip, regs_ptr, cage_ptr, ics_ptr, budget) };
    vm.state.entry_fp = prev_entry_fp;
    if status == DISPATCH_OK && !out_ret.is_null() {
        unsafe { *out_ret = vm.state.return_val.raw() };
    }
    status
}

/// Dispatch calls this hook when a function’s JIT hotness counter reaches zero.
///
/// Never throws or mutates `fp->regs`; returns the newly compiled `IbexAotFn` or `NULL` (in which
/// case `dispatch.c` continues interpreting and retires the probe unless the hook rearmed it).
#[cfg(feature = "jit")]
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_jit_compile(state: *mut VmState, fn_id: u32) -> Option<IbexAotFn> {
    let mut vm_guard = unsafe { crate::slow::vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let mod_id = vm.active_module;
    // A replacement entry must opt back into its dispatch hints.
    let f = vm.modules.get_mut(mod_id as usize)?.funcs.get_mut(fn_id as usize)?;
    if matches!(f.pad0, READ_PROBE | PRIMITIVE_WRITER) {
        f.pad0 = 0;
    }
    let mut hook = vm.jit_compile_hook.take()?;
    let compiled = hook(vm, mod_id, fn_id);
    vm.jit_compile_hook = Some(hook);
    if let Some(f) = compiled {
        if let Some(m) = vm.modules.get_mut(mod_id as usize)
            && (fn_id as usize) < m.jit_fns.len()
        {
            m.jit_fns[fn_id as usize] = Some(f);
            m.jit_hotness[fn_id as usize] = u16::MAX;
            if vm.active_module == mod_id {
                vm.state.jit_fns = m.jit_fns.as_mut_ptr();
                vm.state.jit_hotness = m.jit_hotness.as_mut_ptr();
            }
        }
    } else if let Some(m) = vm.modules.get_mut(mod_id as usize)
        && (fn_id as usize) < m.jit_hotness.len()
        && m.jit_hotness[fn_id as usize] == 0
    {
        // @ref LLP 0032.003#2.3 — only an explicitly rearmed counter can
        // retry. Retire ordinary declines and over-cap probes permanently.
        m.jit_hotness[fn_id as usize] = u16::MAX;
    }
    compiled
}

/// Selective same-frame loop-header OSR lookup/compile hook called ONLY from `dispatch.c`
/// `L_refill_budget` on taken backward jumps after `ibex_slow_budget > 0` (`LLP 0032.003` §2.3).
///
/// Enforces all Pass 2 safety invariants:
/// - Returns `None` if `vm->jit_depth >= AOT_MAX_DEPTH`, `osr_pc == 0`, or `(int32_t)fp->mod_id < 0`
///   (constructor frame).
/// - Once `(fn_id, osr_pc)` is recorded as `None` (declined OR retired on first speculation deopt),
///   returns `None` in O(1) without re-compiling or self-reentering!
#[cfg(feature = "jit")]
#[allow(clippy::missing_safety_doc)]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_jit_osr(
    state: *mut VmState,
    fp: *mut CallFrame,
    osr_pc: u32,
) -> Option<IbexAotFn> {
    if osr_pc == 0 || fp.is_null() {
        return None;
    }
    let mut vm_guard = unsafe { crate::slow::vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    if vm.state.jit_depth >= crate::abi::AOT_MAX_DEPTH {
        return None;
    }
    let fn_id = unsafe { (*fp).fn_id };
    let mod_id_raw = unsafe { (*fp).mod_id };
    if (mod_id_raw as i32) < 0 || mod_id_raw != vm.active_module {
        return None;
    }
    let mod_id = vm.active_module;
    if let Some(m) = vm.modules.get(mod_id as usize) {
        // Don't OSR-compile a function that is already entry-compiled (or just waiting for its hotness
        // countdown to finish its 2nd call) — OSR is strictly for cold-entry / 1-call hot-loop functions!
        if (fn_id as usize) < m.jit_fns.len() && m.jit_fns[fn_id as usize].is_some() {
            return None;
        }
        if let Some(&(_, _, cached)) = m
            .jit_osr_fns
            .iter()
            .find(|&&(fid, pc, _)| fid == fn_id && pc == osr_pc)
        {
            return cached;
        }
    }
    let mut hook = vm.jit_osr_hook.take()?;
    let compiled = hook(vm, mod_id, fn_id, osr_pc);
    vm.jit_osr_hook = Some(hook);
    if let Some(m) = vm.modules.get_mut(mod_id as usize) {
        m.jit_osr_fns.push((fn_id, osr_pc, compiled));
    }
    compiled
}

#[cfg(feature = "jit")]
mod decimal;

// @ref LLP 0032.002#2.1 — format fixed-point doubles before committing the bump.
#[cfg(feature = "jit")]
#[unsafe(no_mangle)]
extern "C" fn ibex_jit_format_decimal(n: f64, buf: &mut [u8; 24], state: &mut VmState) -> u32 {
    // Keep the VM's allocation and cache synchronization points on constrained heaps.
    static MIN_CAGE: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    let min_cage = MIN_CAGE.get_or_init(|| {
        if std::env::var_os("IBEX_JIT_NO_DECIMAL").is_some() {
            return usize::MAX;
        }
        ibex_heap::Heap::compute_layout(ibex_heap::DEFAULT_MAX_HEAP_BYTES)
            .map_or(usize::MAX, |layout| layout.cage_len)
    });
    if (state.cage_size as usize) < *min_cage
        || state.str_append_ext_id != u32::MAX
        || !(1e-6..1e21).contains(&n.abs())
    {
        return 0;
    }
    let Some(len) = decimal::fixed(n, buf) else {
        return 0;
    };
    let size = ibex_heap::string_inline_size(len) as u32;
    if state.nursery_end.saturating_sub(state.nursery_ptr) < size {
        return 0;
    }
    // Mirror alloc_str's heap sync. Otherwise a later concat can reuse an
    // earlier result and skip an allocation. An armed append tip needs the VM.
    state.invalidate_weak_offsets();
    len as u32
}

unsafe extern "C" {
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    fn ibex_aot_store_slot(vm: *mut VmState, cage: *mut u8, off: u32, slot: u32, v: u64) -> i32;
    fn ibex_aot_compact_get_by_id(
        vm: *const VmState,
        cage: *const u8,
        ov: u64,
        atom_id: u16,
        pic: *const crate::abi::Pic4,
        out_val: *mut u64,
    ) -> i32;
    fn ibex_aot_compact_put_by_id(
        vm: *mut VmState,
        cage: *mut u8,
        ov: u64,
        val: u64,
        atom_id: u32,
        pic: *const crate::abi::Pic4,
    ) -> i32;
    fn ibex_aot_compact_get_by_val(
        vm: *const VmState,
        cage: *const u8,
        ov: u64,
        kv: u64,
        out_val: *mut u64,
    ) -> i32;
    fn ibex_aot_compact_put_by_val(
        vm: *mut VmState,
        cage: *mut u8,
        ov: u64,
        kv: u64,
        vv: u64,
    ) -> i32;
    fn ibex_jit_compact_call_reg_noleaf(
        vm: *mut VmState,
        fp: *mut CallFrame,
        fm: *mut crate::abi::FuncExecMeta,
        pc: u32,
        post_pc: u32,
        cv: u64,
        tv: u64,
        a0: u64,
        a1: u64,
        argc: u32,
        dst: u8,
        out_ret: *mut u64,
    ) -> i32;
    #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
    fn ibex_jit_compact_call_site(
        vm: *mut VmState, fp: *mut CallFrame, fm: *mut crate::abi::FuncExecMeta,
        site: u64, out_ret: *mut u64, cv: u64, tv: u64, args: *const u64,
    ) -> i32;
    #[cfg(not(all(feature = "jit", target_arch = "aarch64", target_os = "macos")))]
    fn ibex_jit_compact_call_noleaf(
        vm: *mut VmState,
        fp: *mut CallFrame,
        fm: *mut crate::abi::FuncExecMeta,
        pc: u32,
        post_pc: u32,
        cv: u64,
        tv: u64,
        args: *const u64,
        argc: u32,
        dst: u8,
        out_ret: *mut u64,
    ) -> i32;
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    fn ibex_jit_pair_site(vm: *mut VmState, fp: *mut CallFrame, fm: *mut crate::abi::FuncExecMeta,
        site: u64, out: *mut u64, cv: u64, first: u64, second: u64) -> i32;
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    fn ibex_aot_try_new_object_buf(vm: *mut VmState, cage: *mut u8, tid: u32, out: *mut u64) -> i32;
    fn ibex_jit_compact_construct(
        vm: *mut VmState,
        fp: *mut CallFrame,
        fm: *mut crate::abi::FuncExecMeta,
        pc: u32,
        post_pc: u32,
        cv: u64,
        args: *const u64,
        argc: u32,
        dst: u8,
        out_ret: *mut u64,
    ) -> i32;
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    fn ibex_aot_compact_parent(
        vm: *mut VmState,
        fp: *mut CallFrame,
        fm: *mut crate::abi::FuncExecMeta,
        pc: u32,
        post_pc: u32,
        cv: u64,
        args: *const u64,
        argc: u32,
        dst: u8,
        out_ret: *mut u64,
        run: *mut u32,
    ) -> i32;
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    fn ibex_aot_paid_continue(
        vm: *mut VmState,
        fp: *mut CallFrame,
        parent: *const core::ffi::c_void,
        out_ret: *mut u64,
    ) -> i32;
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    fn ibex_aot_parent_entry(
        vm: *mut VmState,
        fp: *mut CallFrame,
        fm: *mut crate::abi::FuncExecMeta,
        pc: u32,
        post_pc: u32,
        cv: u64,
        args: *const u64,
        argc: u32,
        dst: u8,
        out_ret: *mut u64,
        run: *mut u32,
    ) -> i32;
    fn ibex_try_call_native_fast(
        vm: *mut VmState,
        cage: *mut u8,
        bid: u32,
        this_val: u64,
        args: *const u64,
        argc: u32,
        out_res: *mut u64,
    ) -> i32;
    fn ibex_try_add_str_fast(
        vm: *mut VmState,
        cage: *mut u8,
        a: u64,
        b: u64,
        out_val: *mut u64,
    ) -> i32;
    fn ibex_jit_iter_open(vm: *mut VmState, src: u64, out_iter: *mut u64) -> i32;
    fn ibex_try_new_rest_array_fast(
        vm: *mut VmState,
        cage: *mut u8,
        fp: *const CallFrame,
        start: u32,
        out_val: *mut u64,
    ) -> i32;
    fn ibex_try_iter_next_raw(
        vm: *mut VmState,
        cage: *mut u8,
        iter_v: u64,
        next_v: u64,
        out_val: *mut u64,
    ) -> i32;
    fn ibex_jit_iter_next(
        vm: *mut VmState,
        iter_v: u64,
        next_v: u64,
        out_val: *mut u64,
    ) -> i32;
    fn ibex_jit_iter_close(vm: *mut VmState, iter_v: u64, flags: u32) -> i32;
    #[cfg(feature = "jit")]
    fn ibex_rt_instanceof_fast(
        vm: *const VmState,
        cage: *const u8,
        lhs: u64,
        rhs: u64,
        result: *mut u32,
    ) -> i32;
    fn ibex_jit_instanceof(vm: *mut VmState, lhs: u64, rhs: u64) -> u32;
    fn ibex_jit_in(vm: *mut VmState, key: u64, obj: u64) -> u32;
    fn ibex_jit_strict_eq(vm: *mut VmState, a: u64, b: u64) -> u32;
    fn ibex_jit_get_length(vm: *mut VmState, ov: u64) -> u64;
    fn ibex_jit_array_push(vm: *mut VmState, arr_v: u64, val_v: u64) -> i32;
    #[cfg(feature = "jit")]
    fn ibex_try_create_data_prop_fast(
        vm: *mut VmState,
        cage: *mut u8,
        obj: u64,
        key: u64,
        val: u64,
    ) -> i32;
    pub(crate) fn ibex_try_bound_promise_resolve_fast(
        vm: *mut VmState,
        cage: *mut u8,
        promise: u32,
        args: *const u64,
        argc: u32,
        result: *mut u64,
    ) -> i32;
    #[cfg(feature = "jit")]
    fn ibex_try_await_promise_pending_fast(
        vm: *mut VmState,
        cage: *mut u8,
        args: *const u64,
        argc: u32,
        result: *mut u64,
    ) -> i32;
    fn ibex_jit_call_builtin(vm: *mut VmState, bid: u32, args: *const u64, argc: u32) -> u64;
    fn ibex_jit_define_own(vm: *mut VmState, obj: u64, key: u64, val: u64, flags: u32);
    fn ibex_jit_compact_get_id_slow(
        vm: *mut VmState,
        fp: *mut CallFrame,
        fm: *mut crate::abi::FuncExecMeta,
        pc: u32,
        post_pc: u32,
        ov: u64,
        atom: u16,
        pic: *mut crate::abi::Pic4,
        dst: u8,
        gk: i32,
        io_cr: *mut u64,
    ) -> i32;
    #[cfg(feature = "jit")]
    fn ibex_init_factory(
        vm: *mut VmState,
        cage: *mut u8,
        fm: *const crate::abi::FuncExecMeta,
        frame: *mut CallFrame,
        args: *mut u64,
        result: *mut u64,
    ) -> i32;
    fn ibex_aot_enter_interp_prepared(
        vm: *mut VmState,
        nxt: *mut CallFrame,
        cfm: *mut crate::abi::FuncExecMeta,
        out_ret: *mut u64,
    ) -> i32;
}

// @ref LLP 0029#35-realistic-compilation-cap--strict-0-b-feature-gate — the table
// would keep every compiled exit reachable in an interpreter-only shared library.
pub(crate) fn initial_helper_table() -> *const *const core::ffi::c_void {
    if cfg!(feature = "ssa-abi") {
        jit_helper_table()
    } else {
        core::ptr::null()
    }
}

/// Static immutable helper-pointer table bound into `VmState::jit_helpers` so compiled machine
/// code calls runtime slow paths indirectly via `[vm + OFF_JIT_HELPERS]` (position-independent).
pub fn jit_helper_table() -> *const *const core::ffi::c_void {
    use crate::slow;
    #[repr(transparent)]
    struct SyncPtr(*const core::ffi::c_void);
    unsafe impl Sync for SyncPtr {}
    static TABLE: [SyncPtr; JIT_HELPER_COUNT] = [
        SyncPtr(ibex_jit_deopt_to_interp as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_budget as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_throw as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_stack_overflow as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_write_barrier as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_box_double as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_add as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_num_binop as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_num_unop as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_to_number as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_to_bool as *const core::ffi::c_void),
        SyncPtr(ibex_jit_strict_eq as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_abstract_eq as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_lt as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_le as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_gt as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_ge as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_typeof as *const core::ffi::c_void),
        SyncPtr(ibex_jit_instanceof as *const core::ffi::c_void),
        SyncPtr(ibex_jit_in as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_load_str as *const core::ffi::c_void),
        SyncPtr(ibex_jit_get_length as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_get_by_id as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_get_global_by_id as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_put_by_id as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_get_by_val as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_put_by_val as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_new_object as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_new_object_buf as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_new_array as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_new_array_buf as *const core::ffi::c_void),
        SyncPtr(ibex_jit_array_push as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_new_closure as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_new_closure1 as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_new_cell as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_store_cell as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_call_native as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_construct as *const core::ffi::c_void),
        SyncPtr(ibex_jit_call_builtin as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_verify_fn as *const core::ffi::c_void),
        SyncPtr(ibex_aot_compact_get_by_id as *const core::ffi::c_void),
        SyncPtr(ibex_aot_compact_put_by_id as *const core::ffi::c_void),
        SyncPtr(ibex_aot_compact_get_by_val as *const core::ffi::c_void),
        SyncPtr(ibex_aot_compact_put_by_val as *const core::ffi::c_void),
        SyncPtr(ibex_jit_compact_call_reg_noleaf as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
        SyncPtr(ibex_jit_compact_call_site as *const core::ffi::c_void),
        #[cfg(not(all(feature = "jit", target_arch = "aarch64", target_os = "macos")))]
        SyncPtr(ibex_jit_compact_call_noleaf as *const core::ffi::c_void),
        SyncPtr(ibex_jit_compact_construct as *const core::ffi::c_void),
        SyncPtr(ibex_try_call_native_fast as *const core::ffi::c_void),
        SyncPtr(slow::ibex_slow_put_own_slot as *const core::ffi::c_void),
        SyncPtr(ibex_try_add_str_fast as *const core::ffi::c_void),
        SyncPtr(ibex_jit_throw_to_interp as *const core::ffi::c_void),
        SyncPtr(ibex_jit_iter_open as *const core::ffi::c_void),
        SyncPtr(ibex_jit_iter_next as *const core::ffi::c_void),
        SyncPtr(ibex_jit_iter_close as *const core::ffi::c_void),
        SyncPtr(ibex_jit_define_own as *const core::ffi::c_void),
        SyncPtr(ibex_jit_compact_get_id_slow as *const core::ffi::c_void),
        SyncPtr(ibex_aot_enter_interp_prepared as *const core::ffi::c_void),
        SyncPtr(crate::jit_exit::ibex_jit_handle_exit as *const core::ffi::c_void),
        SyncPtr(ibex_try_iter_next_raw as *const core::ffi::c_void),
        SyncPtr(ibex_try_new_rest_array_fast as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(ibex_jit_deopt_to_interp_with_reason as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(scans::ibex_try_iter_open_fast as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(scans::ibex_try_iter_close_fast as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(scans::ibex_jit_filter_keys as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(scans::ibex_jit_compare_prefix as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(scans::ibex_jit_coll_lookup as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(scans::ibex_jit_append_strings as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(ibex_try_await_promise_pending_fast as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(ibex_try_bound_promise_resolve_fast as *const core::ffi::c_void),
        // @ref LLP 0007.026#3-settled-design — same noncollecting helper as DefineOwn.
        #[cfg(feature = "jit")]
        SyncPtr(ibex_try_create_data_prop_fast as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(concat_strings as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(regexp_scan::run as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(ibex_rt_instanceof_fast as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(ibex_init_factory as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(try_old_batch as *const core::ffi::c_void),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        SyncPtr(positive_power as *const core::ffi::c_void),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        SyncPtr(ibex_aot_compact_parent as *const core::ffi::c_void),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        SyncPtr(ibex_aot_parent_entry as *const core::ffi::c_void),
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        SyncPtr(ibex_aot_paid_continue as *const core::ffi::c_void),
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        SyncPtr(ibex_aot_store_slot as *const core::ffi::c_void),
        #[cfg(feature = "jit")]
        SyncPtr(string_fold::run as *const core::ffi::c_void),
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        SyncPtr(slow::try_inline_charge as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(tree::run as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(ibex_jit_pair_site as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(ibex_aot_try_new_object_buf as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(scans::ibex_jit_append_method as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(scans::ibex_jit_nullish_scan as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(string_fold::ascii_scan as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(string_fold::byte_string as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(byte_reader::read as *const core::ffi::c_void),
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        SyncPtr(scans::ibex_jit_rest_index as *const core::ffi::c_void),
    ];
    TABLE.as_ptr() as *const *const core::ffi::c_void
}

// @ref LLP 0032.002#2.4 — callers have checked a positive finite base and a
// finite exponent. Zero-initialized keys cannot match a positive base.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
unsafe extern "C" fn positive_power(
    cache: *mut crate::abi::NumericPowers,
    base: f64,
    exponent: f64,
) -> f64 {
    // SAFETY: the JIT passes its own VM's numeric table or null when disabled.
    let Some(cache) = (unsafe { cache.as_mut() }) else {
        return base.powf(exponent);
    };
    let base_bits = base.to_bits();
    let exponent_bits = exponent.to_bits();
    let key = base_bits ^ exponent_bits;
    let hash = (key as u32 ^ (key >> 32) as u32).wrapping_mul(0x9e37_79b9);
    let index = hash >> (u32::BITS - cache.len().ilog2());
    let entry = &mut cache[index as usize];
    if entry[0] == base_bits && entry[1] == exponent_bits {
        return f64::from_bits(entry[2]);
    }
    let result = base.powf(exponent);
    *entry = [base_bits, exponent_bits, result.to_bits()];
    result
}

/// Ensure the demand-allocated `jit_root_stack` is allocated and wired into `VmState`.
pub fn ensure_jit_root_stack(vm: &mut Vm) {
    if vm.roots.jit_root_stack.is_empty() {
        let mut stack: Box<[Value]> =
            vec![Value::UNDEFINED; DEFAULT_JIT_ROOT_STACK_LEN].into_boxed_slice();
        let base = stack.as_mut_ptr() as *mut u64;
        let end = unsafe { base.add(stack.len()) };
        // An embedder can also enter the SSA runtime explicitly through the Rust API.
        vm.state.jit_helpers = jit_helper_table();
        vm.state.jit_root_sp = base;
        vm.state.jit_root_end = end;
        vm.roots.jit_root_stack = stack;
    }
}

#[test]
fn boxed_rest_arguments_commit_together_or_retry_from_the_same_cursor() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    let mut args = [
        Value::UNDEFINED,
        Value::from_f64(-0.0),
        Value::FALSE,
        Value::from_f64(1.25),
        Value::from_f64(f64::NAN),
    ];
    let fp = CallFrame {
        regs: args.as_mut_ptr().cast(),
        argc: args.len() as u32,
        ..CallFrame::default()
    };
    let attempt = |vm: &mut Vm, start, out: &mut u64| {
        // SAFETY: the frame borrows live argument slots for this non-collecting call.
        unsafe {
            ibex_try_new_rest_array_fast(vm.state.as_ptr(), vm.state.cage_base, &fp, start, out)
        }
    };
    let base = vm.state.nursery_ptr;
    let end = vm.state.nursery_end;
    assert!(end - base >= 176);
    let mut out = Value::UNDEFINED.raw();
    vm.state.gc_stress = 1;
    assert_eq!(attempt(&mut vm, 1, &mut out), 0);
    vm.state.gc_stress = 0;
    // Enough for the backing, the ArrayCell, and only the first double.
    vm.state.nursery_end = base + 72;
    assert_eq!(attempt(&mut vm, 1, &mut out), 0);
    assert_eq!(vm.state.nursery_ptr, base);
    assert_eq!(out, Value::UNDEFINED.raw());
    vm.state.nursery_end = end;
    let saved = vm.roots.handles.len();
    for start in [1, 4] {
        assert_eq!(attempt(&mut vm, start, &mut out), 1);
        vm.sync_heap_from_state();
        vm.push_root(Value(out));
    }
    assert_eq!(vm.state.nursery_ptr - base, 176);
    vm.collect_minor().unwrap();
    for (root, start) in [(saved, 1), (saved + 1, 4)] {
        let arr = vm.root_at(root).as_ptr().unwrap();
        let expected = &args[start..];
        assert_eq!(crate::array::array_len(&vm, arr), expected.len());
        for (i, value) in expected.iter().enumerate() {
            assert_eq!(crate::array::array_get(&vm, arr, i).raw(), value.raw());
        }
    }
    vm.pop_roots(saved);
}

/// Validate `DISPATCH_BUDGET`/`DISPATCH_OOM`/`DISPATCH_THROW` constants match `jit_rt` expectations.
const _: () = {
    assert!(DISPATCH_OK == 0);
    assert!(DISPATCH_THROW == 1);
    assert!(DISPATCH_OOM == 2);
    assert!(DISPATCH_BUDGET == 3);
};

#[cfg(test)]
fn add_strings(vm: &mut Vm, a: Value, b: Value) -> Option<Value> {
    let mut out = 0;
    // SAFETY: operands are live strings or numbers in this VM. The helper
    // bumps the nursery directly and cannot collect or enter guest code.
    let hit =
        unsafe { ibex_try_add_str_fast(vm.state.as_ptr(), vm.state.cage_base, a.0, b.0, &mut out) };
    (hit != 0).then_some(Value(out))
}

#[test]
fn short_concat_copies_every_nonempty_split_up_to_64_bytes() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let left: String = ('!'..='~').collect();
    let right: String = left.chars().rev().collect();
    for n in 1..64 {
        let x = &left[..n];
        let a = Value::from_string(vm.alloc_str(x).unwrap());
        let root = vm.push_root(a);
        for m in 1..=64 - n {
            let y = &right[..m];
            let b = Value::from_string(vm.alloc_str(y).unwrap());
            let a = vm.root_at(root);
            let result = add_strings(&mut vm, a, b).unwrap();
            assert_eq!(vm.format_value(result), format!("{x}{y}"));
        }
        vm.pop_roots(root);
    }
}

#[test]
fn integer_concat_writes_full_pairs_in_both_orders() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    // alloc_str uses UTF-16 for non-ASCII input. Exercise both representations.
    let wide = Value::from_string(vm.alloc_str("café").unwrap());
    assert!(add_strings(&mut vm, wide, Value::from_f64(100.0)).is_none());
    for (text, bytes) in [("", b"".as_slice()), ("café", b"caf\xe9".as_slice())] {
        let s = Value::from_string(vm.alloc_ascii(bytes).unwrap());
        for i in [i32::MIN, -10001, -100, -1, 0, 9, 10, 99, 100, 999, 1000, i32::MAX]
            .into_iter()
            .chain(10000..10100)
        {
            let number = Value::from_f64(if i == 0 { -0.0 } else { f64::from(i) });
            let right = add_strings(&mut vm, s, number).unwrap();
            assert_eq!(vm.format_value(right), format!("{text}{i}"));
            let left = add_strings(&mut vm, number, s).unwrap();
            assert_eq!(vm.format_value(left), format!("{i}{text}"));
        }
        let cursor = vm.state.nursery_ptr;
        for n in [1.5, f64::NAN, f64::INFINITY, 2147483648.0, -2147483649.0] {
            assert!(add_strings(&mut vm, s, Value::from_f64(n)).is_none());
        }
        assert_eq!(vm.state.nursery_ptr, cursor);
    }
}

#[test]
fn short_concat_reuses_both_additions_only_until_heap_sync() {
    let mut vm = Vm::new(crate::vm::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    for (x, y) in [("coffee", " noir"), ("blue", " skies")] {
        let a = Value::from_string(vm.alloc_str(x).unwrap());
        let root = vm.push_root(a);
        let b = Value::from_string(vm.alloc_str(y).unwrap());
        let a = vm.root_at(root);
        let first = add_strings(&mut vm, a, b).unwrap();
        let second = add_strings(&mut vm, first, b).unwrap();
        let cursor = vm.state.nursery_ptr;
        assert_eq!(add_strings(&mut vm, a, b), Some(first));
        assert_eq!(add_strings(&mut vm, first, b), Some(second));
        assert_eq!(vm.state.nursery_ptr, cursor);
        vm.state.gc_stress = 1;
        assert_eq!(add_strings(&mut vm, a, b), None);
        vm.state.gc_stress = 0;
        let reverse = add_strings(&mut vm, b, a).unwrap();
        assert_eq!(vm.format_value(reverse), format!("{y}{x}"));
        let live = vm.push_root(second);
        vm.collect_minor().unwrap();
        assert_eq!(vm.state.concat_keys, [0; 2]);
        assert_eq!(vm.format_value(vm.root_at(live)), format!("{x}{y}{y}"));
        vm.pop_roots(root);
        vm.collect_major().unwrap();
    }
}

#[cfg(feature = "jit")]
#[test]
fn string_ctor_decimal_matches_vm_and_retries_before_allocating() {
    fn attempt(vm: &mut Vm, n: f64) -> Option<Value> {
        let mut out = Value::UNDEFINED.raw();
        let arg = Value::from_f64(n).raw();
        // SAFETY: the single argument and result are live through this non-collecting call.
        let hit = unsafe {
            ibex_try_call_native_fast(
                vm.state.as_ptr(),
                vm.state.cage_base,
                crate::builtin_ids::BuiltinId::StringCtor as u32,
                Value::UNDEFINED.raw(),
                &arg,
                1,
                &mut out,
            )
        };
        (hit != 0).then_some(Value(out))
    }

    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    let base = vm.state.nursery_ptr;
    let end = vm.state.nursery_end;
    let fraction = 1.0 / 3.0;
    assert_eq!(attempt(&mut vm, fraction), None);
    let stubs = [core::ptr::null()];
    vm.state.jit_stubs = stubs.as_ptr();
    vm.state.gc_stress = 1;
    assert_eq!(attempt(&mut vm, fraction), None);
    vm.state.gc_stress = 0;
    vm.state.concat_keys = [1, 2];
    vm.state.str_append_ext_id = 0;
    assert_eq!(attempt(&mut vm, fraction), None);
    vm.state.str_append_ext_id = u32::MAX;
    vm.state.nursery_end = base + 24;
    assert_eq!(attempt(&mut vm, fraction), None);
    vm.state.nursery_end = end;
    for n in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e21,
        1e-6_f64.next_down(),
        -1e-6_f64.next_up(), // 25 bytes with the sign
    ] {
        assert_eq!(attempt(&mut vm, n), None);
    }
    assert_eq!(vm.state.nursery_ptr, base);
    assert_eq!(vm.state.concat_keys, [1, 2]);

    let disabled = std::env::var_os("IBEX_JIT_NO_DECIMAL").is_some();
    if !disabled {
        let full = 1e-6_f64.next_up();
        let expected = crate::string::js_f64_to_string(full);
        assert_eq!(expected.len(), 24);
        vm.state.nursery_end = base + 40;
        let hit = attempt(&mut vm, full).unwrap();
        assert_eq!(vm.state.concat_keys, [0; 2]);
        assert_eq!(vm.state.nursery_ptr, base + 40);
        assert_eq!(attempt(&mut vm, fraction), None);
        assert_eq!(vm.state.nursery_ptr, base + 40);
        vm.state.nursery_end = end;
        assert_eq!(vm.format_value(hit), expected);
    }
    for n in [
        -0.0,
        fraction,
        -fraction,
        1e-6,
        -1e-6,
        1e-6_f64.next_up(),
        1e21_f64.next_down(),
        -1e21_f64.next_down(),
        2_f64.powi(50) + 0.25, // two equidistant shortest decimals
        1_000_000_000_000_000_100.0,
    ] {
        let result = attempt(&mut vm, n);
        // Signed zero still uses the original integer probe.
        if disabled && n != 0.0 {
            assert_eq!(result, None);
        } else {
            assert_eq!(
                vm.format_value(result.unwrap()),
                crate::string::js_f64_to_string(n)
            );
        }
    }
    vm.state.jit_stubs = core::ptr::null();

    let mut small = Vm::new(crate::VmConfig {
        max_heap_bytes: 32 * 1024 * 1024,
        ..Default::default()
    })
    .unwrap();
    small.state.gc_stress = 0;
    small.state.jit_stubs = stubs.as_ptr();
    let before = small.state.nursery_ptr;
    assert_eq!(attempt(&mut small, fraction), None);
    assert_eq!(small.state.nursery_ptr, before);
    small.state.jit_stubs = core::ptr::null();
}

/// Visit a live JIT entry on the VM thread. The callback returns the entry
/// to invoke and whether to publish it for later calls.
///
/// # Safety
/// `state` belongs to the executing VM. The callback may publish immutable
/// host code, and must preserve guest state and keep both entry images alive.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub unsafe fn visit_profiled_entry(
    state: *mut VmState,
    module: u32,
    function: u32,
    generation: u64,
    expected: usize,
    choose: impl FnOnce(&mut dyn core::any::Any) -> Option<(IbexAotFn, bool)>,
) -> Option<IbexAotFn> {
    // SAFETY: this wrapper passes the caller's validated frame and callback unchanged.
    unsafe { visit_profiled_entry_with_heap(state, module, function, generation, expected, |engine, _| choose(engine)) }
}

/// Visit a profiled entry with access to the owning heap's code allocation budget.
///
/// # Safety
/// The caller must meet the safety contract of [`visit_profiled_entry`]. The
/// callback may reserve auxiliary memory but must not trigger collection.
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub unsafe fn visit_profiled_entry_with_heap(
    state: *mut VmState,
    module: u32,
    function: u32,
    generation: u64,
    expected: usize,
    choose: impl FnOnce(&mut dyn core::any::Any, &mut ibex_heap::Heap) -> Option<(IbexAotFn, bool)>,
) -> Option<IbexAotFn> {
    let mut guard = unsafe { crate::slow::vm_from_state(state) };
    let vm: &mut Vm = &mut guard;
    if vm.active_module != module
        || vm.state.cur_module_id != module
        || vm.shapes.shape_generation != generation
    {
        return None;
    }
    let m = vm.modules.get_mut(module as usize)?;
    if vm.state.jit_fns.cast_const() != m.jit_fns.as_ptr() {
        return None;
    }
    let slot = m.jit_fns.get(function as usize)?;
    if slot.map(|f| f as usize) != Some(expected) {
        return None;
    }
    let (entry, replace) = choose(vm.jit_engine_state.as_deref_mut()?, &mut vm.heap)?;
    if replace {
        m.jit_fns[function as usize] = Some(entry);
        vm.state.jit_fns = m.jit_fns.as_mut_ptr();
    }
    Some(entry)
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn suffix_replace_pays_only_on_commit_and_reserves_the_result() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    vm.heap.gc_stress = false;
    vm.state.gc_stress = 0;
    let rx = crate::regexp_js::alloc_regexp(&mut vm, r"1\d{2,}$", "").unwrap();
    let rx = vm.push_root(rx);
    let rep = Value::from_string(vm.alloc_str("!").unwrap());
    let rep = vm.push_root(rep);
    for (text, expected) in [("", ""), ("x11", "x11"), ("111", "!"), ("x111", "x!")] {
        let s = Value::from_string(vm.alloc_str(text).unwrap());
        let src = vm.push_root(s);
        assert!(crate::regexp_es2024::refresh_regexp_proto_clean_epoch(&mut vm));
        let args = [vm.root_at(rx).raw(), vm.root_at(rep).raw()];
        let receiver = vm.root_at(src).raw();
        let mut out = Value::UNDEFINED.raw();
        let attempt = |vm: &mut Vm, out: &mut u64| {
            // SAFETY: all three operands are rooted and this C path cannot collect.
            unsafe { ibex_try_call_native_fast(vm.state.as_ptr(), vm.state.cage_base,
                crate::builtin_ids::BuiltinId::StringReplace as u32, receiver, args.as_ptr(), 2, out) }
        };
        let before = vm.fuel_spent();
        if expected.ends_with('!') {
            let end = vm.state.nursery_end;
            vm.state.nursery_end = vm.state.nursery_ptr;
            assert_eq!(attempt(&mut vm, &mut out), 0);
            vm.state.nursery_end = end;
            assert_eq!(vm.fuel_spent(), before);
            assert_eq!(out, Value::UNDEFINED.raw());
        }
        assert_eq!(attempt(&mut vm, &mut out), 1);
        assert_eq!(vm.fuel_spent() - before, text.len().max(1) as u64);
        assert_eq!(vm.format_value(Value(out)), expected);
        vm.pop_roots(src);
    }
}
