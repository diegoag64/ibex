//! RIP-relative embedded exit side-table ABI & two-phase GC-safe materializer
//! (`LLP 0032.001` §2.2), shared identically across Arm A (`.o`) and Arm B (`--features jit`).
//!
//! Every cold exit (`Deopt`, `LocalBudgetPause`, `CalleeBudgetPause`, `Throw`) in x86-64 compiled
//! code jumps to a single 12-byte RIP-relative trampoline calling `ibex_jit_handle_exit`, replacing
//! hundreds of kilobytes of open-coded per-PC register-materialization stubs.
//!
//! ### GC-Safety Invariant (Two-Phase Materialization)
//! 1. **Phase 1 (Zero allocations, zero GC possible):** Read every non-`VirtualObj` live register
//!    from `JitRegSnapshot` (`ALLOC_GP` + `ALLOC_FP = xmm0..xmm13` + stack spills + `roots_base` +
//!    `fp->closure->upvals` + inline constants) and write NaN-boxed `Value`s directly into GC-traced
//!    `fp->regs[bc_reg]`. Simultaneously read every `VirtualObj` field value into GC-traced
//!    `vm.roots.handles` BEFORE any allocation occurs!
//! 2. **Phase 2 (GC-safe allocation, only when `vobj_len > 0`):** Allocate each `VirtualObj` via
//!    `ibex_slow_new_object_buf` (storing immediately into GC-traced `fp->regs[vobj.bc_reg]`) and
//!    populate slots from `vm.roots.handles` via `ibex_slow_put_own_slot`. On `OutOfMemory`, pop
//!    `vm.roots.handles`, restore `vm->jit_root_sp = roots_base`, and return `DISPATCH_OOM`!
//! 3. **Phase 3 (Restore root SP & dispatch):** Restore `vm->jit_root_sp = roots_base` (after Phase 2
//!    completes so `RootSlot`s remain GC-traced throughout!) and execute the exit kind (`Deopt`,
//!    `LocalBudgetPause`, `CalleeBudgetPause`, or `Throw`).

use crate::abi::{CallFrame, DISPATCH_BUDGET, DISPATCH_OK, DISPATCH_OOM, VmState};
use crate::vm::Vm;
use ibex_value::Value;
use ibex_value::value_core::{
    CANONICAL_NAN_BITS, ETAG_BOOL, ETAG_UNDEFINED, FIRST_TAG_BITS, PTAG_MASK, PTAG_OBJECT,
};

/// Exit kind discriminator packed into `JitExitHeader::kind`.
pub const JIT_EXIT_DEOPT: u8 = 0;
pub const JIT_EXIT_LOCAL_BUDGET: u8 = 1;
pub const JIT_EXIT_CALLEE_BUDGET: u8 = 2;
pub const JIT_EXIT_THROW: u8 = 3;

/// Exit reason discriminator packed into `JitExitHeader::reason` (for eviction hygiene).
pub const JIT_EXIT_REASON_SPEC_GUARD: u8 = 0;
pub const JIT_EXIT_REASON_FUEL: u8 = 1;
pub const JIT_EXIT_REASON_COLD_OP: u8 = 2;
pub const JIT_EXIT_REASON_THROW: u8 = 3;

// @ref LLP 0032.000#2.3 — a recompiled body can have several independent
// guards that fail rarely. Share a bounded allowance across their PCs.
#[cfg(feature = "jit")]
pub(super) fn keep_after_guard(module: &crate::vm::LoadedModule, index: usize) -> bool {
    let misses = u16::MAX - module.jit_hotness[index];
    if misses < 8 {
        return true;
    }
    if !cfg!(all(target_os = "macos", target_arch = "aarch64"))
        || module.jit_evictions[index] != 1
    {
        return false;
    }
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let sites = module.jit_despec_pcs[index].len();
    misses < 8 * sites.min(8) as u16
        && *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_GUARD_GRACE").is_none())
}

/// Location tag packed into `JitExitReg::loc_kind`.
pub const JIT_LOC_GP_REG: u8 = 0;
pub const JIT_LOC_FP_REG: u8 = 1;
pub const JIT_LOC_INT_STACK: u8 = 2;
pub const JIT_LOC_FP_STACK: u8 = 3;
pub const JIT_LOC_ROOT_SLOT: u8 = 4;
pub const JIT_LOC_REMAT_UPVAL: u8 = 5;
pub const JIT_LOC_CONST_U64: u8 = 6;
pub const JIT_LOC_UNDEFINED: u8 = 7;

/// Value representation tag packed into `JitExitReg::repr`.
pub const JIT_REPR_TAGGED: u8 = 0;
pub const JIT_REPR_F64: u8 = 1;
pub const JIT_REPR_I32: u8 = 2;
pub const JIT_REPR_BOOL: u8 = 3;

/// Snapshot of live x86-64 allocatable registers + frame pointers captured by the shared exit stub.
///
/// Matches `crates/ibex-ssa/src/arch/x86_64.rs:48-64`:
/// - `gp[0..5]`  = `[rbx, r8, r9, r10, rcx]` (`ALLOC_GP`)
/// - `fp[0..14]` = `[xmm0..xmm13]` (`ALLOC_FP`, exact 64-bit low lane via `movsd`)
/// - `rbp`       = frame pointer (for `IntStack`/`FpStack` at `[rbp + spill_base_off - idx*8]`)
/// - `roots_base`= `r15` (this frame's `jit_root_stack` window base)
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct JitRegSnapshot {
    pub gp: [u64; 5],
    pub fp: [u64; 14],
    pub rbp: u64,
    pub roots_base: u64,
}

/// Self-describing embedded exit record stored read-only in `Section::Far` of each compiled function.
///
/// Trailing payload immediately after `JitExitHeader` (contiguously in memory):
/// 1. `[JitExitReg; reg_len]`
/// 2. `[JitExitVobj; vobj_len]`
/// 3. `[JitExitVobjSlot; total_vobj_slots]` (sum of `vobj.slot_len`)
/// 4. `[u64; const_len]` (8-byte aligned after headers/entries; referenced by `JIT_LOC_CONST_U64`)
#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct JitExitHeader {
    pub bc_pc: u32,
    pub kind: u8,
    pub reason: u8,
    pub skip_dst_reg: u8,
    pub pad: u8,
    pub spill_base_off: i16,
    pub num_root_slots: u16,
    pub reg_len: u16,
    pub vobj_len: u16,
    pub const_off: u32, // byte offset from start of `JitExitHeader` to `[u64]` const pool (8B aligned)
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct JitExitReg {
    pub bc_reg: u8,
    pub loc_kind: u8,
    pub repr: u8,
    pub pad: u8,
    pub idx: u16,
    pub pad2: u16,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct JitExitVobj {
    pub bc_reg: u8,
    pub pad: u8,
    pub tid: u16,
    pub slot_start: u16,
    pub slot_len: u16,
}

#[repr(C)]
#[derive(Copy, Clone, Debug)]
pub struct JitExitVobjSlot {
    pub slot: u16,
    pub loc_kind: u8,
    pub repr: u8,
    pub idx: u16,
    pub pad: u16,
}

const _: () = {
    assert!(core::mem::size_of::<JitRegSnapshot>() == (5 + 14 + 2) * 8);
    assert!(core::mem::size_of::<JitExitHeader>() == 20);
    assert!(core::mem::size_of::<JitExitReg>() == 8);
    assert!(core::mem::size_of::<JitExitVobj>() == 8);
    assert!(core::mem::size_of::<JitExitVobjSlot>() == 8);
};

#[inline]
#[allow(clippy::too_many_arguments)]
unsafe fn read_raw_loc(
    vm: &Vm,
    fp: *mut CallFrame,
    snap: &JitRegSnapshot,
    hdr: &JitExitHeader,
    const_pool: *const u64,
    loc_kind: u8,
    repr: u8,
    idx: u16,
) -> u64 {
    let raw: u64 = match loc_kind {
        JIT_LOC_GP_REG => snap.gp[(idx as usize).min(4)],
        JIT_LOC_FP_REG => snap.fp[(idx as usize).min(13)],
        JIT_LOC_INT_STACK | JIT_LOC_FP_STACK => {
            let off = (hdr.spill_base_off as isize) - (idx as isize) * 8;
            let addr = (snap.rbp as isize).wrapping_add(off) as *const u64;
            unsafe { core::ptr::read_unaligned(addr) }
        }
        JIT_LOC_ROOT_SLOT => {
            let addr = (snap.roots_base as *const u64).wrapping_add(idx as usize);
            unsafe { *addr }
        }
        JIT_LOC_REMAT_UPVAL => {
            let cl_raw = unsafe { (*fp).closure.raw() };
            if (cl_raw & PTAG_MASK) == PTAG_OBJECT {
                let cl_off = cl_raw as u32 as usize;
                let cage = vm.state.cage_base;
                let sv_ptr = unsafe { cage.add(cl_off + 24 + (idx as usize) * 4) as *const u32 };
                let sv = unsafe { core::ptr::read_unaligned(sv_ptr) };
                return vm.unpack_small_value(ibex_value::SmallValue(sv)).raw();
            }
            return ETAG_UNDEFINED;
        }
        JIT_LOC_CONST_U64 => unsafe { *const_pool.add(idx as usize) },
        _ => return ETAG_UNDEFINED,
    };
    match repr {
        JIT_REPR_TAGGED => raw,
        JIT_REPR_F64 => {
            if raw >= FIRST_TAG_BITS {
                CANONICAL_NAN_BITS
            } else {
                raw
            }
        }
        JIT_REPR_I32 => (raw as i32 as f64).to_bits(),
        JIT_REPR_BOOL => ETAG_BOOL | (raw & 1),
        _ => raw,
    }
}

/// Shared two-phase GC-safe exit handler called by all RIP-relative exit trampolines
/// (`LLP 0032.001` §2.2).
#[allow(clippy::missing_safety_doc)]
#[cfg_attr(feature = "ssa-abi", unsafe(no_mangle))]
pub unsafe extern "C" fn ibex_jit_handle_exit(
    state: *mut VmState,
    fp: *mut CallFrame,
    entry_ptr: *const JitExitHeader,
    snap_ptr: *const JitRegSnapshot,
    out_ret: *mut u64,
) -> i32 {
    let hdr = unsafe { *entry_ptr };
    let snap = unsafe { *snap_ptr };
    let base_bytes = entry_ptr as *const u8;
    let regs_slice = unsafe {
        core::slice::from_raw_parts(
            base_bytes.add(core::mem::size_of::<JitExitHeader>()) as *const JitExitReg,
            hdr.reg_len as usize,
        )
    };
    let vobjs_off = core::mem::size_of::<JitExitHeader>()
        + (hdr.reg_len as usize) * core::mem::size_of::<JitExitReg>();
    let vobjs_slice = unsafe {
        core::slice::from_raw_parts(
            base_bytes.add(vobjs_off) as *const JitExitVobj,
            hdr.vobj_len as usize,
        )
    };
    let vslots_off = vobjs_off + (hdr.vobj_len as usize) * core::mem::size_of::<JitExitVobj>();
    let vslots_ptr = unsafe { base_bytes.add(vslots_off) as *const JitExitVobjSlot };
    let const_pool = unsafe { base_bytes.add(hdr.const_off as usize) as *const u64 };

    // Phase 1 (Zero allocation, zero GC possible):
    // Materialize every non-VirtualObj register directly into GC-traced `fp->regs[bc_reg]`,
    // and copy every VirtualObj slot value into GC-traced `vm.roots.handles` BEFORE allocating!
    {
        let mut vm = unsafe { crate::slow::vm_from_state(state) };
        let regs_ptr = unsafe { (*fp).regs };
        for r in regs_slice {
            if hdr.kind == JIT_EXIT_CALLEE_BUDGET && r.bc_reg == hdr.skip_dst_reg {
                continue;
            }
            let val = unsafe {
                read_raw_loc(
                    &vm,
                    fp,
                    &snap,
                    &hdr,
                    const_pool,
                    r.loc_kind,
                    r.repr,
                    r.idx,
                )
            };
            unsafe { *regs_ptr.add(r.bc_reg as usize) = val };
        }

        // Phase 2 (GC-safe allocation, only when `vobj_len > 0` and not Throw):
        if !vobjs_slice.is_empty() {
            if hdr.kind == JIT_EXIT_THROW {
                for vo in vobjs_slice {
                    unsafe { *regs_ptr.add(vo.bc_reg as usize) = ETAG_UNDEFINED };
                }
            } else {
                let saved = vm.roots.handles.len();
                // Read ALL VirtualObj slot values from `snap` BEFORE any allocation can trigger GC!
                for vo in vobjs_slice {
                    for si in 0..(vo.slot_len as usize) {
                        let sl = unsafe { *vslots_ptr.add((vo.slot_start as usize) + si) };
                        let sval = unsafe {
                            read_raw_loc(
                                &vm,
                                fp,
                                &snap,
                                &hdr,
                                const_pool,
                                sl.loc_kind,
                                sl.repr,
                                sl.idx,
                            )
                        };
                        vm.push_root(Value(sval));
                    }
                }
                let mut h_cursor = saved;
                for vo in vobjs_slice {
                    vm.state.fp = fp;
                    let obj_val = match materialize_vobj_buf(&mut vm, vo.tid) {
                        Ok(v) => v,
                        Err(()) => {
                            vm.pop_roots(saved);
                            if hdr.num_root_slots > 0 {
                                vm.state.jit_root_sp = snap.roots_base as *mut u64;
                            }
                            vm.state.status = DISPATCH_OOM;
                            return DISPATCH_OOM;
                        }
                    };
                    // Store immediately into GC-traced `fp->regs[vo.bc_reg]`!
                    let regs_live = unsafe { (*fp).regs };
                    unsafe { *regs_live.add(vo.bc_reg as usize) = obj_val.raw() };
                    for si in 0..(vo.slot_len as usize) {
                        let sl = unsafe { *vslots_ptr.add((vo.slot_start as usize) + si) };
                        let sval = vm.root_at(h_cursor);
                        h_cursor += 1;
                        let cur_obj = Value(unsafe { *(*fp).regs.add(vo.bc_reg as usize) });
                        if put_vobj_own_slot(&mut vm, cur_obj, sl.slot, sval).is_err() {
                            vm.pop_roots(saved);
                            if hdr.num_root_slots > 0 {
                                vm.state.jit_root_sp = snap.roots_base as *mut u64;
                            }
                            vm.state.status = DISPATCH_OOM;
                            return DISPATCH_OOM;
                        }
                    }
                }
                vm.pop_roots(saved);
            }
        }

        // Phase 3: Restore `vm->jit_root_sp = roots_base` AFTER all Phase 2 allocations!
        if hdr.num_root_slots > 0 {
            vm.state.jit_root_sp = snap.roots_base as *mut u64;
        }

        if hdr.kind == JIT_EXIT_LOCAL_BUDGET {
            let fn_id = unsafe { (*fp).fn_id };
            let fm = unsafe { &*vm.state.funcs.add(fn_id as usize) };
            vm.state.paused_regs = unsafe { (*fp).regs };
            vm.state.paused_ics = fm.ics;
            vm.state.cur_ip = unsafe { fm.code.add(hdr.bc_pc as usize) };
            vm.state.fuel_budget_left = 0;
            vm.state.status = DISPATCH_BUDGET;
            return DISPATCH_BUDGET;
        }
        if hdr.kind == JIT_EXIT_CALLEE_BUDGET {
            return DISPATCH_BUDGET;
        }
        // `vm` (`SlowEntryGuard`) drops cleanly here before entering `deopt`/`throw`!
    }

    match hdr.kind {
        JIT_EXIT_DEOPT => unsafe {
            crate::jit_rt::ibex_jit_deopt_to_interp_with_reason(
                state,
                fp,
                hdr.bc_pc,
                hdr.reason,
                out_ret,
            )
        },
        JIT_EXIT_THROW => unsafe {
            crate::jit_rt::ibex_jit_throw_to_interp(state, fp, hdr.bc_pc, out_ret)
        },
        _ => DISPATCH_OK,
    }
}

/// Allocate an ordinary object from template `tid` inside `ibex_jit_handle_exit` Phase 2
/// (mirrors `ibex_slow_new_object_buf` in `slow.rs:535-565`).
fn materialize_vobj_buf(vm: &mut Vm, tid: u16) -> Result<Value, ()> {
    vm.ensure_obj_template(tid).map_err(|_| ())?;
    let mid = vm.active_module as usize;
    let entry = vm.modules[mid].obj_tmpls[tid as usize];
    let proto = vm.roots.intrinsics.object_proto;
    let ptr = crate::object::alloc_object_with_proto(vm, proto, entry.inline_cap).map_err(|_| ())?;
    unsafe {
        let raw = vm.heap.ptr_to_raw(ptr);
        let obj = raw as *mut ibex_heap::ObjectCell;
        (*obj).header.extra = entry.shape_id;
        let dst = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<ibex_heap::ObjectCell>()) as *mut ibex_value::SmallValue,
            entry.inline_cap as usize,
        );
        let src = &vm.roots.obj_tmpl_slots[mid][tid as usize];
        dst.copy_from_slice(src);
    }
    if !vm.heap.is_nursery(ptr) {
        vm.heap.remember_container(ptr);
    }
    Ok(Value::from_object(ptr))
}

/// Store a materialized `VirtualObj` slot into `obj` during Phase 2 (`write_own_slot`).
fn put_vobj_own_slot(vm: &mut Vm, obj: Value, slot: u16, val: Value) -> Result<(), ()> {
    let Some(ptr) = obj.as_ptr().filter(|_| obj.is_object()) else {
        return Ok(());
    };
    crate::object::write_own_slot(vm, ptr, slot as u32, val).map_err(|_| ())
}

#[test]
fn only_compiled_code_needs_the_exit_table() {
    use crate::jit_rt::{ensure_jit_root_stack, jit_helper_table};
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    assert_eq!(vm.state.jit_helpers.is_null(), !cfg!(feature = "ssa-abi"));
    assert!(vm.roots.jit_root_stack.is_empty());
    ensure_jit_root_stack(&mut vm);
    assert_eq!(vm.state.jit_helpers, jit_helper_table());
    assert!(!vm.state.jit_root_sp.is_null());
}

#[cfg(all(test, feature = "jit"))]
#[test]
fn recompiled_guards_share_a_bounded_miss_count() {
    let mut vm = Vm::new(crate::VmConfig::default()).unwrap();
    let code = ibex_compile::compile_source("1", &Default::default()).unwrap();
    let id = vm.load_module_id(code).unwrap();
    let m = &mut vm.modules[id as usize];
    let enabled = cfg!(all(target_os = "macos", target_arch = "aarch64"))
        && std::env::var_os("IBEX_JIT_NO_ARM_GUARD_GRACE").is_none();
    for evictions in 0..=2 {
        m.jit_evictions[0] = evictions;
        for (sites, allowance) in [(0, 8), (1, 8), (2, 16), (5, 40), (8, 64), (9, 64)] {
            m.jit_despec_pcs[0] = (0..sites).collect();
            let limit = if enabled && evictions == 1 { allowance } else { 8 };
            for misses in [0, 7, 8, limit - 1, limit, 64, u16::MAX] {
                m.jit_hotness[0] = u16::MAX - misses;
                assert_eq!(
                    keep_after_guard(m, 0),
                    misses < limit,
                    "{evictions} evictions, {sites} sites, {misses} misses"
                );
            }
        }
    }
}
