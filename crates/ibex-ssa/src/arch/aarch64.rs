//! Direct AArch64 (ARM64) machine-code backend (`LLP 0029` Phase 2 — Apple Silicon `darwin/arm64`
//! & Linux `aarch64` compatible, zero external assembler!).
//!
//! Calling convention (AAPCS64, exact `IbexAotFn` signature):
//!   `extern "C" fn(vm: *mut VmState [x0], fp: *mut CallFrame [x1], out_ret: *mut u64 [x2]) -> i32 [w0]`
//! Pinned callee-saved registers:
//! - `x19` = `vm: *mut VmState`
//! - `x20` = `fp: *mut CallFrame`
//! - `x21` = `cage: *mut u8`
//! - `x22` = `root_base: *mut u64` (`jit_root_stack` window)
//! - `x23` = `out_ret: *mut u64`
//! - `x24..=x28` = `ALLOC_GP[0..5]` (ALL 5 allocatable GP registers are CALLEE-SAVED on ARM64 — zero caller-save spills across helpers!)
//! - `d8..=d13` = `ALLOC_FP[0..6]` (ALL 6 allocatable FP registers are CALLEE-SAVED on ARM64!)
//! - `x9..=x15` = scratch GP registers (`SCR0=x9, SCR1=x10, SCR2=x11, SCR3=x12`)
//! - `d0, d1` = scratch FP registers (`F_SCR0=d0, F_SCR1=d1`)
use super::aarch64_enc::{
    ALLOC_FP, ALLOC_GP, Arm64Asm, ArmCond, D_SCR0, D_SCR1, X_CAGE, X_FP, X_FP_REG, X_FP_REGS,
    X_LR, X_OUT, X_ROOTS, X_SCR0, X_SCR1, X_SCR2, X_SCR3, X_SP, X_TMP, X_VM, X_ZR,
};
use super::{CodeBuf, CompiledCode, Label, Section, TargetArch};
use crate::abi::*;
use crate::hir::{CmpOp, HirFunction, HirInst, HirOp, InstId, IntBinOp, NumBinOp, Repr, Terminator, ValId};
use crate::lir::{LirFunction, Loc, ParMove, resolve_parcopy};
use ibex_vm::jit_rt::JitHelperId;

#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod packed;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod numeric;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod products;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod stencil;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod bilinear;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
pub(crate) mod regexp;
#[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
pub(crate) mod filter;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
pub(crate) mod call;
#[cfg(all(feature = "jit", target_arch = "aarch64", target_os = "macos"))]
pub(crate) mod forward;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod indexed;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
pub(crate) mod fields;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod iteration;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod compare;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod distance;
mod exit;
#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
mod slot;
mod type_test;
mod typed;
mod math;
#[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
mod predicate;

pub(crate) fn packed_doubles() -> bool {
    static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(all(unix, feature = "jit", target_arch = "aarch64"))
        && *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_ARM_DOUBLES").is_none())
}

#[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
thread_local! {
    static EQ_EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[derive(Clone, Copy)]
enum StoreSource {
    Gp(u32),
    Fp(u32),
}

struct Arm64Emitter<'a> {
    hir: &'a HirFunction,
    lir: &'a LirFunction,
    buf: CodeBuf,
    bb_labels: Vec<Label>,
    deopt_stubs: Vec<exit::ExitLabels>,
    frame_bytes: u32,
    saved: exit::SavedPairs,
    forward_loads: bool,
    last_store: Option<(ValId, StoreSource, (usize, usize))>,
    use_jscvt: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    result_branch: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    cold_calls: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    indexed_calls: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    direct_stores: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    iterators: bool,
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    boxes_first: bool,
    #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
    copy_uses: Option<Vec<u32>>,
}

/// Emit AArch64 machine code (`use_jscvt = true` emits ARMv8.3 `FJCVTZS` for Apple Silicon).
pub fn emit_aarch64(
    hir: &HirFunction,
    lir: &LirFunction,
    use_jscvt: bool,
) -> Result<CompiledCode, String> {
    // No ARM64 exit stub can reconstruct a sunk allocation yet.
    if hir.insts.iter().any(|i| matches!(i.op, HirOp::VirtualObj { .. })) {
        return Err("aarch64 cannot materialize virtual objects on exit".into());
    }
    let mut buf = CodeBuf::new();
    let bb_labels: Vec<Label> = (0..hir.blocks.len()).map(|_| buf.new_label()).collect();
    let total_spills = (lir.num_int_stack as u32) + (lir.num_fp_stack as u32);
    let frame_bytes = (32 + total_spills * 8 + 15) & !15;
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    let result_branch = crate::build_cfg::rebuild::branches_on_result(hir);
    let mut em = Arm64Emitter {
        hir,
        lir,
        buf,
        bb_labels,
        deopt_stubs: vec![exit::ExitLabels::default(); hir.deopts.len()],
        frame_bytes,
        saved: exit::SavedPairs::new(&lir.val_loc, lir.used_fp_mask),
        forward_loads: std::env::var_os("IBEX_JIT_NO_REG_FORWARD").is_none(),
        last_store: None,
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        copy_uses: None,
        use_jscvt,
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        boxes_first: super::prefer_boxed_fields(hir),
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        direct_stores: slot::enabled() && !hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::ChargeCallFuel { .. })),
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        iterators: hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::IterNext { .. }))
            && std::env::var_os("IBEX_JIT_NO_ARM_ITERATORS").is_none(),
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        indexed_calls: indexed::adds_call_result(hir),
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        result_branch,
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        cold_calls: std::env::var_os("IBEX_JIT_NO_ARM_COLD").is_none()
            && (result_branch || indexed::reads_call_result(hir)
                || hir.factory_loop && crate::build_calls::nested_calls(hir)
                // @ref LLP 0032.002#2.1 — saved calls in construction and collection loops.
                || cfg!(target_os = "macos") && (crate::build_calls::returns_derived_record(hir)
                    || hir.repeated_methods
                    || hir.num_ics >= 4 && crate::build_calls::repeated_collection_reads(hir))
                || crate::build_cfg::compares_records(hir)
                || crate::build_cfg::updates_fields(hir) || crate::build_cfg::rebuilds_pair(hir)
                || packed_doubles() && hir.insts.iter().any(|i| matches!(i.op, HirOp::StorePackedDoubleElem { .. }))),
    };
    em.emit_prologue();
    #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
    em.try_product_entry();
    let nullish = type_test::nullish_branches(hir);
    for bi in 0..hir.blocks.len() {
        em.emit_block(bi, nullish.get(bi).copied().flatten())?;
    }
    let deopt_stubs = em.emit_all_deopt_stubs();
    let (bytes, hot_len) = em.buf.finish()?;
    Ok(CompiledCode {
        arch: TargetArch::Aarch64,
        fn_id: hir.fn_id,
        bytes,
        hot_len,
        num_root_slots: lir.num_root_slots,
        deopt_stubs,
    })
}

// @ref LLP 0029#3.3 — JS ToInt32, including stores with a live data address in X_SCR2.
// Input D_SCR0, zero-extended output X_SCR0. No calls, exits or safepoints.
fn emit_to_int32(a: &mut Arm64Asm<'_>, use_jscvt: bool) {
    if use_jscvt {
        a.fjcvtzs_w_d(X_SCR0, D_SCR0);
        return;
    }
    let large = a.buf.new_label();
    let narrow = a.buf.new_label();
    let done = a.buf.new_label();
    // Exact positive powers of two need only the high halfword of a double.
    let power = |exponent: i32| ((1023 + exponent) as u16) << 4;
    a.fabs_d(D_SCR1, D_SCR0);
    a.fmov_x_d(X_SCR1, D_SCR1);
    a.movz_x(X_TMP, power(63), 48);
    a.cmp_x(X_SCR1, X_TMP);
    a.b_cond(ArmCond::Cs, large);
    a.buf.bind(narrow);
    a.fcvtzs_x_d(X_SCR0, D_SCR0);
    a.mov_w(X_SCR0, X_SCR0);
    a.buf.bind(done);

    a.buf.set_section(Section::Far);
    a.buf.bind(large);
    // The unsigned magnitude bits also place infinity and NaNs above 2^84.
    // From 2^84 onward every finite double is a multiple of 2^32.
    a.movz_x(X_TMP, power(84), 48);
    a.cmp_x(X_SCR1, X_TMP);
    a.mov_w(X_SCR0, X_ZR);
    a.b_cond(ArmCond::Cs, done);
    // Here x is integral. Keep the fractional part of x / 2^32, using floor
    // for a nonnegative remainder even for negative x. All steps are exact.
    a.movz_x(X_TMP, power(-32), 48);
    a.fmov_d_x(D_SCR1, X_TMP);
    a.fmul_d(D_SCR0, D_SCR0, D_SCR1);
    a.frintm_d(D_SCR1, D_SCR0);
    a.fsub_d(D_SCR0, D_SCR0, D_SCR1);
    a.movz_x(X_TMP, power(32), 48);
    a.fmov_d_x(D_SCR1, X_TMP);
    a.fmul_d(D_SCR0, D_SCR0, D_SCR1);
    a.b(narrow);
    a.buf.set_section(Section::Hot);
}

impl<'a> Arm64Emitter<'a> {
    fn emit_prologue(&mut self) {
        let nroots = self.lir.num_root_slots as u32;
        let frame_bytes = self.frame_bytes;
        let mut a = Arm64Asm::new(&mut self.buf);
        self.saved.enter(&mut a, frame_bytes);
        a.mov_x(X_VM, 0);
        a.mov_x(X_FP, 1);
        a.mov_x(X_OUT, 2);
        a.ldr_x(X_CAGE, X_VM, VM_OFF_CAGE_BASE as u32);
        if nroots > 0 {
            a.ldr_x(X_ROOTS, X_VM, VM_OFF_JIT_ROOT_SP as u32);
            let need = nroots * 8;
            a.add_x_imm(X_SCR0, X_ROOTS, need);
            a.ldr_x(X_SCR1, X_VM, VM_OFF_JIT_ROOT_END as u32);
            a.cmp_x(X_SCR0, X_SCR1);
            // @ref LLP 0032.003#2.3 — the entry registers are still intact.
            let overflow = a.buf.new_label();
            a.b_cond(ArmCond::Hi, overflow);
            a.buf.set_section(Section::Far);
            a.buf.bind(overflow);
            a.mov_x(0, X_VM);
            a.mov_x(1, X_FP);
            a.mov_imm64(2, self.hir.entry_bc_pc as u64);
            a.mov_x(3, X_OUT);
            self.emit_call_helper(JitHelperId::DeoptToInterp);
            self.restore_frame();
            self.buf.set_section(Section::Hot);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.str_x(X_SCR0, X_VM, VM_OFF_JIT_ROOT_SP as u32);
            a.mov_imm64(X_SCR1, VAL_ETAG_UNDEFINED);
            // @ref LLP 0029#3.1 — STP accepts pair offsets through 504 bytes.
            let pairs = (nroots / 2).min(32);
            for i in 0..pairs {
                a.stp_x(X_SCR1, X_SCR1, X_ROOTS, i * 16);
            }
            for s in pairs * 2..nroots {
                a.str_x(X_SCR1, X_ROOTS, s * 8);
            }
        }
    }

    // @ref LLP 0032.002#2.2 — no intervening instruction or label. The store
    // of the tagged value can use X_TMP for addressing, but preserves X_SCR2.
    fn checked_address(&self, obj: ValId) -> Option<u32> {
        if !matches!(self.adjacent_store(obj), Some(StoreSource::Gp(X_SCR0)))
            || !matches!(self.hir.inst(obj).op, HirOp::GuardObjShape { .. })
        {
            return None;
        }
        #[cfg(all(test, unix, feature = "jit", target_arch = "aarch64"))]
        fields::EMITTED.set(fields::EMITTED.get() | 128);
        Some(X_SCR2)
    }

    fn load_field_bits(&mut self, obj: ValId, slot: u16, overflow: Option<Label>) {
        let address = self.checked_address(obj).unwrap_or_else(|| {
            self.load_gp(X_SCR0, obj);
            Arm64Asm::new(&mut self.buf).add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
            X_SCR0
        });
        let mut a = Arm64Asm::new(&mut self.buf);
        let (base, offset) = if let Some(miss) = overflow {
            a.ldr_w(X_SCR0, address, OBJ_OFF_OVERFLOW as u32);
            a.cbz_w(X_SCR0, miss);
            a.add_x(X_SCR0, X_CAGE, X_SCR0);
            a.ldr_w(X_SCR1, X_SCR0, SVA_OFF_LEN as u32);
            a.cmp_w_const(X_SCR1, X_SCR2, u32::from(slot));
            a.b_cond(ArmCond::Ls, miss);
            (X_SCR0, SVA_OFF_DATA)
        } else {
            (address, OBJ_OFF_SLOTS)
        };
        a.ldr_w(X_SCR0, base, offset as u32 + 4 * u32::from(slot));
    }

    // @ref LLP 0032.002#2.2 — always store the value, including any traced root.
    // A call changes the offset. A bound label changes the cursor even at the same offset.
    fn adjacent_store(&self, v: ValId) -> Option<StoreSource> {
        let (stored, src, cursor) = self.last_store?;
        (v == stored && self.buf.active == Section::Hot && cursor == self.buf.hot_cursor())
            .then_some(src)
    }

    fn load_gp(&mut self, dst: u32, v: ValId) {
        if let Some(StoreSource::Gp(src)) = self.adjacent_store(v) {
            Arm64Asm::new(&mut self.buf).mov_x(dst, src);
            return;
        }
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as u32;
        let mut a = Arm64Asm::new(&mut self.buf);
        match loc {
            Loc::GpReg(r) => a.mov_x(dst, ALLOC_GP[r as usize]),
            Loc::RootSlot(s) => a.ldr_x(dst, X_ROOTS, (s as u32) * 8),
            Loc::IntStack(s) => a.ldr_x(dst, X_SP, 16 + (s as u32) * 8),
            Loc::FpReg(r) => a.fmov_x_d(dst, ALLOC_FP[r as usize]),
            Loc::FpStack(s) => a.ldr_x(dst, X_SP, 16 + (nis + s as u32) * 8),
            Loc::RematUpval(_) | Loc::None => a.mov_imm64(dst, VAL_ETAG_UNDEFINED),
        }
    }

    fn store_gp(&mut self, v: ValId, src: u32) {
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as u32;
        let mut a = Arm64Asm::new(&mut self.buf);
        match loc {
            Loc::GpReg(r) => a.mov_x(ALLOC_GP[r as usize], src),
            Loc::RootSlot(s) => a.str_x(src, X_ROOTS, (s as u32) * 8),
            Loc::IntStack(s) => a.str_x(src, X_SP, 16 + (s as u32) * 8),
            Loc::FpReg(r) => a.fmov_d_x(ALLOC_FP[r as usize], src),
            Loc::FpStack(s) => a.str_x(src, X_SP, 16 + (nis + s as u32) * 8),
            Loc::RematUpval(_) | Loc::None => return,
        }
        // A large store offset may have used X_TMP to form the address.
        if self.forward_loads && self.buf.active == Section::Hot && src != X_TMP {
            self.last_store = Some((v, StoreSource::Gp(src), self.buf.hot_cursor()));
        }
    }

    fn load_fp(&mut self, dst: u32, v: ValId) {
        if let Some(StoreSource::Fp(src)) = self.adjacent_store(v) {
            Arm64Asm::new(&mut self.buf).fmov_d(dst, src);
            return;
        }
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as u32;
        let mut a = Arm64Asm::new(&mut self.buf);
        match loc {
            Loc::FpReg(r) => a.fmov_d(dst, ALLOC_FP[r as usize]),
            Loc::FpStack(s) => a.ldr_d(dst, X_SP, 16 + (nis + s as u32) * 8),
            Loc::GpReg(r) => a.fmov_d_x(dst, ALLOC_GP[r as usize]),
            Loc::RootSlot(s) => a.ldr_d(dst, X_ROOTS, (s as u32) * 8),
            Loc::IntStack(s) => a.ldr_d(dst, X_SP, 16 + (s as u32) * 8),
            Loc::RematUpval(_) | Loc::None => {}
        }
    }

    fn store_fp(&mut self, v: ValId, src: u32) {
        let loc = self.lir.val_loc[v.0 as usize];
        let nis = self.lir.num_int_stack as u32;
        let mut a = Arm64Asm::new(&mut self.buf);
        match loc {
            Loc::FpReg(r) => a.fmov_d(ALLOC_FP[r as usize], src),
            Loc::FpStack(s) => a.str_d(src, X_SP, 16 + (nis + s as u32) * 8),
            Loc::GpReg(r) => a.fmov_x_d(ALLOC_GP[r as usize], src),
            Loc::RootSlot(s) => a.str_d(src, X_ROOTS, (s as u32) * 8),
            Loc::IntStack(s) => a.str_d(src, X_SP, 16 + (s as u32) * 8),
            Loc::RematUpval(_) | Loc::None => return,
        }
        if self.forward_loads && self.buf.active == Section::Hot {
            self.last_store = Some((v, StoreSource::Fp(src), self.buf.hot_cursor()));
        }
    }

    fn emit_call_helper(&mut self, id: JitHelperId) {
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_x(X_TMP, X_VM, VM_OFF_JIT_HELPERS as u32);
        a.ldr_x(X_TMP, X_TMP, ((id as usize) * 8) as u32);
        a.blr(X_TMP);
        a.ldr_x(X_CAGE, X_VM, VM_OFF_CAGE_BASE as u32);
    }

    fn emit_edge_moves(&mut self, target_bb: usize, args: &[ValId]) {
        let params = &self.hir.blocks[target_bb].params;
        let nis = self.lir.num_int_stack as u32;
        let pairs: Vec<(Loc, Loc)> = params
            .iter()
            .zip(args.iter())
            .map(|(&p, &arg)| (self.lir.val_loc[p.0 as usize], self.lir.val_loc[arg.0 as usize]))
            .collect();
        for mv in resolve_parcopy(&pairs) {
            let mut a = Arm64Asm::new(&mut self.buf);
            match mv {
                ParMove::Copy { dst, src } => match (dst, src) {
                    (Loc::GpReg(d), Loc::GpReg(s)) => a.mov_x(ALLOC_GP[d as usize], ALLOC_GP[s as usize]),
                    (Loc::FpReg(d), Loc::FpReg(s)) => a.fmov_d(ALLOC_FP[d as usize], ALLOC_FP[s as usize]),
                    (Loc::FpReg(d), Loc::FpStack(s)) => a.ldr_d(ALLOC_FP[d as usize], X_SP, 16 + (nis + s as u32) * 8),
                    (Loc::FpStack(d), Loc::FpReg(s)) => a.str_d(ALLOC_FP[s as usize], X_SP, 16 + (nis + d as u32) * 8),
                    _ => {
                        match src {
                            Loc::GpReg(s) => a.mov_x(X_SCR0, ALLOC_GP[s as usize]),
                            Loc::RootSlot(s) => a.ldr_x(X_SCR0, X_ROOTS, (s as u32) * 8),
                            Loc::IntStack(s) => a.ldr_x(X_SCR0, X_SP, 16 + (s as u32) * 8),
                            Loc::FpStack(s) => a.ldr_x(X_SCR0, X_SP, 16 + (nis + s as u32) * 8),
                            _ => {}
                        }
                        match dst {
                            Loc::GpReg(d) => a.mov_x(ALLOC_GP[d as usize], X_SCR0),
                            Loc::RootSlot(d) => a.str_x(X_SCR0, X_ROOTS, (d as u32) * 8),
                            Loc::IntStack(d) => a.str_x(X_SCR0, X_SP, 16 + (d as u32) * 8),
                            Loc::FpStack(d) => a.str_x(X_SCR0, X_SP, 16 + (nis + d as u32) * 8),
                            _ => {}
                        }
                    }
                },
                ParMove::SaveToScratch { src, is_fp } => {
                    if is_fp {
                        match src {
                            Loc::FpReg(r) => a.fmov_d(D_SCR1, ALLOC_FP[r as usize]),
                            Loc::FpStack(s) => a.ldr_d(D_SCR1, X_SP, 16 + (nis + s as u32) * 8),
                            _ => {}
                        }
                    } else {
                        match src {
                            Loc::GpReg(r) => a.mov_x(X_SCR1, ALLOC_GP[r as usize]),
                            Loc::RootSlot(s) => a.ldr_x(X_SCR1, X_ROOTS, (s as u32) * 8),
                            Loc::IntStack(s) => a.ldr_x(X_SCR1, X_SP, 16 + (s as u32) * 8),
                            _ => {}
                        }
                    }
                }
                ParMove::RestoreFromScratch { dst, is_fp } => {
                    if is_fp {
                        match dst {
                            Loc::FpReg(r) => a.fmov_d(ALLOC_FP[r as usize], D_SCR1),
                            Loc::FpStack(s) => a.str_d(D_SCR1, X_SP, 16 + (nis + s as u32) * 8),
                            _ => {}
                        }
                    } else {
                        match dst {
                            Loc::GpReg(r) => a.mov_x(ALLOC_GP[r as usize], X_SCR1),
                            Loc::RootSlot(s) => a.str_x(X_SCR1, X_ROOTS, (s as u32) * 8),
                            Loc::IntStack(s) => a.str_x(X_SCR1, X_SP, 16 + (s as u32) * 8),
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    fn guard_native(&mut self, callee: u32, builtin_id: u32, miss: Label) {
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(callee, X_SCR2, VAL_PTAG_OBJECT);
        a.b_cond(ArmCond::Ne, miss);
        a.add_x_uxtw(X_SCR2, X_CAGE, callee);
        a.ldrb_w(X_SCR1, X_SCR2, 0);
        a.cmp_w_imm(X_SCR1, CELL_NATIVE_FN as u32);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(X_SCR1, X_SCR2, 4);
        a.mov_imm64(X_SCR3, u64::from(builtin_id));
        a.cmp_w(X_SCR1, X_SCR3);
        a.b_cond(ArmCond::Ne, miss);
    }

    fn materialize_val_to_scr0(&mut self, v: ValId) {
        let ty = self.hir.val_ty(v);
        match ty.repr {
            Repr::Tagged => self.load_gp(X_SCR0, v),
            Repr::F64 => {
                self.load_fp(D_SCR0, v);
                let ok = self.buf.new_label();
                let mut a = Arm64Asm::new(&mut self.buf);
                a.fmov_x_d(X_SCR0, D_SCR0);
                a.mov_imm64(X_SCR1, VAL_FIRST_TAG_BITS);
                a.cmp_x(X_SCR0, X_SCR1);
                a.b_cond(ArmCond::Cc, ok);
                a.mov_imm64(X_SCR0, VAL_CANONICAL_NAN);
                a.buf.bind(ok);
            }
            Repr::I32 => {
                self.load_gp(X_SCR0, v);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.scvtf_d_w(D_SCR0, X_SCR0);
                a.fmov_x_d(X_SCR0, D_SCR0);
            }
            Repr::Bool => {
                self.load_gp(X_SCR0, v);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.mov_imm64(X_SCR1, 1);
                a.and_w(X_SCR0, X_SCR0, X_SCR1);
                a.mov_imm64(X_SCR1, VAL_ETAG_FALSE);
                a.orr_x(X_SCR0, X_SCR0, X_SCR1);
            }
            Repr::RawPtr | Repr::Void => {
                Arm64Asm::new(&mut self.buf).mov_imm64(X_SCR0, VAL_ETAG_UNDEFINED);
            }
        }
    }

    // SCR0 comes from a 32-bit load, so bits 32..47 are already clear.
    fn emit_unpack_sv_scr0(&mut self, miss: Option<Label>) {
        let lbl_far = self.buf.new_label();
        // @ref LLP 0032.001#2.3 — the low tag selects the high pointer bits.
        const {
            assert!(SV_TAG_MASK == 7 && SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
            assert!(VAL_PTAG_OBJECT == (!0u64 << 49));
            assert!(VAL_PTAG_STRING == (!1u64 << 49));
        }
        let non_pointer = self.buf.new_label();
        let non_object = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        {
            let mut a = Arm64Asm::new(&mut self.buf);
            a.and_w_low_three(X_SCR1, X_SCR0);
            a.cbnz_w(X_SCR1, non_object);
            a.movk_x(X_SCR0, (VAL_PTAG_OBJECT >> 48) as u16, 48);

            a.buf.set_section(Section::Far);
            a.buf.bind(non_object);
            // Checked reads defer holes, BigInts, symbols and host capabilities.
            // None can be an object. Reuse the tag that sent us here.
            if let Some(miss) = miss {
                const { assert!(SV_EMPTY_BITS & SV_TAG_MASK != SV_TAG_OBJECT) }
                a.cmp_w_imm(X_SCR0, SV_EMPTY_BITS);
                a.b_cond(ArmCond::Eq, miss);
                for tag in [ibex_value::value_core::STAG_BIGINT, SV_TAG_SYM_OR_CAP] {
                    a.cmp_w_imm(X_SCR1, tag);
                    a.b_cond(ArmCond::Eq, miss);
                }
            }
            a.cmp_w_imm(X_SCR1, SV_TAG_STRING);
            a.b_cond(ArmCond::Ne, non_pointer);
            a.eor_w(X_SCR0, X_SCR0, X_SCR1);
            a.movk_x(X_SCR0, (VAL_PTAG_STRING >> 48) as u16, 48);
            a.b(lbl_done);
            a.buf.bind(non_pointer);
            a.cmp_w_imm(X_SCR1, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, lbl_far);
            a.asr_w_imm(X_SCR0, X_SCR0, 3);
            a.scvtf_d_w(D_SCR0, X_SCR0);
            a.fmov_x_d(X_SCR0, D_SCR0);
            a.b(lbl_done);

            a.buf.bind(lbl_far);
            let lbl_not_bd = a.buf.new_label();
            let lbl_imm = a.buf.new_label();
            a.cmp_w_imm(X_SCR1, SV_TAG_BOXED_DOUBLE);
            a.b_cond(ArmCond::Ne, lbl_not_bd);
            a.mov_imm64(X_SCR2, (!7u32) as u64);
            a.and_w(X_SCR0, X_SCR0, X_SCR2);
            a.add_x(X_SCR0, X_CAGE, X_SCR0);
            a.ldr_x(X_SCR0, X_SCR0, BD_OFF_VAL as u32);
            a.b(lbl_done);

            a.buf.bind(lbl_not_bd);
            a.cmp_w_imm(X_SCR1, SV_TAG_IMMEDIATE);
            a.b_cond(ArmCond::Eq, lbl_imm);
            // @ref LLP 0001#31-value-representation-64-bit-register-value-32-bit-heap-smallvalue — retain the exact tag across a slot copy.
            let symbol_or_cap = a.buf.new_label();
            let pointer = a.buf.new_label();
            a.cmp_w_imm(X_SCR1, SV_TAG_SYM_OR_CAP);
            a.b_cond(ArmCond::Eq, symbol_or_cap);
            a.mov_imm64(X_SCR2, (!7u32) as u64);
            a.and_w(X_SCR0, X_SCR0, X_SCR2);
            a.mov_imm64(X_SCR2, VAL_PTAG_CELL);
            a.cmp_w_imm(X_SCR1, SV_TAG_CELL);
            a.b_cond(ArmCond::Eq, pointer);
            a.mov_imm64(X_SCR2, VAL_PTAG_BIGINT);
            a.buf.bind(pointer);
            a.orr_x(X_SCR0, X_SCR0, X_SCR2);
            a.b(lbl_done);

            a.buf.bind(symbol_or_cap);
            // Bit 3 becomes bit 47 of the extended immediate tag.
            const { assert!(VAL_ETAG_SYMBOL | (1 << 47) == ibex_value::value_core::ETAG_HOST_CAP) }
            a.mov_imm64(X_SCR1, 8);
            a.and_w(X_SCR1, X_SCR0, X_SCR1);
            a.lsr_w_imm(X_SCR0, X_SCR0, 4);
            a.mov_imm64(X_SCR2, VAL_ETAG_SYMBOL);
            a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 44);
            a.orr_x(X_SCR0, X_SCR0, X_SCR2);
            a.b(lbl_done);

            a.buf.bind(lbl_imm);
            a.lsr_w_imm(X_SCR0, X_SCR0, 3);
            let tags = [VAL_ETAG_UNDEFINED, VAL_ETAG_NULL, VAL_ETAG_FALSE, VAL_ETAG_TRUE];
            let labels = tags.map(|_| a.buf.new_label());
            for (i, label) in labels.into_iter().enumerate() {
                a.cmp_w_imm(X_SCR0, i as u32 + 1);
                a.b_cond(ArmCond::Eq, label);
            }
            a.mov_imm64(X_SCR0, VAL_ETAG_EMPTY);
            a.b(lbl_done);
            for (label, tag) in labels.into_iter().zip(tags) {
                a.buf.bind(label);
                a.mov_imm64(X_SCR0, tag);
                a.b(lbl_done);
            }
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
    }
    fn emit_block(&mut self, bi: usize, nullish: Option<ValId>) -> Result<(), String> {
        self.buf.set_section(Section::Hot);
        let lbl = self.bb_labels[bi];
        self.buf.bind(lbl);
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        {
            self.emit_batch(bi);
            self.emit_copy_walk(bi);
            self.emit_predicate_walk(bi);
        }
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        if let Some(product) = super::products::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_WIDE_PRODUCTS").is_none()
        {
            self.wide_product(bi, product);
        }
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        if let Some(row) = super::distance::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_DISTANCE").is_none()
        {
            self.distance_row(row);
        }
        let inst_ids = self.hir.blocks[bi].insts.clone();
        #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
        let mut copy = None;
        for (at, iid) in inst_ids.iter().enumerate() {
            let inst = self.hir.insts[iid.0 as usize].clone();
            if !inst.dead && Some(inst.val) != nullish {
                #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
                if matches!(inst.op, HirOp::LoadObjSlot { .. }) {
                    copy = self.try_copy_field(&inst, &inst_ids[at + 1..]);
                }
                self.emit_inst(&inst, &inst_ids[..at])?;
                #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
                if let Some((store, done)) = copy && store == *iid {
                    self.buf.bind(done);
                    copy = None;
                }
                #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
                if matches!(inst.op, HirOp::CallProp { .. } | HirOp::Call { .. }) { self.try_cursor(bi, at + 1, inst.val); }
            }
        }
        match self.hir.blocks[bi].term.clone() {
            Terminator::Return(v) => {
                self.materialize_val_to_scr0(v);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.str_x(X_SCR0, X_OUT, 0);
                    a.mov_imm64(0, STATUS_OK as u64);
                }
                self.emit_epilogue_return_w0();
            }
            Terminator::Jump { target, args, .. } => {
                #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
                {
                    self.try_bilinear(bi);
                    if let Some(s) = super::stencil::select(self.hir, bi)
                        && std::env::var_os("IBEX_JIT_NO_STENCIL").is_none()
                    {
                        self.emit_stencil(&s);
                    }
                }
                self.emit_edge_moves(target.0 as usize, &args);
                let tlbl = self.bb_labels[target.0 as usize];
                Arm64Asm::new(&mut self.buf).b(tlbl);
            }
            Terminator::Branch {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
                then_backedge,
                else_backedge,
            } => {
                let lbl_else = self.buf.new_label();
                if nullish == Some(cond) {
                    self.branch_if_present(cond, lbl_else);
                } else {
                    self.load_gp(X_SCR0, cond);
                    Arm64Asm::new(&mut self.buf).cbz_w(X_SCR0, lbl_else);
                }
                self.emit_edge_moves(then_bb.0 as usize, &then_args);
                if then_backedge {
                    let target_pc = self.hir.blocks[then_bb.0 as usize].bc_pc;
                    self.emit_backedge_fuel(target_pc, then_bb.0 as usize);
                }
                Arm64Asm::new(&mut self.buf).b(self.bb_labels[then_bb.0 as usize]);

                self.buf.bind(lbl_else);
                self.emit_edge_moves(else_bb.0 as usize, &else_args);
                if else_backedge {
                    let target_pc = self.hir.blocks[else_bb.0 as usize].bc_pc;
                    self.emit_backedge_fuel(target_pc, else_bb.0 as usize);
                }
                Arm64Asm::new(&mut self.buf).b(self.bb_labels[else_bb.0 as usize]);
            }
            Terminator::Deopt { deopt } => {
                let dlbl = self.alloc_deopt_stub(deopt);
                Arm64Asm::new(&mut self.buf).b(dlbl);
            }
        }
        Ok(())
    }

    fn emit_inst(&mut self, inst: &HirInst, _prefix: &[InstId]) -> Result<(), String> {
        let dst = inst.val;
        match &inst.op {
            HirOp::EntryReg(r) => {
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.ldr_x(X_FP_REGS, X_FP, FP_OFF_REGS as u32);
                    a.ldr_x(X_SCR0, X_FP_REGS, (*r as u32) * 8);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::BlockParam { .. } | HirOp::VirtualObj { .. } => {}
            HirOp::LoadThis => {
                Arm64Asm::new(&mut self.buf).ldr_x(X_SCR0, X_FP, FP_OFF_THIS_VAL as u32);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::LoadGlobal => {
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.ldr_w(X_SCR0, X_VM, VM_OFF_GLOBAL_OBJ as u32);
                    a.movk_x(X_SCR0, (VAL_PTAG_OBJECT >> 48) as u16, 48);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::ConstTagged(bits) => {
                Arm64Asm::new(&mut self.buf).mov_imm64(X_SCR0, *bits);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::ConstF64(bits) => {
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.mov_imm64(X_SCR0, *bits);
                    a.fmov_d_x(D_SCR0, X_SCR0);
                }
                self.store_fp(dst, D_SCR0);
            }
            HirOp::ConstI32(k) => {
                Arm64Asm::new(&mut self.buf).mov_imm64(X_SCR0, (*k as u32) as u64);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::ConstBool(b) => {
                Arm64Asm::new(&mut self.buf).mov_imm64(X_SCR0, u64::from(*b));
                self.store_gp(dst, X_SCR0);
            }
            HirOp::GuardNum { val, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *val);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.mov_imm64(X_SCR1, VAL_FIRST_TAG_BITS);
                    a.cmp_x(X_SCR0, X_SCR1);
                    a.b_cond(ArmCond::Cs, dlbl);
                    a.fmov_d_x(D_SCR0, X_SCR0);
                }
                self.store_fp(dst, D_SCR0);
            }
            HirOp::BoxF64(val) => {
                self.materialize_val_to_scr0(*val);
                self.store_gp(dst, X_SCR0);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardNumericStorage { arr, writable, deopt } => {
                self.numeric_storage(dst, *arr, *writable, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadNumericElem { arr, idx, deopt } => {
                self.numeric_element(dst, *arr, *idx, *deopt, false);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::StoreIntegerElem { arr, idx, val, deopt } => {
                self.numeric_element(*val, *arr, *idx, *deopt, true);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardUnsignedInt { val, max, truncate, deopt } => {
                self.unsigned_int(dst, *val, *max, *truncate, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardPackedDoubleArr { val, deopt } if packed_doubles() => {
                self.guard_packed(dst, *val, *deopt, false);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardObjectEq { a, b, neq, deopt } => self.object_eq(dst, *a, *b, *neq, *deopt),
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardPackedValuesArr { val, deopt } => {
                self.guard_packed(dst, *val, *deopt, true);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadPackedValuesElem { arr, idx, deopt } => {
                self.packed_value(dst, *arr, *idx, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadPackedDoubleElem { arr, idx, deopt } if packed_doubles() => {
                self.packed_element(*arr, *idx, dst, *deopt, false);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::StorePackedDoubleElem { arr, idx, val, deopt } if packed_doubles() => {
                self.packed_element(*arr, *idx, *val, *deopt, true);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardDoubleStorage { arr, writable, deopt } if packed_doubles() => {
                self.guard_storage(dst, *arr, *writable, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardExactI32 { val, deopt } if packed_doubles() => {
                self.guard_seed(dst, *val, *deopt);
            }
            HirOp::GuardIndex { val, deopt } => {
                let miss = self.alloc_deopt_stub(*deopt);
                self.load_fp(D_SCR0, *val);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.fcvtzs_x_d(X_SCR0, D_SCR0);
                a.mov_w(X_SCR0, X_SCR0);
                a.scvtf_d_w(D_SCR1, X_SCR0);
                a.fcmp_d(D_SCR0, D_SCR1);
                a.b_cond(ArmCond::Ne, miss); // FCMP also clears Z for unordered.
                self.store_gp(dst, X_SCR0);
            }
            HirOp::F64ToI32(val) => {
                self.load_fp(D_SCR0, *val);
                emit_to_int32(&mut Arm64Asm::new(&mut self.buf), self.use_jscvt);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::I32ToF64(val) => {
                self.load_gp(X_SCR0, *val);
                Arm64Asm::new(&mut self.buf).scvtf_d_w(D_SCR0, X_SCR0);
                self.store_fp(dst, D_SCR0);
            }
            HirOp::BoxBool(val) => {
                self.load_gp(X_SCR0, *val);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.mov_imm64(X_SCR1, 1);
                    a.and_w(X_SCR0, X_SCR0, X_SCR1);
                    a.mov_imm64(X_SCR1, VAL_ETAG_FALSE);
                    a.orr_x(X_SCR0, X_SCR0, X_SCR1);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::GuardProtoEpoch { expected, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.ldr_w(X_SCR0, X_VM, VM_OFF_PROTO_MUTATION_EPOCH as u32);
                a.mov_imm64(X_SCR1, *expected as u64);
                a.cmp_w(X_SCR0, X_SCR1);
                a.b_cond(ArmCond::Ne, dlbl);
            }
            HirOp::GuardInlineAsciiStr { val, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *val);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_STRING);
                    a.b_cond(ArmCond::Ne, dlbl);
                    a.add_x_uxtw(X_SCR2, X_CAGE, X_SCR0);
                    a.ldr_w(X_SCR1, X_SCR2, 0);
                    a.mov_imm64(X_SCR3, (0xFF | C_FLAG_TWO_BYTE) as u64);
                    a.and_w(X_SCR1, X_SCR1, X_SCR3);
                    let lbl_ok = a.buf.new_label();
                    a.cmp_w_imm(X_SCR1, CELL_STRING_INLINE as u32);
                    a.b_cond(ArmCond::Eq, lbl_ok);
                    a.cmp_w_imm(X_SCR1, CELL_STRING_EXTERNAL as u32);
                    a.b_cond(ArmCond::Ne, dlbl);
                    a.buf.bind(lbl_ok);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                deopt,
            } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *val);
                let exact = self.hir.overflow_caps.get(shape_id).copied();
                let global = matches!(self.hir.inst(*val).op, HirOp::LoadGlobal);
                Arm64Asm::new(&mut self.buf).guard_shape(*shape_id, *min_inline_cap, exact, global, dlbl);
                // Keep the tagged value in X_SCR0 and the checked address in X_SCR2.
                self.store_gp(dst, X_SCR0);
            }
            HirOp::GuardBounds { idx, len, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *idx);
                self.load_gp(X_SCR1, *len);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.cmp_w(X_SCR0, X_SCR1);
                a.b_cond(ArmCond::Cs, dlbl);
            }
            HirOp::GuardNativeFn {
                val,
                builtin_id,
                deopt,
            } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *val);
                self.guard_native(X_SCR0, *builtin_id, dlbl);
            }
            HirOp::InlineStrLen(s) => {
                self.load_gp(X_SCR0, *s);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
                    a.ldr_w(X_SCR0, X_SCR0, 4);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::InlineStrCharCode { str_val, idx } => {
                self.load_gp(X_SCR0, *str_val);
                self.load_gp(X_SCR1, *idx);
                let lbl_ext = self.buf.new_label();
                let lbl_done = self.buf.new_label();
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.add_x_uxtw(X_SCR2, X_CAGE, X_SCR0);
                    a.ldrb_w(X_SCR3, X_SCR2, 0);
                    a.cmp_w_imm(X_SCR3, CELL_STRING_INLINE as u32);
                    a.b_cond(ArmCond::Ne, lbl_ext);
                    a.mov_w(X_SCR1, X_SCR1);
                    a.add_x(X_SCR2, X_SCR2, X_SCR1);
                    a.ldrb_w(X_SCR0, X_SCR2, STR_INLINE_OFF_DATA as u32);
                    a.b(lbl_done);

                    a.buf.bind(lbl_ext);
                    a.ldr_w(X_SCR0, X_SCR2, STR_EXT_OFF_EPT as u32);
                    a.mov_imm64(X_SCR3, ibex_heap::ept_core::EPT_INDEX_MASK as u64);
                    a.and_w(X_SCR3, X_SCR0, X_SCR3);
                    a.lsl_w_imm(X_SCR3, X_SCR3, 4);
                    a.mov_imm64(X_SCR2, ibex_heap::ept_core::EPT_ARENA_BIT as u64);
                    a.and_w(X_SCR0, X_SCR0, X_SCR2);
                    let lbl_arena = a.buf.new_label();
                    let lbl_load = a.buf.new_label();
                    a.cbnz_w(X_SCR0, lbl_arena);
                    a.ldr_x(X_SCR2, X_VM, VM_OFF_EPT_ENTRIES as u32);
                    a.b(lbl_load);
                    a.buf.bind(lbl_arena);
                    a.ldr_x(X_SCR2, X_VM, VM_OFF_ARENA_EPT_ENTRIES as u32);
                    a.buf.bind(lbl_load);
                    a.add_x(X_SCR2, X_SCR2, X_SCR3);
                    a.ldr_x(X_SCR2, X_SCR2, 0);
                    a.mov_w(X_SCR1, X_SCR1);
                    a.add_x(X_SCR2, X_SCR2, X_SCR1);
                    a.ldrb_w(X_SCR0, X_SCR2, 0);
                    a.buf.bind(lbl_done);
                }
                self.store_gp(dst, X_SCR0);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::CallProp { obj, atom, ic, args, deopt, bc_pc, .. } if self.iterators
                && (args.is_empty() || args.len() == 1 && iteration::calls()
                    && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc) => {
                self.iterator_method(dst, *obj, *atom, *ic, args.first().copied(), *deopt);
            }
            #[cfg(all(target_os = "macos", feature = "jit", target_arch = "aarch64"))]
            HirOp::TaggedAdd { a, b, deopt, .. } if self.lir.repeated.is_some() && matches!(self.hir.inst(*a).op, HirOp::LoadStr(_)) => {
                self.iterator_add(dst, *a, *b, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::TaggedAdd { a, b, deopt, .. } if self.iterators && iteration::calls() => {
                self.iterator_add(dst, *a, *b, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::TaggedAdd { a, b, deopt, can_speculate: true } if self.indexed_calls => {
                self.indexed_add(dst, *a, *b, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::CallBuiltinOp { bid, args, deopt, .. } if self.indexed_calls && args.len() == 1
                && *bid == ibex_vm::builtin_ids::BuiltinId::ToPropertyKey as u16 => {
                self.numeric_key(dst, args[0], *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::IterOpen { src, deopt } if self.iterators => {
                self.open_iterator(dst, *src, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::IterNext { iter, next, deopt } if self.iterators => {
                self.step_iterator(dst, *iter, *next, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GetById { obj, atom, ic, deopt, .. } if fields::enabled() => {
                self.cached_field(dst, *obj, *atom, *ic, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadObjSlotPoly { obj, slots, deopt } if fields::enabled() => {
                self.inline_field(dst, *obj, slots, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardInlineSlots { val, slots, last, deopt } => self.slot_base(dst, *val, slots, *last, *deopt),
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadObjSlotF64 { obj, slot, deopt } => {
                self.numeric_field(dst, *obj, *slot, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadObjSlotI32 { obj, slot, overflow, deopt } => {
                self.integer_field(dst, *obj, *slot, *overflow, *deopt);
            }
            HirOp::LoadObjSlot { obj, slot } => {
                self.load_field_bits(*obj, *slot, None);
                self.emit_unpack_sv_scr0(None);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::LoadObjOverflowSlot { obj, ov_slot, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_field_bits(*obj, *ov_slot, Some(dlbl));
                self.emit_unpack_sv_scr0(None);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::GetUpval(idx) => {
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.ldr_w(X_SCR0, X_FP, FP_OFF_CLOSURE as u32);
                    a.add_x(X_SCR0, X_CAGE, X_SCR0);
                    a.ldr_w(X_SCR0, X_SCR0, (CL_OFF_UPVALS + (*idx as usize) * 4) as u32);
                }
                self.emit_unpack_sv_scr0(None);
                self.store_gp(dst, X_SCR0);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::StoreCell { cell, val, deopt } if self.direct_stores => {
                self.store_cell(*cell, *val, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::StoreObjSlot { obj, slot, val, deopt } if self.can_store_field(*deopt) => {
                self.store_field(*obj, *slot, *val, *deopt, false, _prefix);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::StoreObjSlotI32 { obj, slot, val, deopt } if self.can_store_field(*deopt) => {
                self.store_field(*obj, *slot, *val, *deopt, true, _prefix);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::PutById { obj, atom, ic, val, deopt }
                if self.can_cache_store(*deopt) => {
                self.cached_store(*obj, *atom, *ic, *val, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::StoreObjOverflowSlot { obj, ov_slot, val, deopt } if self.can_store_field(*deopt) => {
                self.store_overflow(*obj, *ov_slot, *val, *deopt);
            }
            HirOp::LoadCell(cell) => {
                self.load_gp(X_SCR0, *cell);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
                    a.ldr_w(X_SCR0, X_SCR0, UPVAL_OFF_VALUE as u32);
                }
                self.emit_unpack_sv_scr0(None);
                self.store_gp(dst, X_SCR0);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GetByVal { obj, key, deopt, .. } if indexed::enabled() => {
                self.indexed_load(dst, *obj, *key, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::PutByVal { obj, key, val, deopt } if indexed::enabled() => {
                self.indexed_store(*obj, *key, *val, *deopt);
            }
            HirOp::GetLength { obj, deopt } => {
                let lbl_slow = self.buf.new_label();
                let lbl_done = self.buf.new_label();
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *obj);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_STRING);
                    a.b_cond(ArmCond::Ne, lbl_slow);
                    a.add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
                    a.ldr_w(X_SCR0, X_SCR0, 4);
                    a.scvtf_d_w(D_SCR0, X_SCR0);
                    a.fmov_x_d(X_SCR0, D_SCR0);
                    a.b(lbl_done);
                }
                self.buf.set_section(Section::Far);
                self.buf.bind(lbl_slow);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.str_x(X_FP, X_VM, VM_OFF_FP as u32);
                    a.mov_x(1, X_SCR0);
                    a.mov_x(0, X_VM);
                }
                self.emit_call_helper(JitHelperId::SlowGetLength);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.ldr_w(X_SCR1, X_VM, VM_OFF_STATUS as u32);
                    a.cbnz_w(X_SCR1, dlbl);
                    // @ref LLP 0032.003#2.1 — retry a deferred getter before entry.
                    a.mov_imm64(X_SCR1, VAL_ETAG_EMPTY);
                    a.cmp_x(0, X_SCR1);
                    a.b_cond(ArmCond::Eq, dlbl);
                    a.mov_x(X_SCR0, 0);
                    a.b(lbl_done);
                }
                self.buf.set_section(Section::Hot);
                self.buf.bind(lbl_done);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::F64Bin { op, a, b } => self.float_binary(dst, *op, *a, *b),
            HirOp::F64Neg(v) => {
                self.load_fp(D_SCR0, *v);
                Arm64Asm::new(&mut self.buf).fneg_d(D_SCR0, D_SCR0);
                self.store_fp(dst, D_SCR0);
            }
            HirOp::F64Abs(v) => {
                self.load_fp(D_SCR0, *v);
                Arm64Asm::new(&mut self.buf).fabs_d(D_SCR0, D_SCR0);
                self.store_fp(dst, D_SCR0);
            }
            HirOp::F64Sqrt(v) => {
                self.load_fp(D_SCR0, *v);
                Arm64Asm::new(&mut self.buf).fsqrt_d(D_SCR0, D_SCR0);
                self.store_fp(dst, D_SCR0);
            }
            HirOp::F64Floor(v) => {
                self.load_fp(D_SCR0, *v);
                Arm64Asm::new(&mut self.buf).frintm_d(D_SCR0, D_SCR0);
                self.store_fp(dst, D_SCR0);
            }
            HirOp::F64Min { a: va, b: vb } => {
                self.load_fp(D_SCR0, *va);
                self.load_fp(D_SCR1, *vb);
                Arm64Asm::new(&mut self.buf).fmin_d(D_SCR0, D_SCR0, D_SCR1);
                self.store_fp(dst, D_SCR0);
            }
            HirOp::F64Max { a: va, b: vb } => {
                self.load_fp(D_SCR0, *va);
                self.load_fp(D_SCR1, *vb);
                Arm64Asm::new(&mut self.buf).fmax_d(D_SCR0, D_SCR0, D_SCR1);
                self.store_fp(dst, D_SCR0);
            }
            HirOp::ArrOrTaLen(ta) => {
                self.load_gp(X_SCR0, *ta);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.add_x_uxtw(X_SCR0, X_CAGE, X_SCR0);
                    a.ldr_w(X_SCR0, X_SCR0, 4);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::GuardTypedArray { val, kind, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *val);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_OBJECT);
                    a.b_cond(ArmCond::Ne, dlbl);
                    a.add_x_uxtw(X_SCR2, X_CAGE, X_SCR0);
                    a.ldr_w(X_SCR1, X_SCR2, 0);
                    a.mov_imm64(X_SCR3, 0xFF);
                    a.and_w(X_SCR3, X_SCR1, X_SCR3);
                    a.cmp_w_imm(X_SCR3, CELL_TYPED_ARRAY as u32);
                    a.b_cond(ArmCond::Ne, dlbl);
                    a.lsr_w_imm(X_SCR1, X_SCR1, 16);
                    a.cmp_w_imm(X_SCR1, *kind as u32);
                    a.b_cond(ArmCond::Ne, dlbl);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::LoadTaDataPtr { ta, deopt } => {
                let miss = self.alloc_deopt_stub(*deopt);
                self.resolve_view(*ta, miss);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::LoadTaElemFast { data_ptr, idx, kind } => {
                self.load_gp(X_SCR2, *data_ptr);
                self.load_gp(X_SCR3, *idx);
                self.read_view(dst, *kind)?;
            }
            HirOp::StoreTaElemFast { data_ptr, idx, val, kind, deopt } => {
                let miss = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR2, *data_ptr);
                self.load_gp(X_SCR3, *idx);
                self.write_view(*val, *kind, miss);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadTypedArrayElem { ta, idx, kind, deopt } if matches!(*kind, 0 | 5 | 6 | 8) => {
                let miss = self.alloc_deopt_stub(*deopt);
                #[cfg(test)]
                typed::EMITTED.set(typed::EMITTED.get() | 1);
                self.checked_view(*ta, *idx, *kind, miss);
                self.read_view(dst, *kind)?;
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::StoreTypedArrayElem { ta, idx, val, kind, deopt } if matches!(*kind, 0 | 5 | 6 | 8) => {
                let miss = self.alloc_deopt_stub(*deopt);
                #[cfg(test)]
                typed::EMITTED.set(typed::EMITTED.get() | 2);
                self.checked_view(*ta, *idx, *kind, miss);
                self.write_view(*val, *kind, miss);
            }
            HirOp::StoreTaElemSilentOob { ta, idx, val, kind } => {
                let done = self.buf.new_label();
                self.checked_view(*ta, *idx, *kind, done);
                self.write_view(*val, *kind, done);
                self.buf.bind(done);
            }
            HirOp::AsciiCodeToStr { code, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *code);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.cmp_w_imm(X_SCR0, 128);
                    a.b_cond(ArmCond::Cs, dlbl);
                    a.ldr_x(X_SCR1, X_VM, VM_OFF_ASCII_CHARS as u32);
                    a.mov_w(X_SCR0, X_SCR0);
                    a.add_x_lsl(X_SCR1, X_SCR1, X_SCR0, 2);
                    a.ldr_w(X_SCR0, X_SCR1, 0);
                    a.cbz_w(X_SCR0, dlbl);
                    a.mov_imm64(X_SCR1, VAL_PTAG_STRING);
                    a.orr_x(X_SCR0, X_SCR0, X_SCR1);
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::IsFastArray { val, deopt } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                self.load_gp(X_SCR0, *val);
                {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    let lbl_false = a.buf.new_label();
                    let lbl_done = a.buf.new_label();
                    a.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_OBJECT);
                    a.b_cond(ArmCond::Ne, lbl_false);
                    a.add_x_uxtw(X_SCR2, X_CAGE, X_SCR0);
                    a.ldrb_w(X_SCR1, X_SCR2, 0);
                    a.cmp_w_imm(X_SCR1, CELL_ARRAY as u32);
                    a.b_cond(ArmCond::Ne, lbl_false);
                    a.ldr_w(X_SCR1, X_SCR2, ARR_OFF_PROPS as u32);
                    a.cbnz_w(X_SCR1, lbl_false);
                    a.ldr_w(X_SCR1, X_SCR2, ARR_OFF_PROTO as u32);
                    a.ldr_w(X_SCR3, X_VM, VM_OFF_ARRAY_PROTO as u32);
                    a.cmp_w(X_SCR1, X_SCR3);
                    a.b_cond(ArmCond::Ne, lbl_false);
                    a.ldr_w(X_SCR1, X_VM, VM_OFF_FAST_ARRAY_VALID_EPOCH as u32);
                    a.ldr_w(X_SCR3, X_VM, VM_OFF_PROTO_EPOCH as u32);
                    a.cmp_w(X_SCR1, X_SCR3);
                    a.b_cond(ArmCond::Ne, dlbl);
                    a.mov_imm64(X_SCR0, 1);
                    a.b(lbl_done);
                    a.buf.bind(lbl_false);
                    a.mov_imm64(X_SCR0, 0);
                    a.buf.bind(lbl_done);
                }
                self.store_gp(dst, X_SCR0);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::GuardClosureFn { val, fn_id, deopt } => self.guard_closure(*val, *fn_id, *deopt),
            HirOp::ChargeCallFuel { count, deopt } => {
                self.charge_call_fuel(*count, *deopt);
            }
            HirOp::F64Cmp { op, a: va, b: vb } => {
                self.load_fp(D_SCR0, *va);
                self.load_fp(D_SCR1, *vb);
                let mut a = Arm64Asm::new(&mut self.buf);
                match op {
                    CmpOp::Lt => {
                        a.fcmp_d(D_SCR0, D_SCR1);
                        a.cset_w(X_SCR0, ArmCond::Cc); // MI (N=1) = signed/ordered less; actually on ARM64 FCMP sets N=1,C=0,V=0 for <, N=0,C=1,V=1 for NaN! Cc (C=0) is true ONLY for <!
                    }
                    CmpOp::Le => {
                        a.fcmp_d(D_SCR0, D_SCR1);
                        a.cset_w(X_SCR0, ArmCond::Ls); // C=0 || Z=1 -> true for <=, false for NaN (C=1,Z=0)!
                    }
                    CmpOp::Gt => {
                        a.fcmp_d(D_SCR0, D_SCR1);
                        a.cset_w(X_SCR0, ArmCond::Gt); // Z=0 && N==V -> true for >, false for NaN (N=0,V=1)!
                    }
                    CmpOp::Ge => {
                        a.fcmp_d(D_SCR0, D_SCR1);
                        a.cset_w(X_SCR0, ArmCond::Ge); // N==V -> true for >=, false for NaN!
                    }
                    CmpOp::Eq => {
                        a.fcmp_d(D_SCR0, D_SCR1);
                        a.cset_w(X_SCR0, ArmCond::Eq); // Z=1 -> true for ==, false for NaN (Z=0)!
                    }
                    CmpOp::Neq => {
                        a.fcmp_d(D_SCR0, D_SCR1);
                        a.cset_w(X_SCR0, ArmCond::Ne); // Z=0 -> true for != AND NaN!
                    }
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::I32Bin { op, a: va, b: vb } => {
                self.load_gp(X_SCR0, *va);
                self.load_gp(X_SCR1, *vb);
                let mut a = Arm64Asm::new(&mut self.buf);
                match op {
                    IntBinOp::Add => a.add_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::Sub => a.sub_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::Mul => a.mul_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::BitAnd => a.and_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::BitOr => a.orr_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::BitXor => a.eor_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::Shl => a.lslv_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::Shr => a.asrv_w(X_SCR0, X_SCR0, X_SCR1),
                    IntBinOp::UShr => a.lsrv_w(X_SCR0, X_SCR0, X_SCR1),
                }
                self.store_gp(dst, X_SCR0);
            }
            HirOp::I32BitNot(v) => {
                self.load_gp(X_SCR0, *v);
                Arm64Asm::new(&mut self.buf).mvn_w(X_SCR0, X_SCR0);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::I32Cmp { op, a: va, b: vb } => {
                self.load_gp(X_SCR0, *va);
                self.load_gp(X_SCR1, *vb);
                let cc = match op {
                    CmpOp::Lt => ArmCond::Lt,
                    CmpOp::Le => ArmCond::Le,
                    CmpOp::Gt => ArmCond::Gt,
                    CmpOp::Ge => ArmCond::Ge,
                    CmpOp::Eq => ArmCond::Eq,
                    CmpOp::Neq => ArmCond::Ne,
                };
                let mut a = Arm64Asm::new(&mut self.buf);
                a.cmp_w(X_SCR0, X_SCR1);
                a.cset_w(X_SCR0, cc);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::TaggedTypeOf(val) => {
                self.load_gp(1, *val);
                Arm64Asm::new(&mut self.buf).mov_x(0, X_VM);
                self.emit_call_helper(JitHelperId::SlowTypeof);
                self.store_gp(dst, 0);
            }
            HirOp::TaggedIsTypeOf { val, tag } => self.type_test(dst, *val, *tag),
            HirOp::TaggedStrictEq { a: va, b: vb } | HirOp::TaggedStrictNeq { a: va, b: vb } => {
                let is_neq = matches!(inst.op, HirOp::TaggedStrictNeq { .. });
                self.load_gp(1, *va);
                self.load_gp(2, *vb);
                #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
                if self.direct_eq(*va, *vb, is_neq) {
                    self.store_gp(dst, 0);
                    return Ok(());
                }
                Arm64Asm::new(&mut self.buf).mov_x(0, X_VM);
                self.emit_call_helper(JitHelperId::SlowStrictEq);
                if is_neq {
                    let mut a = Arm64Asm::new(&mut self.buf);
                    a.mov_imm64(X_SCR1, 1);
                    a.eor_w(0, 0, X_SCR1);
                }
                self.store_gp(dst, 0);
            }
            HirOp::TaggedIsNullish(val) => {
                self.load_gp(X_SCR0, *val);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.test_nullish(X_SCR0, X_SCR1);
                a.cset_w(X_SCR0, ArmCond::Eq);
                self.store_gp(dst, X_SCR0);
            }
            HirOp::ToTruthy(val) => {
                self.load_gp(1, *val);
                #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
                if self.direct_truth() {
                    self.store_gp(dst, 0);
                    return Ok(());
                }
                Arm64Asm::new(&mut self.buf).mov_x(0, X_VM);
                self.emit_call_helper(JitHelperId::SlowToBool);
                self.store_gp(dst, 0);
            }
            HirOp::FuelCheck { target_pc, deopt } => {
                let registers = &self.hir.deopts[*deopt as usize].reg_map;
                self.emit_fuel_check(*target_pc, registers);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::TaggedInstanceOf { lhs, rhs, inline_regs: 0, deopt } => {
                self.instance_of(dst, *lhs, *rhs, *deopt);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::LoadStr(sid) => self.load_string(dst, *sid),
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            // An unsupported operation after a step says nothing about the iterator guards.
            HirOp::CallProp { deopt, .. } | HirOp::AllocArr { deopt, .. } if self.iterators => {
                let miss = self.exit_stub(*deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
                Arm64Asm::new(&mut self.buf).b(miss);
            }
            #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
            HirOp::Call { deopt, .. } | HirOp::CallProp { deopt, .. } | HirOp::Construct { deopt, .. } => {
                self.guest_call(inst, *deopt);
            }
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            HirOp::AllocObjBuf { tid, deopt } if self.direct_stores && self.cold_calls
                && std::env::var_os("IBEX_JIT_NO_ARM_TEMPLATE").is_none() => {
                self.allocate_template(dst, *tid, *deopt);
            }
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            // @ref LLP 0032.002#2.4 — a branch can populate its cache after compilation.
            HirOp::GetGlobalById { ic, deopt, .. }
                if fields::enabled() && u16::from(*ic) < self.hir.num_ics
                    && std::env::var_os("IBEX_JIT_NO_LIVE_GLOBAL").is_none()
                    && (!self.result_branch || std::env::var_os("IBEX_JIT_NO_RESULT_GLOBAL").is_none()) => {
                self.cached_global(dst, *ic, *deopt);
            }
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            HirOp::GetGlobalById { deopt, .. } if self.result_branch => {
                let miss = self.exit_stub(*deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
                Arm64Asm::new(&mut self.buf).b(miss);
            }
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            HirOp::CallBuiltinOp { bid, args, deopt, .. } if args.len() == 1
                && *bid == ibex_vm::builtin_ids::BuiltinId::MathLog as u16 => {
                self.unary_log(dst, args[0], *deopt);
            }
            HirOp::ArrayPushRet { deopt, .. }
            | HirOp::CallBuiltinOp { deopt, .. }
            | HirOp::AllocCell { deopt, .. }
            | HirOp::DefineOwn { deopt, .. }
            | HirOp::StoreObjOverflowSlot { deopt, .. }
            | HirOp::LoadObjSlotPoly { deopt, .. }
            | HirOp::LoadProtoMethodUpval { deopt, .. }
            | HirOp::DataViewGetU8 { deopt, .. }
            | HirOp::DataViewGetU16Be { deopt, .. }
            | HirOp::DataViewGetF64Be { deopt, .. }
            | HirOp::DataViewSetU8 { deopt, .. }
            | HirOp::DataViewSetU16Be { deopt, .. } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                Arm64Asm::new(&mut self.buf).b(dlbl);
            }
            HirOp::Deopt { deopt } | HirOp::SingleUnit { deopt, .. } => {
                let dlbl = self.alloc_deopt_stub(*deopt);
                Arm64Asm::new(&mut self.buf).b(dlbl);
            }
            other => {
                if let Some(did) = crate::rules::inst_deopt_id(other) {
                    let dlbl = self.alloc_deopt_stub(did);
                    Arm64Asm::new(&mut self.buf).b(dlbl);
                } else {
                    return Err(format!("aarch64 backend unsupported non-deopt op: {other:?}"));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod int32_tests {
    use super::*;

    fn conversion(use_jscvt: bool) -> Vec<u8> {
        let mut buf = CodeBuf::new();
        let mut a = Arm64Asm::new(&mut buf);
        a.mov_x(X_SCR2, 0);
        emit_to_int32(&mut a, use_jscvt);
        a.str_w(X_SCR0, X_SCR2, 0);
        a.mov_x(0, X_SCR0);
        a.ret();
        buf.finish().unwrap().0
    }

    #[test]
    fn jscvt_is_optional_in_cross_target_code() {
        let jscvt = 0x1e7e_0009_u32.to_le_bytes();
        let has_jscvt = |bytes: &[u8]| bytes.as_chunks::<4>().0.contains(&jscvt);
        assert!(!has_jscvt(&conversion(false)));
        assert!(has_jscvt(&conversion(true)));
        assert_eq!(crate::CompileConfig::default().aarch64_jscvt, ibex_vm::simd::has_hw_jscvt());
    }

    #[cfg(all(feature = "jit", unix, target_arch = "aarch64"))]
    #[test]
    fn to_int32_and_store_across_all_binary64_exponents() {
        for requested in [false, true] {
            let config = crate::CompileConfig {
                aarch64_jscvt: requested,
                ..Default::default()
            };
            let enabled = config.host_jscvt();
            assert_eq!(enabled, requested && ibex_vm::simd::has_hw_jscvt());
            let mut jit = crate::driver_jit::JitEngine::new(config);
            let entry = jit.publish_code(&conversion(enabled)).unwrap();
            // SAFETY: conversion implements AAPCS64 (x0 = output address, d0 = input,
            // x0 = zero-extended result). The owning engine lives through all calls.
            let convert: unsafe extern "C" fn(*mut u32, f64) -> u64 =
                unsafe { core::mem::transmute(entry) };
            for top in 0..4096_u64 {
                for fraction in [0, 1, 0x8_7654_3210_ffff, (1 << 52) - 1] {
                    let x = f64::from_bits((top << 52) | fraction);
                    let expected = crate::rules::js_to_i32_const(x) as u32;
                    let mut stored = !expected;
                    // SAFETY: the stub writes one aligned word to this local.
                    let result = unsafe { convert(&mut stored, x) };
                    assert_eq!((result, stored), (u64::from(expected), expected), "{x:?}");
                }
            }
        }
    }
}
