//! Split x86-64 shared VM stub dispatchers, fused branch emission, and `ToTruthy`
//! (`arch/x86_64_stubs.rs`).
//!
//! Per-function copies of `unpack_sv`, `pack_sv`, `strict_eq`, `store_cell`, `get_by_id`,
//! `put_by_id`, `get_by_val`, and `put_by_val` have been moved to the VM-wide shared stub blob in
//! `arch/x86_64_vm_stubs.rs` (`VmState::jit_stubs`, `LLP 0032.001` §2.3)!

use super::{CodeBuf, Label, Section};
use super::x86_64::{
    ALLOC_FP, ALLOC_GP, F_SCR0, F_SCR1, OFF_TA_CACHE_0, OFF_TMP_OUT, R_CAGE, R_VM, SCR0, SCR1,
    SCR2, SCR3, X64Emitter,
};
use crate::abi::*;
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm};
use crate::hir::{BlockId, CmpOp, HirOp, Terminator, ValId};
use crate::lir::Loc;
use ibex_vm::jit_rt::JitStubId;

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
thread_local! {
    pub(super) static COLD_INDEX: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// @ref LLP 0032.002#2.4 — a recursive visitor can project the first cursor
// without touching the TypedArray cache. Keep that cache for every other user.
pub(super) fn needs_ta_cache(hir: &crate::hir::HirFunction, _lir: &crate::lir::LirFunction) -> bool {
    use HirOp::*;
    let mut read = false;
    for ins in hir.insts.iter().filter(|ins| !ins.dead) {
        match ins.op {
            GetByVal { can_speculate: true, .. } if !read => read = true,
            GuardTypedArray { .. } | LoadTypedArrayElem { .. } | StoreTypedArrayElem { .. }
            | StoreTaElemSilentOob { .. } | DataViewGetU8 { .. } | DataViewGetU16Be { .. }
            | DataViewGetF64Be { .. } | DataViewSetU8 { .. } | DataViewSetU16Be { .. }
            | LoadTaDataPtr { .. } | GetByVal { .. } | PutByVal { .. } => return true,
            _ => {}
        }
    }
    // A caller can inherit another function's leaf plan. Only the visitor
    // itself has proved the constant index after the completed construction.
    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    if read && _lir.predicate.is_some()
        && _lir.leaf_copy.as_ref().is_some_and(|p| p.id == hir.fn_id)
        && std::env::var_os("IBEX_JIT_NO_SCAN_LOOKUP").is_none()
        && std::env::var_os("IBEX_JIT_NO_COLD_INDEX").is_none()
    {
        #[cfg(test)]
        COLD_INDEX.set(true);
        return false;
    }
    read
}

// @ref LLP 0032.002#2.2 — reserve the same 96 slots on both paths.
// When probing factories keep the callee metadata live in rdi.
#[cfg(feature = "jit")]
pub(super) fn check_call_regs(a: &mut X64Asm<'_>, factory: bool) {
    use super::x86_64::R_FP;
    a.movzx_rm16(SCR1, R_FP, FP_OFF_NUM_REGS as i32);
    if factory {
        a.mov_mr32(SCR2, FP_OFF_NUM_REGS as i32, SCR3);
        a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
        a.lea_sib(SCR1, SCR3, SCR1, 8, 0);
        a.lea(SCR3, SCR1, 768);
        a.cmp_rm64(SCR3, R_VM, VM_OFF_REG_STACK_END as i32);
    } else {
        a.mov_rm64(Gpr::Rdi, R_FP, FP_OFF_REGS as i32);
        a.lea_sib(SCR1, Gpr::Rdi, SCR1, 8, 0);
        a.lea(Gpr::Rdi, SCR1, 768);
        a.mov_mr32(SCR2, FP_OFF_NUM_REGS as i32, SCR3);
        a.mov_rm64(SCR3, R_VM, VM_OFF_REG_STACK_END as i32);
        a.cmp_rr(Gpr::Rdi, SCR3);
    }
}

// @ref LLP 0032.002#2.1 — probe the existing verified factory before
// filling its guest frame. The call stub already checked depth, warmup,
// live closure, code, frame and register stack bounds.
#[cfg(feature = "jit")]
impl X64Emitter<'_> {
    pub(super) fn emit_factory_probe(&mut self) {
        use ibex_vm::abi::FuncExecMeta;
        use ibex_vm::jit_rt::JitHelperId;
        let normal = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test_rr(SCR0, SCR0); // compiled target
            a.jcc(Cc::Ne, normal);
            a.movzx_rm8(SCR3, Gpr::Rdi, core::mem::offset_of!(FuncExecMeta, pad0) as i32);
            a.cmp32_ri(SCR3, 7); // INIT_RECORD_UPDATES
            a.jcc(Cc::Ne, normal);
            a.mov_rm32(SCR3, Gpr::Rdi, core::mem::offset_of!(FuncExecMeta, pad1) as i32);
            a.test32_ri(SCR3, 1 << 18);
            a.jcc(Cc::E, normal);
            a.cmp_rm64(SCR0, Gpr::Rdi, FM_OFF_AOT_FN as i32);
            a.jcc(Cc::Ne, normal);
            a.movzx_rm16(SCR3, Gpr::Rsp, 0);
            a.cmp32_ri(SCR3, 2);
            a.jcc(Cc::Ne, normal);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 3);
            a.jcc(Cc::Be, normal);

            // SCR1 points at unused slots above the caller. The two inputs
            // remain in their original spill slots until the helper succeeds.
            for i in [0, 8] {
                a.mov_rm64(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16 - i);
                a.mov_mr64(SCR1, i, SCR3);
            }
            a.push(SCR1);
            a.push(SCR2);
        }
        // Only two-argument direct and property calls can reach the helper.
        let (gp, fp) = self.hir.insts.iter().filter(|i| !i.dead && matches!(&i.op,
            HirOp::Call { args, .. } | HirOp::CallProp { args, .. } if args.len() == 2))
            .map(|i| self.lir.caller_mask(i.val))
            .fold((0, 0), |(gp, fp), (g, f)| (gp | g, fp | f));
        self.emit_save_caller_regs(gp, fp);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.lea(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_rr(Gpr::R8, SCR1);
            a.mov_rr(Gpr::Rcx, SCR2);
            a.mov_rr(Gpr::Rdx, Gpr::Rdi);
            a.mov_rr(Gpr::Rsi, R_CAGE);
            a.mov_rr(Gpr::Rdi, R_VM);
            // The helper cannot collect, detach a buffer, or run user code.
            a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
            a.mov_rm64(SCR1, SCR1, JitHelperId::InitFactory as i32 * 8);
            a.call_r(SCR1);
        }
        self.emit_restore_caller_regs(gp, fp);
        let mut a = X64Asm::new(&mut self.buf);
        a.pop(SCR2);
        a.pop(SCR1);
        // A C int leaves the high half unspecified. Rebuild the full
        // null JIT pointer before resuming the normal frame setup on a miss.
        a.mov32_rr(SCR0, SCR0);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, normal);
        a.mov_rm32(SCR3, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR3, 3);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR3);
        a.mov_rm64(SCR3, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_mr64(R_VM, VM_OFF_RETURN_VAL as i32, SCR3);
        a.xor32_rr(SCR0, SCR0);
        a.mov_mr32(R_VM, VM_OFF_STATUS as i32, SCR0);
        a.mov_ri32(SCR1, 1);
        a.add_ri32(Gpr::Rsp, 8); // packed call metadata
        a.ret();
        a.buf.bind(normal);
    }
}

pub(super) fn call_vm_stub(a: &mut X64Asm<'_>, id: JitStubId, scratch: Gpr) {
    a.mov_rm64(scratch, R_VM, VM_OFF_JIT_STUBS as i32);
    a.mov_rm64(scratch, scratch, ((id as usize) * 8) as i32);
    a.call_with_vm_pins(scratch, matches!(id, JitStubId::UnpackSv | JitStubId::PackSv));
}

impl X64Asm<'_> {
    // @ref LLP 0032.002#2.1 — independent code expects the canonical pins.
    // XCHG preserves flags and carries cage reloads back to the caller.
    // Every path through the fragment must rejoin before returning here.
    fn with_vm_pins(&mut self, emit: impl FnOnce(&mut Self)) {
        if !self.buf.local_vm_base {
            emit(self);
            return;
        }
        let cage_rbx = self.buf.local_cage_rbx;
        self.xchg_rr(R_VM, R_CAGE);
        if cage_rbx {
            self.xchg_rr(R_CAGE, Gpr::Rbx);
        }
        self.buf.local_vm_base = false;
        self.buf.local_cage_rbx = false;
        emit(self);
        self.buf.local_cage_rbx = cage_rbx;
        self.buf.local_vm_base = true;
        if cage_rbx {
            self.xchg_rr(R_CAGE, Gpr::Rbx);
        }
        self.xchg_rr(R_VM, R_CAGE);
    }

    pub(super) fn call_with_vm_pins(&mut self, target: Gpr, pure: bool) {
        debug_assert!(!matches!(target, R_VM | R_CAGE | Gpr::Rbx));
        self.with_vm_pins(|a| a.call_leaf(target, pure));
    }

    #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
    pub(super) fn emit_pinned_update(&mut self, bytes: &[u8]) {
        self.with_vm_pins(|a| a.buf.emit_bytes(bytes));
    }
}

// @ref LLP 0032.002#2.2 — SCR1 points at the callee registers. The unused
// range [SCR0, rdi) contains four to eight slots on this path. Its first
// and last four slots cover it exactly, even when the stores overlap.
#[cfg(feature = "jit")]
pub(super) fn fill_short_frame(a: &mut X64Asm<'_>, done: Label) {
    if std::env::var_os("IBEX_JIT_NO_SHORT_FILL").is_some() {
        return;
    }
    let other = a.buf.new_label();
    a.lea(SCR2, SCR0, 4);
    a.cmp32_rr(Gpr::Rdi, SCR2);
    a.jcc(Cc::B, other);
    a.lea(SCR2, SCR0, 8);
    a.cmp32_rr(Gpr::Rdi, SCR2);
    a.jcc(Cc::A, other);
    for i in [0, 16] {
        a.movdqu_mr_sib(SCR1, SCR0, 8, i, F_SCR0);
        a.movdqu_mr_sib(SCR1, Gpr::Rdi, 8, i - 32, F_SCR0);
    }
    a.jmp(done);
    a.buf.bind(other);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn short_frame_fill_keeps_arguments_and_next_frame_intact() {
    // Reuse the normal code publisher and ABI. The first two words
    // of the buffer describe the range. The rest holds canaries.
    let mut buf = CodeBuf::new();
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.mov_rm32(SCR0, Gpr::Rdx, 0);
    a.mov_rm32(Gpr::Rdi, Gpr::Rdx, 8);
    a.lea(SCR1, Gpr::Rdx, 16);
    a.mov_ri64(SCR3, VAL_ETAG_UNDEFINED);
    a.movq_xmm_gpr(F_SCR0, SCR3);
    a.punpcklqdq(F_SCR0, F_SCR0);
    fill_short_frame(&mut a, done);
    a.buf.bind(done);
    a.xor32_rr(SCR0, SCR0);
    a.ret();
    let mut engine = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let entry = engine.publish_code(&buf.finish().unwrap().0).unwrap();
    let enabled = std::env::var_os("IBEX_JIT_NO_SHORT_FILL").is_none();
    for argc in 0..=8 {
        for regs in argc..=96 {
            let mut words = [42u64; 100];
            words[0] = argc as u64;
            words[1] = regs as u64;
            let mut expected = words;
            if enabled && (4..=8).contains(&(regs - argc)) {
                expected[2 + argc..2 + regs].fill(VAL_ETAG_UNDEFINED);
            }
            // SAFETY: this leaf only accesses words through argument three.
            // Neither VM pointer is read and the engine owns the executable page.
            unsafe { entry(std::ptr::null_mut(), std::ptr::null_mut(), words.as_mut_ptr()) };
            assert_eq!(words, expected, "argc={argc} regs={regs}");
        }
    }
}

impl<'a> X64Emitter<'a> {
    // @ref LLP 0032.001#2.3 — compare a single-use immediate in place and let
    // the false arm fall through. Never skip edge moves or a fuel check.
    pub(super) fn int_case(&self, cond: ValId, bi: usize) -> Option<(ValId, Gpr, i32, Cc, usize)> {
        let Terminator::Branch {
            then_bb,
            ref then_args,
            else_bb,
            ref else_args,
            then_backedge: false,
            else_backedge: false,
            ..
        } = self.hir.blocks[bi].term
        else {
            return None;
        };
        if else_bb.0 as usize != bi + 1 || !then_args.is_empty() || !else_args.is_empty() {
            return None;
        }
        let last = self.hir.blocks[bi]
            .insts
            .iter()
            .rev()
            .find(|id| !self.hir.insts[id.0 as usize].dead)?;
        if *last != self.hir.inst(cond).id {
            return None;
        }
        let HirOp::I32Cmp { op, a: va, b: vb } = self.hir.inst(cond).op else {
            return None;
        };
        let HirOp::ConstI32(imm) = self.hir.inst(vb).op else {
            return None;
        };
        let Loc::GpReg(r) = self.lir.val_loc[va.0 as usize] else {
            return None;
        };
        if self.val_inst_deopt_uses[vb.0 as usize] != 1
            || self.val_term_uses[vb.0 as usize] != 0
            || std::env::var_os("IBEX_JIT_NO_INT_CASE").is_some()
        {
            return None;
        }
        let cc = match op {
            CmpOp::Lt => Cc::L,
            CmpOp::Le => Cc::Le,
            CmpOp::Gt => Cc::G,
            CmpOp::Ge => Cc::Ge,
            CmpOp::Eq => Cc::E,
            CmpOp::Neq => Cc::Ne,
        };
        Some((vb, ALLOC_GP[r as usize], imm, cc, then_bb.0 as usize))
    }

    /// Emit an indirect call to a VM-wide shared runtime stub via `[R_VM + VM_OFF_JIT_STUBS]`
    /// using `scratch` (`Gpr::R11` or `Gpr::Rdi`, whichever is NOT an input register to `id`!).
    pub(super) fn emit_call_vm_stub(&mut self, id: JitStubId, scratch: Gpr) {
        call_vm_stub(&mut X64Asm::new(&mut self.buf), id, scratch);
    }

    /// Call VM-wide `JitStubId::UnpackSv`: Input `SCR0` = `sv (u32)`; Output `SCR0` = `Value (u64)`.
    pub(super) fn emit_unpack_sv_scr0(&mut self) {
        self.emit_call_vm_stub(JitStubId::UnpackSv, SCR1);
    }

    /// Call VM-wide `JitStubId::PackSv`: Input `SCR0` = `Value (u64)` (preserves `SCR2`).
    /// Output `SCR1 = 1` & `SCR0 = SmallValue`, or `SCR1 = 0` on miss.
    pub(super) fn emit_pack_sv_scr0(&mut self) {
        self.emit_call_vm_stub(JitStubId::PackSv, SCR1);
    }

    /// Emit remaining per-function subroutines (`direct_call_stub`, which uses function-specific
    /// `call_live_{gp,fp}_mask` and `uses_ta_cache`).
    pub(super) fn emit_shared_farcode_stubs(&mut self) {
        #[cfg(feature = "jit")]
        if let Some(lbl_dc) = self.direct_call_stub {
            self.emit_direct_call_shared_stub(lbl_dc);
        }
    }

    /// Materialize any SSA `ValId` (tagged, unboxed f64, unboxed i32, unboxed bool) into `SCR0` as a NaN-boxed `Value`.
    pub(super) fn materialize_val_to_scr0(&mut self, v: ValId) {
        use crate::hir::Repr;
        let ty = self.hir.val_ty(v);
        match ty.repr {
            Repr::Tagged => self.load_gp(SCR0, v),
            Repr::F64 => {
                self.load_fp(F_SCR0, v);
                let mut a = X64Asm::new(&mut self.buf);
                a.movq_gpr_xmm(SCR0, F_SCR0);
                a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
                a.cmp_rr(SCR0, SCR1);
                let ok = a.buf.new_label();
                a.jcc(Cc::B, ok);
                a.mov_ri64(SCR0, VAL_CANONICAL_NAN);
                a.buf.bind(ok);
            }
            Repr::I32 => {
                self.load_gp(SCR0, v);
                let mut a = X64Asm::new(&mut self.buf);
                a.cvtsi2sd_r32(F_SCR0, SCR0);
                a.movq_gpr_xmm(SCR0, F_SCR0);
            }
            Repr::Bool => {
                self.load_gp(SCR0, v);
                let mut a = X64Asm::new(&mut self.buf);
                a.and32_ri(SCR0, 1);
                a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                a.or_rr(SCR0, SCR1);
            }
            Repr::RawPtr | Repr::Void => {
                X64Asm::new(&mut self.buf).mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
            }
        }
    }

    pub(super) fn is_val_only_used_in_term_else(&self, val: ValId, bi: usize) -> bool {
        let vi = val.0 as usize;
        if self.val_inst_deopt_uses[vi] != 0 || self.val_term_uses[vi] == 0 {
            return false;
        }
        if let Terminator::Branch { cond, then_args, else_args, .. } = &self.hir.blocks[bi].term {
            let local_else = else_args.iter().filter(|&&v| v == val).count() as u32;
            let local_other = u32::from(*cond == val)
                + then_args.iter().filter(|&&v| v == val).count() as u32;
            return local_other == 0 && local_else == self.val_term_uses[vi];
        }
        false
    }

    pub(super) fn is_val_only_used_in_term(&self, val: ValId, bi: usize) -> bool {
        let vi = val.0 as usize;
        if self.val_inst_deopt_uses[vi] != 0 || self.val_term_uses[vi] != 1 {
            return false;
        }
        matches!(
            &self.hir.blocks[bi].term,
            Terminator::Branch { cond, then_args, else_args, .. }
                if *cond == val && !then_args.contains(&val) && !else_args.contains(&val)
        )
    }

    // @ref LLP 0032.001#2.1 — the two full singleton tags rotate into adjacent integers.
    pub(super) fn test_nullish(&mut self, val: ValId) {
        self.load_gp(SCR0, val);
        let mut a = X64Asm::new(&mut self.buf);
        const U: u64 = VAL_ETAG_UNDEFINED.rotate_right(47);
        const { assert!(U < i32::MAX as u64 && VAL_ETAG_NULL.rotate_right(47) == U + 1) }
        a.ror_imm(SCR0, 47);
        a.sub_ri32(SCR0, U as i32);
        a.sub_ri32(SCR0, 2);
    }

    pub(super) fn branch_operands(&self, bi: usize) -> (Option<ValId>, Option<(ValId, ValId)>) {
        let inst_ids = &self.hir.blocks[bi].insts;
        // @ref LLP 0032.003#2.2 — later instructions can reuse a branch operand's register.
        let mut tail = inst_ids.iter().rev().map(|id| &self.hir.insts[id.0 as usize]).filter(|i| !i.dead);
        let last = tail.next();
        let fused_cmp_val = if let Terminator::Branch { cond, .. } = self.hir.blocks[bi].term
            && let Some(inst) = last
            && inst.val == cond
            && self.fuses_condition(&inst.op)
            && self.is_val_only_used_in_term(cond, bi)
        {
            Some(cond)
        } else {
            None
        };
        // A fused comparison only reads allocated registers. The preceding
        // box can therefore still read its input on the cold edge.
        let before_branch = if fused_cmp_val.is_some() { tail.next() } else { last };
        let sunk_else_box = if let Terminator::Branch { then_backedge: true, else_backedge: false, .. } =
            self.hir.blocks[bi].term
            && let Some(inst) = before_branch
            && let HirOp::BoxF64(inner) = inst.op
            && self.is_val_only_used_in_term_else(inst.val, bi)
        {
            Some((inst.val, inner))
        } else {
            None
        };
        (fused_cmp_val, sunk_else_box)
    }

    pub(super) fn fuses_condition(&self, op: &HirOp) -> bool {
        match *op {
            HirOp::F64Cmp { .. } | HirOp::I32Cmp { .. } | HirOp::TaggedIsNullish(_) => true,
            HirOp::ToTruthy(v) => self.predict_object(v)
                && std::env::var_os("IBEX_JIT_NO_FIELD_BRANCH").is_none(),
            _ => false,
        }
    }

    pub(super) fn emit_fused_branch_to_else(&mut self, cmp_val: ValId, lbl_else: Label) {
        match self.hir.inst(cmp_val).op.clone() {
            HirOp::ToTruthy(v) => {
                #[cfg(test)]
                FIELD_BRANCH.set(true);
                self.truthy(v, Some(lbl_else));
            }
            HirOp::TaggedIsNullish(v) => {
                self.test_nullish(v);
                X64Asm::new(&mut self.buf).jcc(Cc::Ae, lbl_else);
            }
            HirOp::F64Cmp { op, a: va, b: vb } => {
                let (ax, bx) = match (
                    self.lir.val_loc[va.0 as usize],
                    self.lir.val_loc[vb.0 as usize],
                ) {
                    (Loc::FpReg(ra), Loc::FpReg(rb)) => {
                        (ALLOC_FP[ra as usize], ALLOC_FP[rb as usize])
                    }
                    _ => {
                        self.load_fp(F_SCR0, va);
                        self.load_fp(F_SCR1, vb);
                        (F_SCR0, F_SCR1)
                    }
                };
                let mut a = X64Asm::new(&mut self.buf);
                match op {
                    CmpOp::Lt => {
                        a.ucomisd(bx, ax);
                        a.jcc(Cc::Be, lbl_else);
                    }
                    CmpOp::Le => {
                        a.ucomisd(bx, ax);
                        a.jcc(Cc::B, lbl_else);
                    }
                    CmpOp::Gt => {
                        a.ucomisd(ax, bx);
                        a.jcc(Cc::Be, lbl_else);
                    }
                    CmpOp::Ge => {
                        a.ucomisd(ax, bx);
                        a.jcc(Cc::B, lbl_else);
                    }
                    CmpOp::Eq => {
                        a.ucomisd(ax, bx);
                        a.jcc(Cc::P, lbl_else);
                        a.jcc(Cc::Ne, lbl_else);
                    }
                    CmpOp::Neq => {
                        let lbl_then = a.buf.new_label();
                        a.ucomisd(ax, bx);
                        a.jcc(Cc::P, lbl_then);
                        a.jcc(Cc::E, lbl_else);
                        a.buf.bind(lbl_then);
                    }
                }
            }
            HirOp::I32Cmp { op, a: va, b: vb } => {
                let (ag, bg) = match (
                    self.lir.val_loc[va.0 as usize],
                    self.lir.val_loc[vb.0 as usize],
                ) {
                    (Loc::GpReg(ra), Loc::GpReg(rb)) => {
                        (ALLOC_GP[ra as usize], ALLOC_GP[rb as usize])
                    }
                    _ => {
                        self.load_gp(SCR0, va);
                        self.load_gp(SCR1, vb);
                        (SCR0, SCR1)
                    }
                };
                let false_cc = match op {
                    CmpOp::Lt => Cc::Ge,
                    CmpOp::Le => Cc::G,
                    CmpOp::Gt => Cc::Le,
                    CmpOp::Ge => Cc::L,
                    CmpOp::Eq => Cc::Ne,
                    CmpOp::Neq => Cc::E,
                };
                let mut a = X64Asm::new(&mut self.buf);
                a.cmp32_rr(ag, bg);
                a.jcc(false_cc, lbl_else);
            }
            _ => unreachable!(),
        }
    }

    fn predict_object(&self, val: ValId) -> bool {
        match self.hir.inst(val).op {
            HirOp::LoadObjSlotPoly { .. } => true,
            HirOp::GetById { ic, .. } => self.hir.inline_pairs.iter().any(|&(site, _)| site == ic),
            _ => false,
        }
    }

    pub(super) fn emit_to_truthy(&mut self, dst: ValId, val: ValId) {
        self.truthy(val, None);
        self.store_gp(dst, SCR0);
    }

    // @ref LLP 0032.002#2.3 — the branch alone consumes this conversion.
    // Fall through on objects. Other tags take the ordinary tests and
    // rejoin at the original edges, before their moves and fuel checks.
    fn truthy(&mut self, val: ValId, branch: Option<Label>) {
        self.load_gp(SCR0, val);
        let lbl_done = self.buf.new_label();
        let lbl_true = if branch.is_some() { lbl_done } else { self.buf.new_label() };
        let lbl_false = branch.unwrap_or_else(|| self.buf.new_label());
        let lbl_check_num = self.buf.new_label();
        let lbl_check_str = self.buf.new_label();
        // @ref LLP 0032.002#2.3 — the cache predicts a likely object. Check the
        // actual tag and retain the complete conversion for other payloads.
        let object_first = self.predict_object(val)
            && std::env::var_os("IBEX_JIT_NO_TRUTHY_OBJECT").is_none();
        let mut a = X64Asm::new(&mut self.buf);
        if object_first {
            let other = a.buf.new_label();
            super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, other);
            if branch.is_none() {
                a.mov_ri32(SCR0, 1);
            }
            a.buf.set_section(Section::Far);
            a.buf.bind(other);
        }
        a.mov_ri64(SCR1, VAL_ETAG_TRUE);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, lbl_true);
        a.mov_ri64(SCR1, VAL_ETAG_FALSE);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, lbl_false);
        a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, lbl_false);
        a.mov_ri64(SCR1, VAL_ETAG_NULL);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, lbl_false);
        a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::B, lbl_check_num);
        a.mov_rr(SCR2, SCR0);
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.and_rr(SCR2, SCR1);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::E, lbl_true);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::E, lbl_check_str);
        a.mov_ri64(SCR1, VAL_PTAG_BIGINT);
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::Ne, lbl_true);
        a.mov32_rr(SCR0, SCR0);
        // @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — external
        // BigInts cannot be zero. Inline values use all 64 bits of the payload.
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.shr32_imm(SCR1, 16);
        a.jcc(Cc::Ne, lbl_true);
        let payload = core::mem::offset_of!(ibex_heap::BigIntCell, inline_i64);
        a.mov_rm64_sib(SCR0, R_CAGE, SCR0, 1, payload as i32);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, lbl_true);
        a.jmp(lbl_false);

        a.buf.bind(lbl_check_str);
        a.mov32_rr(SCR0, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, lbl_true);
        a.jmp(lbl_false);

        a.buf.bind(lbl_check_num);
        a.movq_xmm_gpr(F_SCR0, SCR0);
        a.xor32_rr(SCR1, SCR1);
        a.movq_xmm_gpr(F_SCR1, SCR1);
        a.ucomisd(F_SCR0, F_SCR1);
        a.jcc(Cc::P, lbl_false);
        a.jcc(Cc::E, lbl_false);

        if branch.is_some() {
            if object_first {
                a.jmp(lbl_done);
                a.buf.set_section(Section::Hot);
            }
            a.buf.bind(lbl_done);
            return;
        }
        a.buf.bind(lbl_true);
        a.mov_ri32(SCR0, 1);
        a.jmp(lbl_done);
        a.buf.bind(lbl_false);
        a.xor32_rr(SCR0, SCR0);
        if object_first {
            a.jmp(lbl_done);
            a.buf.set_section(Section::Hot);
        }
        a.buf.bind(lbl_done);
    }
}

fn align16(buf: &mut CodeBuf) {
    while (buf.cur_buf().len() & 15) != 0 {
        buf.emit_u8(0x90);
    }
}

mod indexed;
use indexed::probe_typed_array;

/// `JitStubId::GetByVal`: Inputs `SCR0 = obj`, `SCR1 = key`. Outputs `SCR0 = val`, `SCR1 = 1` on hit; `SCR1 = 0` on miss.
pub(super) fn emit_vm_get_by_val(buf: &mut CodeBuf, lbl: Label, unpack_lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let mut a = X64Asm::new(buf);
    let lbl_miss = a.buf.new_label();
    let lbl_hit = a.buf.new_label();
    let lbl_str_obj = a.buf.new_label();
    let compact = std::env::var_os("IBEX_JIT_NO_INDEXED_TAGS").is_none();
    a.mov_rr(SCR2, SCR0);
    indexed::compare_tag(&mut a, VAL_PTAG_OBJECT, compact);
    a.jcc(Cc::Ne, lbl_str_obj);
    let lbl_str_key = a.buf.new_label();
    a.mov_ri64(SCR3, 0x41E0_0000_0000_0000u64);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::Ae, lbl_str_key);
    a.movq_xmm_gpr(F_SCR0, SCR1);
    a.cvttsd2si_r64(SCR3, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, SCR3);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR2, SCR0);
    let lbl_ta_load = a.buf.new_label();
    let array_first = std::env::var_os("IBEX_JIT_NO_ARRAY_FIRST").is_none();
    if !array_first {
        probe_typed_array(&mut a, lbl_ta_load, lbl_miss, false);
    }
    indexed::compare_length(&mut a, Gpr::Rdi, 4, compact);
    a.jcc(Cc::Ae, lbl_miss);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    a.mov32_rr(SCR0, Gpr::Rdi);
    a.and32_ri(SCR0, 0xFF);
    let lbl_ta = a.buf.new_label();
    a.cmp32_ri(SCR0, CELL_ARRAY as i32);
    a.jcc(Cc::Ne, lbl_ta);
    a.test32_ri(Gpr::Rdi, C_FLAG_ARRAY_HAS_INDEX_PROPS);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, lbl_miss);
    indexed::compare_length(&mut a, SCR0, DA_OFF_LEN as i32, compact);
    a.jcc(Cc::Ae, lbl_miss);
    a.shr32_imm(Gpr::Rdi, 16);
    let lbl_sv_arr = a.buf.new_label();
    a.test32_rr(Gpr::Rdi, Gpr::Rdi);
    a.jcc(Cc::Ne, lbl_sv_arr);
    a.mov32_rr(SCR3, SCR3);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, DA_OFF_DATA as i32);
    a.mov_rm64_sib(SCR0, SCR2, SCR3, 8, 0);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_sv_arr);
    a.mov32_rr(SCR3, SCR3);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, lbl_miss);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    indexed::expand_element(&mut a, lbl_hit, compact);
    a.call_rel(unpack_lbl);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_ta);
    a.cmp32_ri(SCR0, CELL_TYPED_ARRAY as i32);
    a.jcc(Cc::Ne, lbl_miss);
    if array_first {
        probe_typed_array(&mut a, lbl_ta_load, lbl_miss, false);
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    }
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
    a.shr32_imm(Gpr::Rdi, 16);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, Gpr::Rdi);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
    a.test32_ri(SCR3, ibex_heap::ept_core::EPT_ARENA_BIT);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR1, SCR3);
    a.and32_ri(SCR1, ibex_heap::ept_core::EPT_INDEX_MASK);
    a.mov_rm32(SCR0, R_VM, VM_OFF_EPT_LEN as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ae, lbl_miss);
    a.shl32_imm(SCR1, 4);
    a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_EPT_ENTRIES as i32);
    a.add_rr(Gpr::Rdi, SCR1);
    a.shr32_imm(SCR3, ibex_heap::ept_core::EPT_GEN_SHIFT as u8);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, lbl_miss);
    a.shl32_imm(SCR3, 16);
    a.mov_ri32(SCR0, ibex_heap::ept_core::EPT_KIND_BUFFER as i32);
    a.or32_rr(SCR3, SCR0);
    a.mov_rm32(SCR0, Gpr::Rdi, 12);
    a.and32_ri(SCR0, 0x00FF_00FF);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_OFFSET as i32);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, TA_OFF_BYTE_LEN as i32);
    a.add_rr(SCR0, SCR3);
    a.mov_rm32(SCR1, Gpr::Rdi, 8);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::B, lbl_miss);
    a.mov_rm64(SCR1, Gpr::Rdi, 0);
    a.add_rr(SCR1, SCR3);
    indexed::cache_entry(&mut a, SCR0);
    a.mov_mr32(Gpr::Rdi, 0, SCR2);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.mov_mr32(Gpr::Rdi, 4, SCR0);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    a.mov_mr32(Gpr::Rdi, 8, SCR0);
    a.mov_mr64(Gpr::Rdi, 16, SCR1);
    a.mov_rr(SCR2, SCR1);
    a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8);
    a.mov_rm32(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.buf.bind(lbl_ta_load);
    let lbl_ta_i32 = a.buf.new_label();
    let lbl_ta_u32 = a.buf.new_label();
    let lbl_ta_u8 = a.buf.new_label();
    a.cmp32_ri(Gpr::Rdi, 8);
    a.jcc(Cc::Ne, lbl_ta_i32);
    a.mov_rm64_sib(SCR0, SCR2, SCR3, 8, 0);
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::B, lbl_hit);
    a.mov_ri64(SCR0, VAL_CANONICAL_NAN);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_ta_i32);
    a.cmp32_ri(Gpr::Rdi, 5);
    a.jcc(Cc::Ne, lbl_ta_u32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_ta_u32);
    a.cmp32_ri(Gpr::Rdi, 6);
    a.jcc(Cc::Ne, lbl_ta_u8);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cvtsi2sd_r64(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_ta_u8);
    a.cmp32_ri(Gpr::Rdi, 0);
    a.jcc(Cc::Ne, lbl_miss);
    a.movzx_rm8_sib(SCR0, SCR2, SCR3, 1, 0);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.buf.bind(lbl_hit);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_str_obj);
    // SCR2 still holds the receiver tag from the object test.
    indexed::compare_extracted_tag(&mut a, VAL_PTAG_STRING, compact);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri64(SCR3, 0x41E0_0000_0000_0000u64);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::Ae, lbl_miss);
    a.movq_xmm_gpr(F_SCR0, SCR1);
    a.cvttsd2si_r64(SCR3, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, SCR3);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR2, SCR0);
    indexed::compare_length(&mut a, SCR0, 4, compact);
    a.jcc(Cc::Ae, lbl_miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
    a.and32_ri(SCR0, 0xFF | C_FLAG_TWO_BYTE);
    let lbl_str_slice = a.buf.new_label();
    a.cmp32_ri(SCR0, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, lbl_str_slice);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
    let lbl_str_byte = a.buf.new_label();
    a.buf.bind(lbl_str_byte);
    a.movzx_rm8_sib(SCR0, SCR2, SCR3, 1, 0);
    a.cmp32_ri(SCR0, 128);
    a.jcc(Cc::Ae, lbl_miss);
    a.mov_rm64(SCR2, R_VM, VM_OFF_ASCII_CHARS as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR0, 4, 0);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, lbl_miss);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_str_slice);
    a.cmp32_ri(SCR0, CELL_STRING_SLICE as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, STR_SLICE_OFF_BYTE_OFF as i32);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, STR_SLICE_OFF_PARENT as i32);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
    a.and32_ri(SCR0, 0xFF | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR0, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.add32_rr(SCR3, Gpr::Rdi);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
    a.jmp(lbl_str_byte);

    a.buf.bind(lbl_str_key);
    a.mov_rr(SCR2, SCR1);
    indexed::compare_tag(&mut a, VAL_PTAG_STRING, compact);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    a.mov32_rr(SCR3, Gpr::Rdi);
    a.and32_ri(SCR3, 0xFF);
    a.cmp32_ri(SCR3, CELL_OBJECT as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR1, SCR1);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR1, 1, 0);
    a.test32_ri(SCR3, C_FLAG_TWO_BYTE);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR1, 1, 8);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, lbl_miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    a.imul32_rri(SCR3, SCR3, 40503);
    a.imul32_rri(Gpr::Rdi, SCR0, 2654435761);
    a.xor32_rr(SCR3, Gpr::Rdi);
    a.and32_ri(SCR3, 4094);
    a.shl32_imm(SCR3, 4);
    a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_BY_VAL_GET as i32);
    a.add_rr(Gpr::Rdi, SCR3);
    let lbl_bv_hit = a.buf.new_label();
    let lbl_bv_way1 = a.buf.new_label();
    let short_keys = std::env::var_os("IBEX_JIT_NO_SHORT_KEYS").is_none();
    let contents = short_keys.then(|| a.buf.new_label());
    let overflow = short_keys.then(|| a.buf.new_label());
    let slot = a.buf.new_label();
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_SHAPE_ID as i32);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ne, lbl_bv_way1);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_KEY_STR as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::E, lbl_bv_hit);
    if let Some(content) = contents {
        a.jmp(content);
    }
    a.buf.bind(lbl_bv_way1);
    a.add_ri32(Gpr::Rdi, SIZE_BY_VAL_ENTRY as i32);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_SHAPE_ID as i32);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_KEY_STR as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::Ne, contents.unwrap_or(lbl_miss));

    a.buf.bind(lbl_bv_hit);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_SLOT_KIND as i32);
    a.mov32_rr(SCR0, SCR3);
    a.shr32_imm(SCR0, 24);
    a.cmp32_ri(SCR0, C_PIC_OWN_INLINE as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.and32_ri(SCR3, 0x00FF_FFFF);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
    a.shr32_imm(SCR0, 16);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ae, overflow.unwrap_or(lbl_miss));
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
    a.buf.bind(slot);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, lbl_miss);
    a.call_rel(unpack_lbl);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_miss);
    a.xor32_rr(SCR1, SCR1);
    a.ret();
    if let Some(content) = contents {
        a.buf.bind(content);
        indexed::match_short_key(&mut a, lbl_bv_hit, lbl_miss);
    }
    if let Some(label) = overflow {
        a.buf.bind(label);
        indexed::read_overflow(&mut a, slot, lbl_miss);
    }
}

/// `JitStubId::PutByVal`: Inputs `SCR0 = obj`, `SCR1 = key`, `SCR3 = val`. Output `SCR1 = 1` on hit, `0` on miss.
pub(super) fn emit_vm_put_by_val(buf: &mut CodeBuf, lbl: Label, pack_lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let mut a = X64Asm::new(buf);
    let lbl_miss = a.buf.new_label();
    let lbl_hit = a.buf.new_label();
    let lbl_str_key = a.buf.new_label();
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR3);
    a.mov_rr(SCR2, SCR0);
    a.mov_ri64(SCR3, VAL_PTAG_MASK);
    a.and_rr(SCR2, SCR3);
    a.mov_ri64(SCR3, VAL_PTAG_OBJECT);
    a.cmp_rr(SCR2, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri64(SCR3, 0x41E0_0000_0000_0000u64);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::Ae, lbl_str_key);
    a.mov_rm64(SCR3, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_ri64(SCR2, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR3, SCR2);
    let objects = std::env::var_os("IBEX_JIT_NO_OBJ_PUT").is_none().then(|| a.buf.new_label());
    a.jcc(Cc::Ae, objects.unwrap_or(lbl_miss));
    a.movq_xmm_gpr(F_SCR0, SCR1);
    a.cvttsd2si_r64(SCR3, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, SCR3);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR2, SCR0);
    let lbl_ta_store = a.buf.new_label();
    let array_first = std::env::var_os("IBEX_JIT_NO_ARRAY_FIRST").is_none();
    if !array_first {
        probe_typed_array(&mut a, lbl_ta_store, lbl_miss, true);
    }
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 4);
    a.cmp32_rr(SCR3, Gpr::Rdi);
    a.jcc(Cc::Ae, lbl_miss);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    a.mov32_rr(SCR0, Gpr::Rdi);
    a.and32_ri(SCR0, 0xFF);
    let lbl_ta = a.buf.new_label();
    a.cmp32_ri(SCR0, CELL_ARRAY as i32);
    a.jcc(Cc::Ne, lbl_ta);
    a.test32_ri(Gpr::Rdi, C_FLAG_FROZEN | C_FLAG_ARRAY_HAS_INDEX_PROPS);
    a.jcc(Cc::Ne, lbl_miss);
    a.shr32_imm(Gpr::Rdi, 16);
    let values = std::env::var_os("IBEX_JIT_NO_PLAIN_SMI").is_none().then(|| a.buf.new_label());
    if values.is_some() {
        a.cmp32_ri(Gpr::Rdi, ibex_heap::ElementsKind::HoleyValues as i32);
        a.jcc(Cc::A, lbl_miss);
    } else {
        a.test32_rr(Gpr::Rdi, Gpr::Rdi);
        a.jcc(Cc::Ne, lbl_miss);
    }
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, lbl_miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, DA_OFF_LEN as i32);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ae, lbl_miss);
    a.mov32_rr(SCR3, SCR3);
    if let Some(label) = values {
        a.test32_rr(Gpr::Rdi, Gpr::Rdi);
        a.jcc(Cc::Ne, label);
    }
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, DA_OFF_DATA as i32);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.lea_sib(SCR2, SCR2, SCR3, 8, 0);
    a.mov_mr64(SCR2, 0, SCR0);
    a.jmp(lbl_hit);

    // @ref LLP 0032.001#2.3 — only overwrite an existing small integer.
    // No hole can bypass a prototype setter. No allocation or barrier is needed.
    if let Some(label) = values {
        const { assert!(DA_OFF_LEN == SVA_OFF_LEN); }
        a.buf.bind(label);
        a.lea_sib(SCR2, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
        a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
        a.and32_ri(SCR0, SV_TAG_MASK);
        a.cmp32_ri(SCR0, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        super::x86_64_vm_stubs::pack_number(&mut a, Gpr::Rdi, lbl_miss);
        a.mov_mr32_sib(SCR2, SCR3, 4, 0, Gpr::Rdi);
        a.jmp(lbl_hit);
    }

    a.buf.bind(lbl_ta);
    a.cmp32_ri(SCR0, CELL_TYPED_ARRAY as i32);
    a.jcc(Cc::Ne, lbl_miss);
    if array_first {
        probe_typed_array(&mut a, lbl_ta_store, lbl_miss, true);
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    }
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
    a.shr32_imm(Gpr::Rdi, 16);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, Gpr::Rdi);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
    a.test32_ri(SCR3, ibex_heap::ept_core::EPT_ARENA_BIT);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR1, SCR3);
    a.and32_ri(SCR1, ibex_heap::ept_core::EPT_INDEX_MASK);
    a.mov_rm32(SCR0, R_VM, VM_OFF_EPT_LEN as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ae, lbl_miss);
    a.shl32_imm(SCR1, 4);
    a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_EPT_ENTRIES as i32);
    a.add_rr(Gpr::Rdi, SCR1);
    a.shr32_imm(SCR3, ibex_heap::ept_core::EPT_GEN_SHIFT as u8);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, lbl_miss);
    a.shl32_imm(SCR3, 16);
    a.mov_ri32(SCR0, ibex_heap::ept_core::EPT_KIND_BUFFER as i32);
    a.or32_rr(SCR3, SCR0);
    a.mov_rm32(SCR0, Gpr::Rdi, 12);
    a.and32_ri(SCR0, 0x00FF_00FF);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_OFFSET as i32);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, TA_OFF_BYTE_LEN as i32);
    a.add_rr(SCR0, SCR3);
    a.mov_rm32(SCR1, Gpr::Rdi, 8);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::B, lbl_miss);
    a.mov_rm64(SCR1, Gpr::Rdi, 0);
    a.add_rr(SCR1, SCR3);
    indexed::cache_entry(&mut a, SCR0);
    a.mov_mr32(Gpr::Rdi, 0, SCR2);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.mov_mr32(Gpr::Rdi, 4, SCR0);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    a.mov_mr32(Gpr::Rdi, 8, SCR0);
    a.mov_mr64(Gpr::Rdi, 16, SCR1);
    a.mov_rr(SCR2, SCR1);
    a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8);
    a.mov_rm32(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.buf.bind(lbl_ta_store);
    let lbl_ta_w32 = a.buf.new_label();
    a.cmp32_ri(Gpr::Rdi, 8);
    a.jcc(Cc::Ne, lbl_ta_w32);
    a.lea_sib(SCR2, SCR2, SCR3, 8, 0);
    a.mov_mr64(SCR2, 0, SCR0);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_ta_w32);
    let lbl_ta_w32_go = a.buf.new_label();
    let lbl_ta_w8 = a.buf.new_label();
    a.cmp32_ri(Gpr::Rdi, 5);
    a.jcc(Cc::E, lbl_ta_w32_go);
    a.cmp32_ri(Gpr::Rdi, 6);
    a.jcc(Cc::Ne, lbl_ta_w8);
    a.buf.bind(lbl_ta_w32_go);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(SCR0, F_SCR0);
    a.mov_ri64(SCR1, i64::MIN as u64);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, lbl_miss);
    a.mov_mr32_sib(SCR2, SCR3, 4, 0, SCR0);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_ta_w8);
    a.cmp32_ri(Gpr::Rdi, 0);
    a.jcc(Cc::Ne, lbl_miss);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(SCR0, F_SCR0);
    a.mov_ri64(SCR1, i64::MIN as u64);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, lbl_miss);
    a.buf.emit_bytes(&[0x88, 0x04, 0x32]);
    a.buf.bind(lbl_hit);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_str_key);
    a.mov_rr(SCR2, SCR1);
    a.mov_ri64(SCR3, VAL_PTAG_MASK);
    a.and_rr(SCR2, SCR3);
    a.mov_ri64(SCR3, VAL_PTAG_STRING);
    a.cmp_rr(SCR2, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR2, SCR0);
    a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 0);
    a.mov32_rr(SCR3, Gpr::Rdi);
    a.and32_ri(SCR3, 0xFF | C_FLAG_FROZEN);
    a.cmp32_ri(SCR3, CELL_OBJECT as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR1, SCR1);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR1, 1, 0);
    a.test32_ri(SCR3, C_FLAG_TWO_BYTE);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR1, 1, 8);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, lbl_miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
    a.imul32_rri(SCR3, SCR3, 40503);
    a.imul32_rri(Gpr::Rdi, SCR0, 2654435761);
    a.xor32_rr(SCR3, Gpr::Rdi);
    a.and32_ri(SCR3, 4094);
    a.shl32_imm(SCR3, 4);
    a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_BY_VAL_PUT as i32);
    a.add_rr(Gpr::Rdi, SCR3);
    let lbl_bp_hit = a.buf.new_label();
    let lbl_bp_way1 = a.buf.new_label();
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_SHAPE_ID as i32);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ne, lbl_bp_way1);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_KEY_STR as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::E, lbl_bp_hit);
    a.buf.bind(lbl_bp_way1);
    a.add_ri32(Gpr::Rdi, SIZE_BY_VAL_ENTRY as i32);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_SHAPE_ID as i32);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_KEY_STR as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::Ne, lbl_miss);

    a.buf.bind(lbl_bp_hit);
    a.mov32_rr(SCR0, SCR2);
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
    a.sub32_rr(SCR0, SCR3);
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ae, lbl_miss);
    a.mov_rm32(SCR3, Gpr::Rdi, BV_OFF_SLOT_KIND as i32);
    a.mov32_rr(SCR0, SCR3);
    a.shr32_imm(SCR0, 24);
    let lbl_bp_ok_kind = a.buf.new_label();
    a.cmp32_ri(SCR0, C_PIC_OWN_INLINE as i32);
    a.jcc(Cc::E, lbl_bp_ok_kind);
    a.cmp32_ri(SCR0, C_PIC_ADD_INLINE as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.buf.bind(lbl_bp_ok_kind);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);
    a.and32_ri(SCR3, 0x007F_FFFF);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
    a.shr32_imm(SCR0, 16);
    a.cmp32_rr(SCR3, SCR0);
    a.jcc(Cc::Ae, lbl_miss);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR3);
    a.mov_rm32(SCR0, Gpr::Rdi, BV_OFF_NEW_SHAPE_ID as i32);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 24, SCR0);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.call_rel(pack_lbl);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, lbl_miss);
    a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.lea_sib(Gpr::Rdi, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
    a.mov_mr32_sib(Gpr::Rdi, SCR3, 4, 0, SCR0);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
    a.cmp32_ri(SCR0, C_PIC_ADD_INLINE as i32);
    a.jcc(Cc::Ne, lbl_hit);
    a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 24);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR3);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_miss);
    a.xor32_rr(SCR1, SCR1);
    a.ret();

    if let Some(label) = objects {
        a.buf.bind(label);
        indexed::put_object(&mut a, lbl_hit, lbl_miss);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn indexed_stubs_preserve_slot_shape_signed_zero_setters_and_typed_views() {
    let source = r#"
        "use strict";
        function put(a, i, v) {
            if (i < 0) return 0;
            a[i] = v;
            return a[i];
        }
        function run() {
            const a = [{}, 0, 3];
            const holey = [{}];
            holey[4] = 9;
            for (let t = 0; t < 30; t++)
                if (put(a, 1, t) !== t || put(holey, 4, -t) !== -t) return 0;
            const values = [-268435456, 268435455, -268435457, 268435456,
                            1.5, -0, NaN, Infinity, undefined, "s", {}];
            for (let v of values) {
                a[1] = 7;
                if (!Object.is(put(a, 1, v), v)) return 0;
            }
            const ints = new Int16Array(3), doubles = new Float64Array(2);
            for (let t = 0; t < 10; t++) {
                if (put(ints, 1, 65536 + t) !== t || put(a, 2, t) !== t) return 0;
                if (!Object.is(put(doubles, 1, -0), -0)) return 0;
            }
            let seen = 0;
            const proto = {set 2(v) { seen += v }, get 2() { return 66 }};
            Object.setPrototypeOf(holey, proto);
            if (put(holey, 2, 4) !== 66 || seen !== 4) return 0;
            Object.defineProperty(a, 1, {
                set(v) { seen += v }, get() { return 77 }
            });
            if (put(a, 1, 3) !== 77 || seen !== 7) return 0;
            const frozen = Object.freeze([{}, 13]);
            try { put(frozen, 1, 42) } catch (e) {}
            return frozen[1] === 13 ? 1 : 0;
        }
        globalThis.result = run();
    "#;
    crate::slots::check_storage_case(source, 1.0, |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::PutByVal { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn polymorphic_truthiness_checks_the_live_tag() {
    FIELD_BRANCH.set(false);
    let source = r#"
        function predicate(a, b) {
            let count = 0;
            for (let i = 0; i < 30; ++i) {
                const o = i % 2 ? a : b;
                count += o.field ? 1 : 0;
            }
            return count;
        }
        const a = {field:{}}, b = {pad: 0, field:[]};
        let count = 0;
        for (let i = 0; i < 20; ++i) count += predicate(a, b);
        const values = [null, undefined, false, 0, -0, NaN, "", 0n,
                        1n, -1n, 4294967296n, 18446744073709551616n, Symbol("id"), {}, [], true];
        for (let i = 0; i < values.length; ++i) {
            a.field = values[i];
            count += predicate(a, b);
        }
        globalThis.result = count;
    "#;
    crate::slots::check_storage_case(source, 960.0, |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::ToTruthy(v)
            if matches!(h.inst(v).op, HirOp::LoadObjSlotPoly { .. })))
    });
    if std::env::var_os("IBEX_JIT_NO_FIELD_BRANCH").is_none() {
        assert!(FIELD_BRANCH.get());
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0029#3.1 — only the initial linear sequence of loads into
    // roots can be consumed here. A branch to this block must still reload.
    pub(super) fn entry_prefix(&self) -> usize {
        let block = &self.hir.blocks[0];
        if self.hir.entry_bc_pc != 0 || !block.preds.is_empty() || self.lir.num_root_slots > 64 {
            return 0;
        }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let eligible = self.lir.methods.iter().any(|m| m.id == self.hir.fn_id)
            || (self.buf.factory_checks && self.lir.leaf_copy.is_none()
                && std::env::var_os("IBEX_JIT_NO_FACTORY_ROOTS").is_none())
            || (self.hir.insts.iter().any(|i| self.empty_cell(i).is_some())
                && std::env::var_os("IBEX_JIT_NO_EMPTY_CELLS").is_none());
        #[cfg(not(all(unix, feature = "jit", target_arch = "x86_64")))]
        let eligible = false;
        if !eligible { return 0; }
        let mut prefix = 0;
        for (i, id) in block.insts.iter().enumerate() {
            let inst = &self.hir.insts[id.0 as usize];
            if inst.dead { continue; }
            if !matches!(inst.op, HirOp::EntryReg(_))
                || !matches!(self.lir.val_loc[inst.val.0 as usize], Loc::RootSlot(_))
            {
                break;
            }
            prefix = i + 1;
        }
        if prefix > 0 && std::env::var_os("IBEX_JIT_NO_ENTRY_ROOTS").is_some() { 0 } else { prefix }
    }

    // SCR0 is the new stack pointer. SCR2 holds the frame registers
    // whenever the prefix is nonempty. Neither path has a safepoint.
    pub(super) fn initialize_roots(&mut self, nroots: i32, prefix: usize) {
        use super::x86_64::R_ROOTS;
        let mut a = X64Asm::new(&mut self.buf);
        let mut mask = 0u64;
        for id in &self.hir.blocks[0].insts[..prefix] {
            let inst = &self.hir.insts[id.0 as usize];
            if inst.dead { continue; }
            let HirOp::EntryReg(reg) = inst.op else { unreachable!() };
            let Loc::RootSlot(slot) = self.lir.val_loc[inst.val.0 as usize] else { unreachable!() };
            a.mov_rm64(SCR3, SCR2, i32::from(reg) * 8);
            a.mov_mr64(R_ROOTS, i32::from(slot) * 8, SCR3);
            mask |= 1 << slot;
        }
        if prefix == 0 { a.mov_mr64(R_VM, VM_OFF_JIT_ROOT_SP as i32, SCR0); }
        a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        let mut slot = 0;
        let mut vector = false;
        while slot < nroots {
            if mask & 1 == 0 {
                if prefix > 0 && slot + 1 < nroots && mask & 2 == 0 {
                    if !vector {
                        a.movq_xmm_gpr(F_SCR0, SCR1);
                        a.punpcklqdq(F_SCR0, F_SCR0);
                        vector = true;
                    }
                    a.movdqu_mr(R_ROOTS, slot * 8, F_SCR0);
                    slot += 1;
                    mask >>= 1;
                } else {
                    a.mov_mr64(R_ROOTS, slot * 8, SCR1);
                }
            }
            slot += 1;
            mask >>= 1;
        }
        if prefix != 0 { a.mov_mr64(R_VM, VM_OFF_JIT_ROOT_SP as i32, SCR0); }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn rooted_arguments_survive_calls_branches_and_getter_replay() {
    let source = r#"
        function pick(o, k) { return {o, k}; }
        function pair(a, b, count, missing) {
            if (count === undefined) return a.n + b.n;
            let n = 0;
            for (let i = 0; i < count; ++i) {
                const node = pick(i & 1 ? a : b, i);
                n += node.o.n + a.n + b.n + node.k;
            }
            if (missing !== undefined) throw missing;
            if (count > 4) n += pair(b, a);
            return n;
        }
        let sum = 0, hits = 0;
        const a = {n: 2}, b = {n: 7};
        for (let i = 0; i < 32; ++i) sum += pair(a, b, 5);
        const g = {get n(){ ++hits; return 3; }};
        sum += pair(g, b, 5);
        globalThis.result = sum + hits * 1000;
    "#;
    crate::slots::check_storage_case(source, 10945.0, |h| {
        h.entry_bc_pc == 0 && h.blocks[0].insts.iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|inst| !inst.dead)
            .take_while(|inst| matches!(inst.op, HirOp::EntryReg(_)))
            .count() == 4
    });
    // With no root slots available, the prologue must leave the caller's
    // stack pointer untouched and resume at the original entry.
    let bc = ibex_compile::compile_source(source, &Default::default()).unwrap();
    let mut vm = ibex_vm::Vm::new(ibex_vm::VmConfig {
        lockdown: false,
        ..Default::default()
    }).unwrap();
    crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
    let initial = vm.state.jit_root_sp;
    assert!(!initial.is_null());
    vm.state.jit_root_end = initial;
    assert!(matches!(vm.run_module_stepped(bc).unwrap(), ibex_vm::RunOutcome::Completed(_)));
    assert_eq!(vm.state.jit_root_sp, initial);
    assert_eq!(vm.get_global("result").as_f64(), Some(10945.0));
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.4 — other predecessors always take normal entry.
    pub(super) fn start_block(&mut self, bi: usize) {
        self.buf.set_section(Section::Hot);
        let lbl = self.bb_labels[bi];
        self.buf.bind(lbl);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        self.parent_block(bi);
        #[cfg(feature = "jit")]
        if self.buf.parent_slot.is_none() { self.emit_loop_prefix(bi); }
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        self.enter_composite_successor(bi);
    }

    pub(super) fn emit_blocks(&mut self, entry: usize) -> Result<(), String> {
        let mut aliases = Vec::new();
        let mut bi = 0;
        while bi < self.hir.blocks.len() {
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if self.emit_packed_predicate(bi).is_some() {
                bi += 2;
                continue;
            }
            if let Some(pair) = self.emit_block(bi, if bi == 0 { entry } else { 0 })? {
                aliases.push(pair);
                bi += 1;
            }
            bi += 1;
        }
        self.buf.parent_slot = None;
        // A loop prefix may jump to a skipped block even with no other HIR edges.
        for (from, to) in aliases.into_iter().rev() {
            self.buf.labels[from.0 as usize] = self.buf.labels[to.0 as usize];
            #[cfg(test)]
            FORWARDED.set(true);
        }
        Ok(())
    }

    // @ref LLP 0032.003#2.2 — a forward branch over an empty jump can
    // target the jump's destination and fall through on the other edge.
    pub(super) fn forward_else(&self, bi: usize, yes: BlockId, no: BlockId) -> Option<BlockId> {
        if no.0 as usize != bi + 1 || yes.0 as usize != bi + 2 {
            return None;
        }
        let block = &self.hir.blocks[bi + 1];
        let Terminator::Jump { target, args, is_backedge: false } = &block.term else {
            return None;
        };
        (target.0 > no.0
            && block.preds == [self.hir.blocks[bi].id]
            && block.params.is_empty()
            && args.is_empty()
            && block.insts.iter().all(|i| self.hir.insts[i.0 as usize].dead)
            && std::env::var_os("IBEX_JIT_NO_FORWARD_ELSE").is_none())
        .then_some(*target)
    }
}

#[cfg(test)]
thread_local! {
    static FORWARDED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static FIELD_BRANCH: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn forward_jumps_keep_both_comparison_edges_and_backedge_fuel() {
    FORWARDED.set(false);
    let source = r#"
        function step(a, n) {
            var j=0, sum=0;
            while (j<n) {
                if (a[j] < 5) sum=sum+2;
                else sum=sum-1;
                j++;
            }
            return sum;
        }
        let total=0;
        for (let k=0;k<80;k++) total+=step([1,4,5,9,3,7,0,2],8);
        globalThis.result=total;
    "#;
    crate::slots::check_storage_case(source, 560.0, |h| {
        h.blocks.iter().any(|b| matches!(b.term, Terminator::Branch { then_backedge: true, .. }))
    });
    if std::env::var_os("IBEX_JIT_NO_FORWARD_ELSE").is_none() {
        assert!(FORWARDED.get());
    }
}
