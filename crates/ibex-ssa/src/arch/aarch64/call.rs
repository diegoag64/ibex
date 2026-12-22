//! @ref LLP 0032.002#2.1 — keep the caller compiled across a compact call.
use super::*;
#[cfg(target_os = "macos")]
pub(crate) mod mismatch;
#[cfg(target_os = "macos")]
pub(crate) mod composition;
#[cfg(target_os = "macos")]
pub(crate) mod readers;

// @ref LLP 0032.002#2.2 — AOT_SITE_* in dispatch_abi.h reads these four fields.
pub(in crate::arch) fn compact_site(pc: u32, post_pc: u32, dst: u8, argc: usize) -> Option<u64> {
    let len = u8::try_from(post_pc.checked_sub(pc)?).ok()?;
    let argc = u16::try_from(argc).ok()?;
    if len == 0 {
        return None;
    }
    Some(u64::from(pc) | (u64::from(len) << 32) | (u64::from(dst) << 40) | (u64::from(argc) << 48))
}

// @ref LLP 0032.002#2.4 — probe only ordinary closures. Preserve both
// operands in X2 and X3 for the full check on a miss.
fn ordinary_instance(a: &mut Arm64Asm<'_>, row: u8, slow: Label, done: Label) {
    use core::mem::offset_of;
    use ibex_heap::ClosureCell;
    const {
        assert!(core::mem::size_of::<ibex_vm::abi::InstanceOfEntry>() == 16);
        assert!(SV_TAG_OBJECT == 0);
    }
    assert!(usize::from(row) < ibex_vm::abi::INSTANCEOF_CACHE_LEN);
    a.cmp_pointer_tag(3, 0, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, slow);
    a.cbz_w(3, slow);
    a.add_x_uxtw(0, X_CAGE, 3);
    a.ldrb_w(1, 0, 0);
    a.cmp_w_imm(1, u32::from(CELL_CLOSURE));
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(4, 0, offset_of!(ClosureCell, props) as u32);
    a.ldr_w(5, 0, offset_of!(ClosureCell, proto) as u32);
    a.cbz_w(4, slow);
    a.cbz_w(5, slow);
    a.add_x_uxtw(4, X_CAGE, 4);
    a.ldr_w(6, 4, 4);
    a.ldrb_w(7, 4, 0);
    a.cmp_w_imm(7, u32::from(CELL_OBJECT));
    a.b_cond(ArmCond::Ne, slow);
    a.cbz_w(6, slow);
    a.ldr_x(7, X_VM, VM_OFF_INSTANCEOF_CACHE as u32);
    a.add_x_imm(7, 7, u32::from(row) * 16);
    a.ldr_w(8, 7, IOE_OFF_RHS_PROPS_SHAPE as u32);
    a.cmp_w(8, 6);
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(8, 7, IOE_OFF_PROTO_EPOCH as u32);
    a.ldr_w(1, X_VM, VM_OFF_PROTO_EPOCH as u32);
    a.cmp_w(8, 1);
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(8, 7, IOE_OFF_RHS_PROTO as u32);
    a.cmp_w(8, 5);
    a.b_cond(ArmCond::Ne, slow);

    // OrdinaryHasInstance rejects primitives before reading the slot.
    a.mov_w(0, X_ZR);
    a.cmp_pointer_tag(2, 1, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, done);
    a.cbz_w(2, slow);
    a.add_x_uxtw(6, X_CAGE, 2);
    a.ldrb_w(1, 6, 0);
    a.cmp_w_imm(1, u32::from(CELL_OBJECT));
    a.b_cond(ArmCond::Ne, slow);
    a.ldr_w(6, 6, OBJ_OFF_PROTO as u32);
    a.cbz_w(6, slow);
    a.ldrh_w(8, 7, IOE_OFF_PROTO_SLOT as u32);
    a.ldrh_w(1, 4, 2);
    a.cmp_w(8, 1);
    a.b_cond(ArmCond::Cs, slow);
    a.add_x_lsl(4, 4, 8, 2);
    a.ldr_w(4, 4, OBJ_OFF_SLOTS as u32);
    // A nonzero aligned prototype offset compares equal only to an object.
    a.cmp_w(4, 6);
    a.b_cond(ArmCond::Ne, slow);
    a.mov_imm64(0, 1);
}

// x5 holds the tagged callee. Leave the checked closure address in X_SCR2.
fn same_module_closure(a: &mut Arm64Asm<'_>, miss: Label) {
    a.cmp_pointer_tag(5, X_SCR2, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, miss);
    closure_from_object(a, miss);
}

// X5 has the object tag. The offset, cell kind and module are still unchecked.
fn closure_from_object(a: &mut Arm64Asm<'_>, miss: Label) {
    a.cbz_w(5, miss);
    a.add_x_uxtw(X_SCR2, X_CAGE, 5);
    a.ldrb_w(X_SCR1, X_SCR2, 0);
    a.cmp_w_imm(X_SCR1, u32::from(CELL_CLOSURE));
    a.b_cond(ArmCond::Ne, miss);
    a.ldr_w(X_SCR1, X_SCR2, CL_OFF_MOD_ID as u32);
    a.ldr_w(X_SCR0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
    a.cmp_w(X_SCR0, X_SCR1);
    a.b_cond(ArmCond::Ne, miss);
}

// @ref LLP 0032.003#2.1 — recheck the live callee before charging an inlined call.
fn check_target(a: &mut Arm64Asm<'_>, id: u32, miss: Label) {
    same_module_closure(a, miss);
    a.ldr_w(
        X_SCR1,
        X_SCR2,
        core::mem::offset_of!(ibex_heap::ClosureCell, header.extra) as u32,
    );
    a.cmp_w_const(X_SCR1, X_SCR0, id);
    a.b_cond(ArmCond::Ne, miss);
}

// @ref LLP 0032.002#2.2 — fill [base + argc * 8, end) before publishing
// the frame. For four to eight slots, the first and last groups cover
// the window even when they overlap. Clobbers X0, X2 and end.
pub(super) fn fill_unused(a: &mut Arm64Asm<'_>, base: u32, count: u32, end: u32, argc: u32, paired: bool) {
    let filled = a.buf.new_label();
    a.mov_imm64(0, VAL_ETAG_UNDEFINED);
    if paired {
        let small = a.buf.new_label();
        a.cmp_w_imm(count, argc + 4);
        a.b_cond(ArmCond::Cc, small);
        // Both groups fit. Only a gap in the middle needs the loop.
        a.stp_x(0, 0, base, argc * 8);
        a.stp_x(0, 0, base, argc * 8 + 16);
        a.stp_x_pre(0, 0, end, -32);
        a.stp_x(0, 0, end, 16);
        a.cmp_w_imm(count, argc + 8);
        a.b_cond(ArmCond::Ls, filled);
        a.add_x_imm(2, base, argc * 8 + 32);
        let wide = a.buf.new_label();
        a.buf.bind(wide);
        a.stp_x_pre(0, 0, end, -32);
        a.stp_x(0, 0, end, 16);
        a.cmp_x(2, end);
        a.b_cond(ArmCond::Cc, wide);
        a.b(filled);

        // For two slots the last pair repeats the first store. STR preserves flags.
        a.buf.bind(small);
        a.cmp_w_imm(count, argc + 1);
        a.b_cond(ArmCond::Cc, filled);
        a.str_x(0, base, argc * 8);
        a.b_cond(ArmCond::Eq, filled);
        a.stp_x_pre(0, 0, end, -16);
    } else {
        let scalar = a.buf.new_label();
        a.add_x_imm(2, base, argc * 8);
        a.cmp_x(2, end);
        a.b_cond(ArmCond::Eq, filled);
        a.buf.bind(scalar);
        a.str_x(0, 2, 0);
        a.add_x_imm(2, 2, 8);
        a.cmp_x(2, end);
        a.b_cond(ArmCond::Cc, scalar);
    }
    a.buf.bind(filled);
}

// @ref LLP 0032.003#2.1 — inlining still has to observe stack exhaustion.
// The closure has been checked and X9–X11 are now scratch.
#[cfg(target_os = "macos")]
pub(super) fn check_child_space(a: &mut Arm64Asm<'_>, regs: u16, miss: Label) {
    a.add_x_imm(X_SCR0, X_FP, SIZE_CALL_FRAME as u32);
    a.ldr_x(X_SCR1, X_VM, VM_OFF_FRAMES_END as u32);
    a.cmp_x(X_SCR0, X_SCR1);
    a.b_cond(ArmCond::Cs, miss);
    a.ldrh_w(X_SCR2, X_FP, FP_OFF_NUM_REGS as u32);
    a.ldr_x(X_SCR0, X_FP, FP_OFF_REGS as u32);
    a.add_x_lsl(X_SCR0, X_SCR0, X_SCR2, 3);
    a.add_x_imm(X_SCR0, X_SCR0, 8 * u32::from(regs));
    a.ldr_x(X_SCR1, X_VM, VM_OFF_REG_STACK_END as u32);
    a.cmp_x(X_SCR0, X_SCR1);
    a.b_cond(ArmCond::Hi, miss);
}

impl Arm64Emitter<'_> {
    pub(super) fn guard_closure(&mut self, val: ValId, id: u32, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        if std::env::var_os("IBEX_JIT_NO_ARM_CLOSURE").is_some() {
            Arm64Asm::new(&mut self.buf).b(miss);
            return;
        }
        self.load_gp(5, val);
        check_target(&mut Arm64Asm::new(&mut self.buf), id, miss);
        // @ref LLP 0032.003#2.1 — the predicate omits a frame only if it would fit.
        #[cfg(target_os = "macos")]
        if let Some(&(_, regs)) = self.hir.type_frames.iter().find(|&&(target, _)| target == id) {
            let mut a = Arm64Asm::new(&mut self.buf);
            for off in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
                a.ldr_w(X_SCR1, X_VM, off as u32);
                a.cmp_w_imm(X_SCR1, C_AOT_MAX_DEPTH);
                a.b_cond(ArmCond::Cs, miss);
            }
            check_child_space(&mut a, regs, miss);
            #[cfg(test)]
            TYPE_LEAF.set(true);
        }
    }

    pub(super) fn guest_call(&mut self, inst: &crate::hir::HirInst, deopt: u32) {
        // @ref LLP 0032.002#2.4 — the global may have warmed after compilation.
        // Probe without running getters. A replacement resumes at the call PC,
        // with the evaluated receiver and argument still live.
        #[cfg(target_os = "macos")]
        if self.result_branch
            && let HirOp::CallProp { obj, atom, ic, args, bc_pc, .. } = &inst.op
            && let [arg] = args.as_slice()
            && matches!(self.hir.inst(*obj).op, HirOp::GetGlobalById { .. })
            && matches!(self.hir.inst(*arg).op, HirOp::BoxF64(_))
            && *bc_pc == self.hir.deopts[deopt as usize].bc_pc
            && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
            && std::env::var_os("IBEX_JIT_NO_RESULT_GLOBAL").is_none()
        {
            let miss = self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
            self.method(*obj, *atom, *ic, miss, None);
            self.guard_native(5, ibex_vm::builtin_ids::BuiltinId::MathSqrt as u32, miss);
            self.load_gp(0, *arg);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.fmov_d_x(D_SCR0, 0);
            a.fsqrt_d(D_SCR0, D_SCR0);
            a.fmov_x_d(0, D_SCR0);
            // Preserve -0 and canonicalize NaNs before returning to tagged code.
            let num = a.buf.new_label();
            a.fcmp_d(D_SCR0, D_SCR0);
            a.b_cond(ArmCond::Eq, num);
            a.mov_imm64(0, VAL_CANONICAL_NAN);
            a.buf.bind(num);
            self.store_gp(inst.val, 0);
            return;
        }
        // @ref LLP 0032.003#2.1 — a trailing method may be native even
        // after every guard in the in-place filter succeeded.
        let filter_tail = cfg!(target_os = "macos")
            && matches!(&inst.op, HirOp::CallProp { args, .. } if args.is_empty())
            && self.hir.insts.iter().any(|i| !i.dead && i.bc_pc < inst.bc_pc
                && matches!(i.op, HirOp::PutByVal { val, .. }
                    if matches!(self.hir.inst(val).op, HirOp::LoadPackedValuesElem { .. })));
        // A neighbouring call can miss even when the guarded reads hit.
        #[cfg(target_os = "macos")]
        let filter_tail = filter_tail || (!self.lir.readers.is_empty()
            && matches!(inst.op, HirOp::Call { .. } | HirOp::CallProp { .. }));
        // @ref LLP 0032.001#2.2 — an unsupported call can leave the loop installed.
        let miss = if filter_tail || (matches!(inst.op, HirOp::Call { .. })
            && (self.cold_calls || self.indexed_calls || self.iterators && iteration::calls()))
        {
            self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        #[cfg(target_os = "macos")]
        if let Some(done) = self.reader(inst)
            .or_else(|| self.choice_call(inst))
            .or_else(|| self.construct_pair(inst))
            .or_else(|| self.compose(inst))
        {
            if !self.compact_call(inst, miss) {
                Arm64Asm::new(&mut self.buf).b(miss);
            }
            self.buf.bind(done);
            return;
        }
        if !self.compact_call(inst, miss) {
            Arm64Asm::new(&mut self.buf).b(miss);
        }
    }

    // @ref LLP 0032.002#2.4 — a failed cache probe must precede any user hook.
    pub(super) fn instance_of(&mut self, dst: ValId, lhs: ValId, rhs: ValId, deopt: u32) {
        let miss = self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        self.load_gp(2, lhs);
        self.load_gp(3, rhs);
        let mut a = Arm64Asm::new(&mut self.buf);
        let inline = self.lir.instance_row;
        let done = a.buf.new_label();
        if let Some(row) = inline {
            let slow = a.buf.new_label();
            ordinary_instance(&mut a, row, slow, done);
            a.buf.set_section(Section::Far);
            a.buf.bind(slow);
        }
        a.mov_x(0, X_VM);
        a.mov_x(1, X_CAGE);
        a.add_x_imm(4, X_SP, 0);
        self.emit_call_helper(JitHelperId::TryInstanceof);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cbz_w(0, miss);
        a.ldr_w(0, X_SP, 0);
        if inline.is_some() {
            a.b(done);
            a.buf.set_section(Section::Hot);
        }
        a.buf.bind(done);
        self.store_gp(dst, 0);
        #[cfg(test)]
        TYPE_TEST.set(true);
    }

    // @ref LLP 0032.002#2.4 — the validation arm of a factory may need a literal.
    // Materializing a module string can collect or fail with an out-of-memory status.
    pub(super) fn load_string(&mut self, dst: ValId, sid: u32) {
        let mut a = Arm64Asm::new(&mut self.buf);
        let slow = a.buf.new_label();
        let done = a.buf.new_label();
        a.ldr_x(X_SCR1, X_VM, VM_OFF_MOD_STRINGS as u32);
        a.mov_imm64(X_SCR0, u64::from(sid) * 4);
        a.add_x(X_SCR1, X_SCR1, X_SCR0);
        a.ldr_w(0, X_SCR1, 0);
        a.cbz_w(0, slow);
        a.mov_imm64(X_SCR1, VAL_PTAG_STRING);
        a.orr_x(0, 0, X_SCR1);
        a.buf.bind(done);
        self.store_gp(dst, 0);
        self.buf.set_section(Section::Far);
        self.buf.bind(slow);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.str_x(X_FP, X_VM, VM_OFF_FP as u32);
        a.mov_x(0, X_VM);
        a.mov_imm64(1, u64::from(sid));
        self.emit_call_helper(JitHelperId::SlowLoadStr);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(X_SCR1, X_VM, VM_OFF_STATUS as u32);
        a.cbz_w(X_SCR1, done);
        a.mov_w(0, X_SCR1);
        self.emit_epilogue_return_w0();
        self.buf.set_section(Section::Hot);
    }

    // @ref LLP 0032.002#2.2 — no safepoint between reading the live entry and
    // publishing the initialized child. X9 still holds the module, X10 the
    // checked depth and X11 the closure address.
    fn enter_installed(
        &mut self, pc: u32, next: u32, dst: u8, args: &[ValId], space: u32, slow: Label,
    ) -> Option<Label> {
        let argc = args.len() as u32;
        const FID: u32 = 3;
        const REGS: u32 = 4;
        const BASE: u32 = 7;
        const META: u32 = 8;
        const ENTRY: u32 = X_SCR2;
        const FUNCS: u32 = 12;
        const END: u32 = 13;
        const CHILD: u32 = 14;
        const FUEL: u32 = 15;
        const {
            assert!(FP_OFF_NUM_REGS == FP_OFF_FN_ID + 4);
            assert!(FP_OFF_DST_REG == FP_OFF_FN_ID + 6);
            assert!(FP_OFF_CALL_LEN == FP_OFF_FN_ID + 7);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        // Keep X5 (callee) and X6 (receiver) live for the compact helper.
        a.ldr_w(FID, X_SCR2, 4);
        #[cfg(target_os = "macos")]
        let indexed = if let [item] = args && let Some(p) = self.lir.indexed_updates.iter().find(|p| p.pc == pc) {
            // @ref LLP 0032.003#2.1 — include both nested calls in the
            // preflight. X5 stays live and X13 saves the outer receiver.
            let ready = a.buf.new_label();
            let basic = a.buf.new_label();
            a.mov_x(13, 6);
            a.ldr_w(2, X_VM, VM_OFF_AOT_DEPTH as u32);
            for depth in [2, X_SCR1] {
                a.cmp_w_imm(depth, C_AOT_MAX_DEPTH - 2);
                a.b_cond(ArmCond::Cs, basic);
            }
            a.add_x_imm(0, X_FP, 3 * SIZE_CALL_FRAME as u32);
            a.ldr_x(1, X_VM, VM_OFF_FRAMES_END as u32);
            a.cmp_x(0, 1);
            a.b_cond(ArmCond::Cs, basic);
            check_child_space(&mut a, p.regs, basic);
            self.load_gp(7, *item);
            a = Arm64Asm::new(&mut self.buf);
            p.emit(&mut a, basic);
            a.b(ready);
            a.buf.bind(basic);
            a.mov_x(6, 13);
            a.ldr_w(X_SCR0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
            a.ldr_w(X_SCR1, X_VM, VM_OFF_JIT_DEPTH as u32);
            a.add_x_uxtw(X_SCR2, X_CAGE, 5);
            a.ldr_w(FID, X_SCR2, 4);
            Some(ready)
        } else {
            None
        };
        // @ref LLP 0032.003#2.1 — closure_from_object checked X5 and the
        // caller checked JIT depth. Preserve X5 and X6 for the compact helper.
        #[cfg(target_os = "macos")]
        if let Some(p) = self.lir.bit_update.filter(|p| p.pc == pc && argc == 0) {
            let ready = a.buf.new_label();
            a.ldr_w(2, X_VM, VM_OFF_AOT_DEPTH as u32);
            a.cmp_w_imm(2, C_AOT_MAX_DEPTH);
            a.b_cond(ArmCond::Cs, slow);
            check_child_space(&mut a, p.regs, slow);
            a.ldr_w(FUEL, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
            a.cmp_w_imm(FUEL, 1);
            a.b_cond(ArmCond::Ls, slow);
            #[cfg(test)]
            BIT_UPDATE.set(true);
            p.emit(&mut a, FID, FUEL, slow);
            a.mov_imm64(X_SCR2, VAL_ETAG_UNDEFINED);
            a.b(ready);
            return Some(ready);
        }
        #[cfg(target_os = "macos")]
        if let [head] = args && let Some(p) = self.lir.links.iter().find(|p| p.pc == pc).copied() {
            let ready = a.buf.new_label();
            a.ldr_w(2, X_VM, VM_OFF_AOT_DEPTH as u32);
            a.cmp_w_imm(2, C_AOT_MAX_DEPTH);
            a.b_cond(ArmCond::Cs, slow);
            check_child_space(&mut a, p.regs, slow);
            self.load_gp(7, *head);
            let mut a = Arm64Asm::new(&mut self.buf);
            p.emit(&mut a, FID, FUEL, slow);
            a.b(ready);
            return Some(ready);
        }
        #[cfg(target_os = "macos")]
        if let Some(p) = self
            .lir
            .relay
            .as_deref()
            .filter(|p| p.pc == pc && argc == 0)
            .copied()
        {
            let ready = a.buf.new_label();

            a.ldr_w(2, X_VM, VM_OFF_AOT_DEPTH as u32);
            a.cmp_w_imm(2, C_AOT_MAX_DEPTH - 1);
            a.b_cond(ArmCond::Cs, slow);
            a.cmp_w_imm(X_SCR1, C_AOT_MAX_DEPTH - 1);
            a.b_cond(ArmCond::Cs, slow);
            a.add_x_imm(0, X_FP, 2 * SIZE_CALL_FRAME as u32);
            a.ldr_x(1, X_VM, VM_OFF_FRAMES_END as u32);
            a.cmp_x(0, 1);
            a.b_cond(ArmCond::Cs, slow);
            check_child_space(&mut a, p.regs, slow);
            p.emit(&mut a, slow, 0);
            a.b(ready);
            return Some(ready);
        }
        // The guard miss can still use the installed entry. Restore the
        // four volatile inputs it expects, preserving the saved X5 and X6.
        #[cfg(not(target_os = "macos"))]
        let selected = None;
        #[cfg(target_os = "macos")]
        let mut selected = indexed;
        #[cfg(target_os = "macos")]
        if let [lhs, rhs] = args && let Some(p) = self.lir.mismatch.as_deref().copied().filter(|p| p.pc == pc) {
            let ready = a.buf.new_label();
            let retry = a.buf.new_label();
            a.mov_x(13, 5);
            a.mov_x(14, 6);
            self.load_gp(12, *lhs);
            self.load_gp(2, *rhs);
            let mut a = Arm64Asm::new(&mut self.buf);
            p.emit(&mut a, retry);
            a.b(ready);
            a.buf.bind(retry);
            a.mov_x(5, 13);
            a.mov_x(6, 14);
            a.ldr_w(X_SCR0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
            a.ldr_w(X_SCR1, X_VM, VM_OFF_JIT_DEPTH as u32);
            a.add_x_uxtw(X_SCR2, X_CAGE, 5);
            a.ldr_w(FID, X_SCR2, 4);
            selected = Some(ready);
        } else if let Some(p) = self
            .lir
            .selection
            .as_deref()
            .filter(|p| p.pc == pc && argc == 2)
            .copied()
        {
            let ready = a.buf.new_label();
            let basic = a.buf.new_label();
            a.ldr_w(2, X_VM, VM_OFF_AOT_DEPTH as u32);
            a.cmp_w_imm(2, C_AOT_MAX_DEPTH - 1);
            a.b_cond(ArmCond::Cs, slow);
            a.cmp_w_imm(X_SCR1, C_AOT_MAX_DEPTH - 1);
            a.b_cond(ArmCond::Cs, slow);
            a.add_x_imm(0, X_FP, 2 * SIZE_CALL_FRAME as u32);
            a.ldr_x(1, X_VM, VM_OFF_FRAMES_END as u32);
            a.cmp_x(0, 1);
            a.b_cond(ArmCond::Cs, slow);
            check_child_space(&mut a, p.regs, slow);
            self.load_gp(7, args[p.input as usize]);
            self.load_gp(8, args[p.peer as usize]);
            let mut a = Arm64Asm::new(&mut self.buf);
            p.emit(&mut a, FID, FUEL, basic);
            a.b(ready);
            a.buf.bind(basic);
            a.ldr_w(X_SCR0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
            a.ldr_w(X_SCR1, X_VM, VM_OFF_JIT_DEPTH as u32);
            a.add_x_uxtw(X_SCR2, X_CAGE, 5);
            a.ldr_w(FID, X_SCR2, 4);
            selected = Some(ready);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        #[cfg(target_os = "macos")]
        if let Some(p) = self.lir.delegate.as_ref().filter(|p| p.pc == pc && argc == 0 && p.can_defer()) {
            let returned = a.buf.new_label();
            debug_assert_eq!(space, 32);
            p.defer(&mut a, returned, slow, self.hir.fn_id, next, dst);
            Self::invoke(&mut a, None);
            a.buf.bind(returned);
            return selected;
        }
        a.ldr_w(REGS, X_VM, VM_OFF_NUM_FUNCS as u32);
        a.cmp_w(FID, REGS);
        a.b_cond(ArmCond::Cs, slow);
        a.ldr_x(ENTRY, X_VM, VM_OFF_JIT_FNS as u32);
        a.cbz_x(ENTRY, slow);
        a.ldr_x(FUNCS, X_VM, VM_OFF_FUNCS as u32);
        // @ref LLP 0032.002#2.2 — form 48 * id as (3 * id) << 4 while
        // the live entry loads. The checked ID is zero-extended.
        const { assert!(SIZE_FUNC_EXEC_META == 48) }
        a.add_x_lsl(META, FID, FID, 1);
        a.add_x_lsl(META, FUNCS, META, 4);
        a.ldr_x_scaled(ENTRY, ENTRY, FID);
        a.cbz_x(ENTRY, slow);
        a.ldr_w(2, X_VM, VM_OFF_AOT_DEPTH as u32);
        a.cmp_w_imm(2, C_AOT_MAX_DEPTH);
        a.b_cond(ArmCond::Cs, slow);
        a.ldr_w(FUEL, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(FUEL, 1);
        a.b_cond(ArmCond::Ls, slow);
        a.add_x_imm(CHILD, X_FP, SIZE_CALL_FRAME as u32);
        a.ldr_x(2, X_VM, VM_OFF_FRAMES_END as u32);
        a.cmp_x(CHILD, 2);
        a.b_cond(ArmCond::Cs, slow);
        a.ldr_x(REGS, META, FM_OFF_CODE as u32);
        a.cbz_x(REGS, slow);
        a.ldr_x(REGS, META, FM_OFF_AOT_FN as u32);
        a.cbnz_x(REGS, slow);
        a.ldrh_w(REGS, META, FM_OFF_FLAGS as u32);
        // Shift out every flag except the low constructor bit.
        const { assert!(C_FUNC_FLAG_CLASS_CTOR == 1) }
        a.lsl_w_imm(REGS, REGS, 31);
        a.cbnz_w(REGS, slow);
        const COUNT: u32 = META;
        a.ldrh_w(COUNT, META, FM_OFF_NUM_REGS as u32);
        if argc != 0 {
            a.cmp_w_imm(COUNT, argc);
            a.b_cond(ArmCond::Cc, slow);
        }
        a.ldr_x(REGS, X_FP, FP_OFF_REGS as u32);
        a.ldrh_w(2, X_FP, FP_OFF_NUM_REGS as u32);
        a.add_x_lsl(BASE, REGS, 2, 3);
        a.add_x_lsl(END, BASE, COUNT, 3);
        a.ldr_x(2, X_VM, VM_OFF_REG_STACK_END as u32);
        a.cmp_x(END, 2);
        a.b_cond(ArmCond::Hi, slow);

        // @ref LLP 0032.002#2.2 — no guard can fail now. Read spills at
        // the caller's SP and use only X0/X1 until the arguments are copied.
        // Fill every remaining slot, including missing parameters seen by GC.
        for (i, pair) in args.chunks(2).enumerate() {
            self.load_gp(0, pair[0]);
            let offset = 16 * i as u32;
            if let Some(&second) = pair.get(1) {
                self.load_gp(1, second);
                Arm64Asm::new(&mut self.buf).stp_x(0, 1, BASE, offset);
            } else {
                Arm64Asm::new(&mut self.buf).str_x(0, BASE, offset);
            }
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.sub_x_imm(X_SP, X_SP, space);
        let paired = std::env::var_os("IBEX_JIT_NO_ARM_FILL").is_none();
        fill_unused(&mut a, BASE, COUNT, END, argc, paired);

        // Match compact_call_frame, including a zero call_len and the
        // post-call continuation. cur_ip still identifies the call itself.
        let offset = u64::from(self.hir.fn_id) * SIZE_FUNC_EXEC_META as u64;
        if offset < 4096 {
            a.add_x_imm(FUNCS, FUNCS, offset as u32);
        } else {
            a.mov_imm64(2, offset);
            a.add_x(FUNCS, FUNCS, 2);
        }
        const { assert!(FM_OFF_CODE == 0 && FM_OFF_ICS == 8) }
        a.ldp_x(0, 1, FUNCS);
        a.add_x_offset(2, 0, 2, next);
        // @ref LLP 0032.002#2.2 — adjacent fields share a store before publication.
        const {
            assert!(FP_OFF_SAVED_REGS == FP_OFF_SAVED_IP + 8);
            assert!(FP_OFF_REGS == FP_OFF_SAVED_ICS + 8);
            assert!(FP_OFF_THIS_VAL == FP_OFF_CLOSURE + 8);
            assert!(FP_OFF_MOD_ID == FP_OFF_ARGC + 4);
        }
        a.stp_x(2, REGS, CHILD, FP_OFF_SAVED_IP as u32);
        a.stp_x(1, BASE, CHILD, FP_OFF_SAVED_ICS as u32);
        a.stp_x(5, 6, CHILD, FP_OFF_CLOSURE as u32);
        a.add_x_lsl(FID, FID, COUNT, 32);
        a.movk_x(FID, u16::from(dst), 48);
        a.str_x(FID, CHILD, FP_OFF_FN_ID as u32);
        if argc != 0 {
            a.mov_imm64(2, u64::from(argc));
        }
        a.stp_w(if argc == 0 { X_ZR } else { 2 }, X_SCR0, CHILD, FP_OFF_ARGC as u32);
        a.add_x_offset(0, 0, 2, pc);
        a.str_x(0, X_VM, VM_OFF_CUR_IP as u32);
        a.str_x(CHILD, X_VM, VM_OFF_FP as u32);
        a.sub_w_imm(FUEL, FUEL, 1);
        a.str_w(FUEL, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.add_x_imm(X_SCR1, X_SCR1, 1);
        a.str_w(X_SCR1, X_VM, VM_OFF_JIT_DEPTH as u32);
        let returned = a.buf.new_label();
        #[cfg(target_os = "macos")]
        if let Some(p) = self.lir.delegate.as_ref().filter(|p| p.pc == pc && argc == 0) {
            p.emit(&mut a, paired, returned, false);
        }
        Self::invoke(&mut a, Some(returned));
        selected
    }

    // A folded call with a published frame still owes the native depth
    // decrement. A deferred one joins after this whole sequence instead.
    fn invoke(a: &mut Arm64Asm<'_>, returned: Option<Label>) {
        a.mov_x(0, X_VM);
        a.mov_x(1, 14);
        a.add_x_imm(2, X_SP, 24);
        a.blr(X_SCR2);
        if let Some(label) = returned {
            a.buf.bind(label);
        }
        a.ldr_x(X_CAGE, X_VM, VM_OFF_CAGE_BASE as u32);
        a.ldr_w(1, X_VM, VM_OFF_JIT_DEPTH as u32);
        a.sub_w_imm(1, 1, 1);
        a.str_w(1, X_VM, VM_OFF_JIT_DEPTH as u32);
        let paused = a.buf.new_label();
        // A paused child retains its continuation and the current frame.
        a.cmp_w_imm(0, STATUS_BUDGET as u32);
        a.b_cond(ArmCond::Eq, paused);
        a.str_x(X_FP, X_VM, VM_OFF_FP as u32);
        a.buf.bind(paused);
    }

    fn compact_call(&mut self, inst: &crate::hir::HirInst, miss: Label) -> bool {
        let iterator_call = self.iterators && iteration::calls() && matches!(inst.op, HirOp::Call { .. });
        // @ref LLP 0032.002#2.2 — a caller with guarded reads can also
        // resume after a saved call. Reuse its exact call-site snapshot.
        #[cfg(target_os = "macos")]
        let reader_call = matches!(&inst.op, HirOp::Call { args, .. } if args.len() <= 2)
            && !self.lir.readers.is_empty()
            && std::env::var_os("IBEX_JIT_NO_READER_CALL").is_none();
        #[cfg(not(target_os = "macos"))]
        let reader_call = false;
        if (self.hir.has_exc_handlers && !iterator_call) || std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_some() {
            return false;
        }
        let (this_val, args, dst_bc_reg, bc_pc, post_pc, deopt) = match &inst.op {
            HirOp::Call {
                callee,
                this_val,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if (self.cold_calls && args.len() <= 5 || self.indexed_calls && args.len() <= 6
                || reader_call || iterator_call && args.len() <= 8)
                && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc => {
                #[cfg(all(test, target_os = "macos"))]
                if self.cold_calls && args.len() == 1 && crate::build_calls::repeated_collection_reads(self.hir) {
                    SAVED_VISIT.set(true);
                }
                #[cfg(all(test, target_os = "macos"))]
                if reader_call && args.len() == 2 {
                    readers::SAVED.set(true);
                }
                self.load_gp(5, *callee);
                (Some(*this_val), args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
            }
            HirOp::Construct {
                callee,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if args.len() <= 5 && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc => {
                self.load_gp(5, *callee);
                #[cfg(test)]
                CONSTRUCT_ARITIES.set(CONSTRUCT_ARITIES.get() | (1 << args.len()));
                (None, args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
            }
            // @ref LLP 0032.002#2.1 — only a data hit can proceed. A getter
            // or replacement must still see the original receiver at the call PC.
            HirOp::CallProp {
                obj,
                atom,
                ic,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            } if args.len() <= 2 && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc => {
                self.method(*obj, *atom, *ic, miss, Some(*bc_pc));
                #[cfg(test)]
                METHOD_ARITIES.set(METHOD_ARITIES.get() | (1 << args.len()));
                (Some(*obj), args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
            }
            _ => return false,
        };
        // @ref LLP 0007.019#2.2 — reserve the pair entry for a two-argument
        // construction. Only ordinary calls may enter an installed function.
        let pair = cfg!(target_os = "macos")
            && this_val.is_none()
            && args.len() == 2
            && std::env::var_os("IBEX_JIT_NO_ARM_PAIR").is_none();
        let site = if cfg!(target_os = "macos") && (this_val.is_some() || pair) {
            let Some(site) = compact_site(bc_pc, post_pc, dst_bc_reg, args.len()) else {
                return false;
            };
            Some(site)
        } else {
            None
        };
        // @ref LLP 0032.002#2.4 — the hint names a PC, not an immutable target.
        // Check the saved callee after argument evaluation, before moving SP.
        #[cfg(target_os = "macos")]
        let power = self.cold_calls && matches!(inst.op, HirOp::Call { .. }) && args.len() == 2
            && self.hir.power_calls.contains(&bc_pc);
        #[cfg(not(target_os = "macos"))]
        let power = false;
        let method_call = matches!(inst.op, HirOp::CallProp { .. });
        if power {
            #[cfg(all(test, target_os = "macos"))]
            POWER_SITE.set(true);
            // guard_native leaves the checked native cell in X_SCR2.
            self.guard_native(5, crate::abi::BID_MATH_POW, miss);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.ldr_w(X_SCR1, X_SCR2, crate::abi::NF_OFF_BOUND_CAP as u32);
            a.cbnz_w(X_SCR1, miss);
        } else if method_call {
            // @ref LLP 0032.002#2.3 — the probe left tagged X5 and receiver X6.
            closure_from_object(&mut Arm64Asm::new(&mut self.buf), miss);
        } else {
            same_module_closure(&mut Arm64Asm::new(&mut self.buf), miss);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(X_SCR1, X_VM, VM_OFF_JIT_DEPTH as u32);
        a.cmp_w_imm(X_SCR1, C_AOT_MAX_DEPTH);
        a.b_cond(ArmCond::Cs, miss);
        // Both entry paths load arguments before moving SP past the spills.
        if let Some(receiver) = this_val {
            if !method_call {
                self.load_gp(6, receiver);
            }
            #[cfg(test)]
            CALL_ARITIES.set(CALL_ARITIES.get() | (1 << args.len()));
        }
        // Stack arguments occupy [0,24), followed by an 8-byte output
        // and tagged arguments. Round up to preserve 16-byte alignment.
        let space = if pair {
            32
        } else {
            32 + 16 * (args.len() as u32).div_ceil(2)
        };
        let direct = site.is_some() && !pair && !power && std::env::var_os("IBEX_JIT_NO_ARM_ENTRY").is_none();
        let done = self.buf.new_label();
        let mut updated = None;
        if direct {
            #[cfg(test)]
            ENTRY_ARITIES.set(ENTRY_ARITIES.get() | (1 << args.len()));
            let slow = self.buf.new_label();
            updated = self.enter_installed(bc_pc, post_pc, dst_bc_reg, args, space, slow);
            self.buf.set_section(Section::Far);
            self.buf.bind(slow);
        }
        // Preserve x5 (callee), x6 (receiver), and x7 (argv). x8–x10
        // are free until the arguments are copied below the old SP.
        const ARGS: [u32; 8] = [0, 1, 2, 3, 4, 8, 9, 10];
        for (&reg, &arg) in ARGS.iter().zip(args) {
            self.load_gp(reg, arg);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        if power {
            a.mov_imm64(X_SCR1, VAL_FIRST_TAG_BITS);
            for reg in [0, 1] {
                a.cmp_x(reg, X_SCR1);
                a.b_cond(ArmCond::Cs, miss);
            }
        }
        a.sub_x_imm(X_SP, X_SP, space);
        if pair {
            #[cfg(all(test, target_os = "macos"))]
            PAIR_SITE.set(true);
            a.mov_x(6, 0);
            a.mov_x(7, 1);
        } else {
            let argv = if this_val.is_some() { 7 } else { 6 };
            a.add_x_imm(argv, X_SP, 32);
            for (i, &reg) in ARGS[..args.len()].iter().enumerate() {
                a.str_x(reg, argv, (i as u32) * 8);
            }
        }
        a.mov_x(0, X_VM);
        a.mov_x(1, X_FP);
        a.ldr_x(2, X_VM, VM_OFF_FUNCS as u32);
        a.mov_imm64(
            X_SCR0,
            u64::from(self.hir.fn_id) * SIZE_FUNC_EXEC_META as u64,
        );
        a.add_x(2, 2, X_SCR0);
        if let Some(site) = site {
            // X3 carries the call site and X4 the result pointer. X5–X7 stay live.
            a.mov_imm64(3, site);
            a.add_x_imm(4, X_SP, 24);
            let helper = JitHelperId::CompactCallNoleaf;
            #[cfg(target_os = "macos")]
            let helper = if pair {
                JitHelperId::CompactPair
            } else {
                helper
            };
            self.emit_call_helper(helper);
        } else {
            a.mov_imm64(3, u64::from(bc_pc));
            a.mov_imm64(4, u64::from(post_pc));
            if this_val.is_some() {
                // Darwin packs stack arguments at their natural alignment.
                let stride = if cfg!(target_vendor = "apple") { 4 } else { 8 };
                a.mov_imm64(X_SCR0, args.len() as u64);
                a.str_w(X_SCR0, X_SP, 0);
                a.mov_imm64(X_SCR0, u64::from(dst_bc_reg));
                a.str_w(X_SCR0, X_SP, stride);
                a.add_x_imm(X_SCR0, X_SP, 24);
                a.str_x(X_SCR0, X_SP, 2 * stride);
                self.emit_call_helper(JitHelperId::CompactCallNoleaf);
            } else {
                // @ref LLP 0029#3.2 — constructors create their own receiver.
                // X6 and X7 hold argv and argc. Both ABIs align the output pointer at SP+8.
                a.mov_imm64(7, args.len() as u64);
                a.mov_imm64(X_SCR0, u64::from(dst_bc_reg));
                a.str_w(X_SCR0, X_SP, 0);
                a.add_x_imm(X_SCR0, X_SP, 24);
                a.str_x(X_SCR0, X_SP, 8);
                self.emit_call_helper(JitHelperId::CompactConstruct);
            }
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        if direct {
            a.b(done);
            a.buf.set_section(Section::Hot);
        }
        a.buf.bind(done);
        let failed = a.buf.new_label();
        a.cbnz_w(0, failed);
        a.ldr_x(X_SCR2, X_SP, 24);
        a.add_x_imm(X_SP, X_SP, space);
        if let Some(ready) = updated {
            a.buf.bind(ready);
        }
        self.store_gp(inst.val, X_SCR2);
        self.buf.set_section(Section::Far);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.buf.bind(failed);
        a.add_x_imm(X_SP, X_SP, space);
        let other = a.buf.new_label();
        let map = &self.hir.deopts[deopt as usize].reg_map;
        if self.hir.has_exc_handlers {
            // @ref LLP 0032.002#2.1 — the call already ran. A handler can
            // read the old destination, including after a collection in the child.
            let check_pause = a.buf.new_label();
            a.cmp_w_imm(0, STATUS_THROW as u32);
            a.b_cond(ArmCond::Ne, check_pause);
            self.restore_registers(map, None);
            let mut a = Arm64Asm::new(&mut self.buf);
            if self.lir.num_root_slots > 0 {
                a.str_x(X_ROOTS, X_VM, VM_OFF_JIT_ROOT_SP as u32);
            }
            a.mov_x(0, X_VM);
            a.mov_x(1, X_FP);
            a.mov_imm64(2, u64::from(bc_pc));
            a.mov_x(3, X_OUT);
            self.emit_call_helper(JitHelperId::ThrowToInterp);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.b(other);
            a.buf.bind(check_pause);
        }
        // @ref LLP 0032.001#2.2 — a paused child owns the destination
        // and suspended frame pointers. Restore only its caller's live map.
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w_imm(0, STATUS_BUDGET as u32);
        a.b_cond(ArmCond::Ne, other);
        self.restore_registers(map, Some(dst_bc_reg));
        self.buf.bind(other);
        self.emit_epilogue_return_w0();
        self.buf.set_section(Section::Hot);
        true
    }
}

#[cfg(test)]
thread_local! {
    #[cfg(target_os = "macos")]
    static SAVED_VISIT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(target_os = "macos")]
    static BIT_UPDATE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(target_os = "macos")]
    static POWER_SITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    #[cfg(target_os = "macos")]
    pub(super) static PAIR_SITE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static TYPE_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static CONSTRUCT_ARITIES: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(super) static METHOD_ARITIES: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    pub(super) static ENTRY_ARITIES: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
    pub(super) static CALL_ARITIES: std::cell::Cell<u16> = const { std::cell::Cell::new(0) };
    #[cfg(target_os = "macos")]
    pub(super) static TYPE_LEAF: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(super) fn reset_call_arities() {
    CALL_ARITIES.set(0);
    ENTRY_ARITIES.set(0);
}

#[cfg(test)]
pub(super) fn assert_call_arity(argc: u32) {
    assert_ne!(CALL_ARITIES.get() & (1 << argc), 0);
    if cfg!(target_os = "macos") && std::env::var_os("IBEX_JIT_NO_ARM_ENTRY").is_none() {
        assert_ne!(ENTRY_ARITIES.get() & (1 << argc), 0);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn saved_comparisons_keep_lookup_order_and_charge_once_before_stores() {
    use super::packed::tests::run;
    let src = r#"
        function Order() {}
        Order.less = function(a,b) { return a.key < b.key; };
        Order.more = function(a,b) { return a.key > b.key; };
        function update(out, a, b) {
            if (Order.less(a.left, b.right)) out.rank = 1;
            else out.rank = 2;
            if (Order.more(a.left, b.right)) out.rank = 3;
            else out.rank = 4;
            return out.rank;
        }
        var a = {left:{key:1}}, b = {right:{key:2}}, x = {rank:0}, y = {pad:0, rank:0};
        for (let i=0; i<36; i++) {
            b.right.key = i & 1 ? 2 : 0;
            print(update(i & 2 ? x : y, a, b));
        }
        var seen = 0;
        Object.defineProperty(x, "rank", {
            set(v) { seen++; print(v); }, get() { return seen; }
        });
        print(update(x,a,b));
        Object.defineProperty(a,"left",{get() {
            Order.less = function() { print("changed"); return false; };
            print("arg");
            return {key:1};
        }});
        print(update(x,a,b),update(x,a,b));
        Object.defineProperty(Order,"more",{get() { print("get"); throw 42; }});
        try { update(x,a,b); } catch (e) { print(e,seen); }
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        TYPE_LEAF.set(false);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_STATIC_LEAF").is_none()
        && std::env::var_os("IBEX_JIT_NO_ARM_CLOSURE").is_none()
    {
        assert!(TYPE_LEAF.get());
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn odd_argument_tail_survives_refills_and_callee_replacement() {
    use super::packed::tests::run;
    let src = r#"
        var calls = 0, last = {bias: 17}, out = [0, 0, 0, 0];
        function part(i, a, b, n, item) {
            ++calls;
            if (n === 53 && i === 1) throw item;
            return i + a * 2 + b * 3 + n + item.bias;
        }
        function fill(op, n, item) {
            for (var i = 0; i < 4; ++i) {
                out[i] = out[i] + op(i, n + 2, n - 3, n, item);
            }
        }
        function fewer(a) { return a; }
        class NeedsNew {}
        for (var n = 0; n < 72; ++n) {
            var op = n === 55 ? fewer : n === 57 ? NeedsNew : part;
            try { fill(op, n, last); }
            catch (e) { print(e === last, e instanceof TypeError, calls); }
            if (n >= 52) print(out.join(), calls);
        }
    "#;
    for step in [1, 2, 3, 7, 53, u64::MAX] {
        reset_call_arities();
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if indexed::enabled() && std::env::var_os("IBEX_JIT_NO_ARM_COLD").is_none()
        && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
    {
        assert_call_arity(5);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn derived_record_keeps_saved_callees_and_resumes_after_effects() {
    use super::packed::tests::run;
    let src = r#"
      var hits=0, reads=0, mode=0, builds=0;
      function Point(x,y,z){ this.x=x;this.y=y;this.z=z; }
      Point.prototype.score=function(b){return this.x*b.x+this.y*b.y+this.z*b.z;};
      function Row(a,v){++builds;this.a=a;this.v=v;}
      var ops={
        add:function(v,b){ ++hits; return this===ops?v+b.x:-200; },
        scale:function(a,t){
          ++hits;
          if(mode===1) ops.add=function(v,b){ ++hits;return v-b.x; };
          if(mode===2) throw 91;
          return a.y*t;
        }
      };
      function make(a,b){
        var k=-a.score(b);
        var v=ops.add(ops.scale(a,2*k),b);
        return new Row(a,v);
      }
      var left=new Point(3,5,7),right=new Point(2,-1,4);
      for(var i=0;i<80;i++) print(make(left,right).v,hits,builds);
      mode=1;
      print(make(left,right).v,hits,builds);
      mode=2;
      try{make(left,right);}catch(e){print(e,hits,builds);}
      mode=0;
      Object.defineProperty(ops,"scale",{get:function(){++reads;return function(){++hits;return -0;};}});
      Row=function(a,v){++builds;return {v:v*3};};
      print(make(left,right).v,hits,reads,builds);
      Object.defineProperty(ops,"add",{get:function(){++reads;throw 76;}});
      try{make(left,right);}catch(e){print(e,hits,reads,builds);}
    "#;
    CALL_ARITIES.set(0);
    CONSTRUCT_ARITIES.set(0);
    for step in [1, 7, 19, 53, u64::MAX] {
        let expected = run(src, step, false);
        assert!(expected.0.contains("91"));
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
    if ["IBEX_JIT_NO_DERIVED_RECORD", "IBEX_JIT_NO_ARM_CALL", "IBEX_JIT_NO_ARM_COLD"]
        .iter().all(|k| std::env::var_os(k).is_none())
    {
        assert_ne!(CALL_ARITIES.get() & (1 << 2), 0);
        assert_ne!(CONSTRUCT_ARITIES.get() & (1 << 2), 0);
    }
}

// @ref LLP 0032.003#2.1 — a callback can change the next lookup, but
// the enclosing call still uses the method saved before the callback.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn repeated_bounds_keep_the_saved_method_through_argument_effects() {
    use super::packed::tests::run;
    let src = r#"
        function Bag(a){ this.items=a; }
        Bag.prototype.count=function(){ return this.items.length; };
        Bag.prototype.get=function(i){ return this.items[i]; };
        function visit(first,second,skip,sink) {
            var n=0;
            for(var i=0;i<first.count();++i){
                var a=first.get(i);
                if(a!=skip){ sink.add(a.value()); ++n; }
            }
            for(var j=0;j<second.count();++j){
                var b=second.get(j);
                if(b!=skip){ sink.add(b.value()); ++n; }
            }
            return n;
        }
        var x={value:function(){ return 2; }}, skip={};
        var a=new Bag([x,skip]), b=new Bag([skip,x]);
        var proto={add:function(n){ this.total+=n; }};
        var sink=Object.create(proto);
        sink.total=0;
        for(var i=0;i<40;i++) visit(a,b,skip,sink);
        a.items[0]={value:function(){
            proto.add=function(n){ this.total+=10*n; };
            return 3;
        }};
        print(visit(a,b,skip,sink),sink.total);
        b.items[1]={value:function(){ throw 97; }};
        try { visit(a,b,skip,sink); } catch(e) { print(e,sink.total); }
        var reads=0;
        Object.defineProperty(sink,"add",{get:function(){ reads++; throw 95; }});
        try { visit(a,b,skip,sink); } catch(e) { print("getter",e,reads,sink.total); }
    "#;
    SAVED_VISIT.set(false);
    super::fields::EMITTED.set(0);
    let own = src.replace("Object.create(proto)", "proto");
    for program in [src, own.as_str()] {
        for step in [1, 7, 17, 19, 53, u64::MAX] {
            let expected = run(program, step, false);
            assert!(expected.0.contains("183") && expected.0.contains("213"));
            assert!(expected.0.contains("getter 95 1 213"));
            assert_eq!(run(program, step, true), expected, "step {step}");
        }
    }
    if ["IBEX_JIT_NO_REPEATED_BOUNDS", "IBEX_JIT_NO_ARM_COLD", "IBEX_JIT_NO_ARM_CALL",
        "IBEX_JIT_NO_INDEX_EQ", "IBEX_JIT_NO_ARRAY_ACCESSOR"]
        .iter().all(|name| std::env::var_os(name).is_none())
    {
        assert!(SAVED_VISIT.get());
        if super::fields::enabled() && std::env::var_os("IBEX_JIT_NO_ARM_METHOD_PIC").is_none() {
            assert_ne!(super::fields::EMITTED.get() & 64, 0);
        }
    }
}

// @ref LLP 0007.019#2.2 — keep both entry charges and recheck the
// forwarded method, its apply lookup and all three field transitions.
#[cfg(all(test, target_os = "macos"))]
#[test]
fn bit_updates_recheck_operands_methods_and_fuel() {
    use super::packed::tests::run;
    let src = r#"
      var mask=1, conversions=0;
      function Flags(n){ this.bits=n; }
      Flags.prototype.change=function(){ this.bits=this.bits OP mask; };
      function Owner(x){ this.current=x; }
      Owner.prototype.update=function(){ this.current.change(); return this.current; };
      var x=new Flags(-7), o=new Owner(x), sum=0;
      for(var i=0;i<80;i++){
        mask=i-40;
        sum+=o.update().bits;
      }
      print(sum,x.bits);
      x.bits=-268435456; mask=268435455;
      print(o.update().bits);
      mask={valueOf:function(){ ++conversions; return 13; }};
      print(o.update().bits,conversions);
      mask=5;
      x.bits={valueOf:function(){ ++conversions; throw 27; }};
      try{ o.update(); }catch(e){ print("caught",e,conversions); }
      x.bits=8;
      Object.freeze(x);
      try{ o.update(); }catch(e){ print(e.name); }
      print(x.bits);
      o.current=new Flags(11);
      Object.defineProperty(o.current,"bits",{
        get:function(){ ++conversions; return 19; },
        set:function(v){ print("set",v,conversions); }
      });
      o.update();
      Flags.prototype.change=function(){ print("replaced",this.bits); };
      o.update();
      Object.defineProperty(Flags.prototype,"change",{get:function(){ throw "getter"; }});
      try{ o.update(); }catch(e){ print(e,conversions); }
    "#;
    // The compiler sorts global declarations by name. Fill inline slots before mask.
    let prefix: String = (0..70).map(|i| format!("var a{i}={i};")).collect();
    for op in ["&", "|", "^"] {
        let src = format!("{prefix}{}", src.replace("OP", op));
        BIT_UPDATE.set(false);
        for step in [1, 7, 17, 19, 53, u64::MAX] {
            let expected = run(&src, step, false);
            assert!(expected.0.contains("getter"));
            assert_eq!(run(&src, step, true), expected, "{op} step {step}");
        }
        if ["IBEX_JIT_NO_ARM_BIT_UPDATE", "IBEX_JIT_NO_ARM_ENTRY", "IBEX_JIT_NO_ARM_CALL"]
            .iter().all(|name| std::env::var_os(name).is_none())
        {
            assert!(BIT_UPDATE.get(), "missing inline {op}");
        }
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn forwarded_triples_preserve_defaults_hooks_and_pauses() {
    use super::packed::tests::run;
    let src = r#"
      function Point(){ this.init.apply(this,arguments); }
      Point.prototype.init=function(x,y,z){ this.x=x||0; this.y=y||0; this.z=z||0; };
      function scale(p,b){ return new Point(p.x*b,p.y*b,p.z*b); }
      var p={x:1.25,y:-2.5,z:0.125}, sum=0, calls=0;
      var dec={x:1.1,y:-2.2,z:1.1};
      for(var i=1;i<=80;i++){
        var a=scale(i%2 ? dec : p,i);
        sum+=a.x+a.y+a.z;
      }
      var b=scale({x:-0,y:NaN,z:Infinity},1);
      print(sum,Object.is(b.x,0),b.y,b.z,a.x,a.y,a.z);
      Point.prototype.init=function(x,y,z){ this.x=x; this.y=y; this.z=z; };
      for(var j=0;j<40;j++) sum+=scale(p,j).z;
      var c=scale({x:-0,y:NaN,z:-Infinity},1);
      print(sum,Object.is(c.x,-0),Number.isNaN(c.y),c.z);
      var d=scale(dec,1);
      d.x=8.75;
      print(d.x,d.y,d.z);
      Point.prototype.init=function(x,y,z){ this.x=x; this.y=y||0; this.z=z; };
      for(var k=0;k<40;k++) d=scale(dec,1);
      d.z=9.5;
      print(d.x,d.y,d.z);
      var e=scale({x:-0,y:NaN,z:-0},1);
      print(Object.is(e.x,-0),e.y,Object.is(e.z,-0));
      Object.defineProperty(Point.prototype,"z",{set:function(v){ ++calls; throw this.y+v; }});
      try{ scale(p,2); }catch(e){ print(e,calls); }
      Point.prototype.init.apply=function(obj,args){ ++calls; obj.x=args[2]+10; };
      print(scale(p,3).x,calls,b.y,a.z);
    "#;
    CONSTRUCT_ARITIES.set(0);
    for step in [1, 7, 19, 53, u64::MAX] {
        let expected = run(src, step, false);
        assert!(expected.0.contains("10.375"));
        assert!(expected.0.contains("8.75 -2.2 1.1"));
        assert!(expected.0.contains("1.1 -2.2 9.5"));
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_NUMERIC_FACTORY").is_none()
        && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
    {
        assert_ne!(CONSTRUCT_ARITIES.get() & (1 << 3), 0);
    }
}

#[test]
fn direct_fill_preserves_arguments_and_frame_bounds() {
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    for paired in [false, true] {
        for argc in 0..=8 {
            let mut buf = CodeBuf::new();
            let mut a = Arm64Asm::new(&mut buf);
            a.mov_x(7, 0);
            a.mov_x(8, 1);
            a.add_x_lsl(13, 7, 8, 3);
            fill_unused(&mut a, 7, 8, 13, argc, paired);
            a.mov_x(0, 8);
            a.ret();
            let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
            // SAFETY: this AAPCS64 stub uses only volatile registers. Its
            // writable window is backed by slots and the engine owns the code.
            let fill: unsafe extern "C" fn(*mut u64, usize) -> usize =
                unsafe { core::mem::transmute(entry) };
            for count in (argc as usize..=65).chain([254, 255, u16::MAX as usize]) {
                let mut slots: Vec<_> = (0..count as u64 + 8).collect();
                let mut expected = slots.clone();
                expected[4 + argc as usize..4 + count].fill(VAL_ETAG_UNDEFINED);
                let actual = unsafe { fill(slots[4..].as_mut_ptr(), count) };
                assert_eq!(actual, count);
                assert_eq!(slots, expected, "paired={paired} argc={argc} count={count}");
            }
        }
    }
}

#[test]
fn compact_site_keeps_high_pc_bits_and_rejects_truncation() {
    assert_eq!(
        compact_site(0xfedc_ba00, 0xfedc_baff, 0x9a, 8),
        Some(0x0008_9aff_fedc_ba00)
    );
    assert_eq!(compact_site(1, 2, 0, 0), Some(0x1_0000_0001));
    for next in [0, 1, 257] {
        assert_eq!(compact_site(1, next, 0, 0), None);
    }
    assert_eq!(compact_site(1, 2, 0, 65536), None);
}

#[test]
fn closure_target_requires_both_module_and_full_function_id() {
    const ID: u32 = 0xa123_0456;
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    let miss = a.buf.new_label();
    let saved = exit::SavedPairs::new(&[], 0);
    saved.enter(&mut a, 0);
    a.mov_x(X_VM, 0);
    a.mov_x(X_CAGE, 1);
    a.mov_x(5, 2);
    a.mov_imm64(0, 0);
    check_target(&mut a, ID, miss);
    a.mov_imm64(0, 1);
    a.buf.bind(miss);
    saved.leave(&mut a, 0);
    a.ret();

    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: the stub follows AAPCS64, saves the pinned registers and
    // returns a zero-extended word. The engine owns its code throughout.
    let check: unsafe extern "C" fn(*const u32, *const u32, u64) -> u64 =
        unsafe { core::mem::transmute(entry) };
    let mut state = [0u32; VM_OFF_CUR_MODULE_ID / 4 + 1];
    state[VM_OFF_CUR_MODULE_ID / 4] = 0x10007;
    let callee = VAL_PTAG_OBJECT | 8;
    for (val, kind, module, id, expected) in [
        (callee, CELL_CLOSURE, 0x10007, ID, 1),
        (callee, CELL_CLOSURE, 7, ID, 0),
        (callee, CELL_CLOSURE, 0x10007, 0x456, 0),
        (callee, CELL_OBJECT, 0x10007, ID, 0),
        (VAL_PTAG_STRING | 8, CELL_CLOSURE, 0x10007, ID, 0),
        (VAL_PTAG_OBJECT, CELL_CLOSURE, 0x10007, ID, 0),
    ] {
        let mut cage = [0u32; 2 + CL_OFF_UPVALS / 4];
        cage[2] = u32::from(kind) | 0x30000;
        cage[3] = id;
        cage[2 + CL_OFF_MOD_ID / 4] = module;
        // SAFETY: both arrays cover every load at offsets zero and eight.
        let result = unsafe { check(state.as_ptr(), cage.as_ptr(), val) };
        assert_eq!(result, expected, "{val:x} {kind} {module} {id}");
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn instance_probe_rechecks_the_live_entry_and_slot() {
    use ibex_vm::abi::{INSTANCEOF_CACHE_LEN, InstanceOfEntry};
    let mut jit = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    let miss = a.buf.new_label();
    let done = a.buf.new_label();
    let saved = exit::SavedPairs::new(&[], 0);
    saved.enter(&mut a, 0);
    a.mov_x(X_VM, 0);
    a.mov_x(X_CAGE, 1);
    let row = INSTANCEOF_CACHE_LEN - 1;
    ordinary_instance(&mut a, row as u8, miss, done);
    a.b(done);
    a.buf.bind(miss);
    a.mov_imm64(0, 2);
    a.buf.bind(done);
    saved.leave(&mut a, 0);
    a.ret();
    let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: the stub preserves pinned registers. All offsets are within
    // this synthetic cage, caller-owned state and cache, live on every call.
    let probe: unsafe extern "C" fn(*const u64, *const u32, u64, u64) -> u32 =
        unsafe { core::mem::transmute(code) };
    let mut cage = [0u32; 32];
    cage[2] = u32::from(CELL_CLOSURE);
    cage[4] = 96;
    cage[6] = 32;
    cage[8] = u32::from(CELL_OBJECT) | (2 << 16);
    cage[9] = 79;
    cage[13] = 96;
    cage[16] = u32::from(CELL_OBJECT);
    cage[19] = 96;
    let mut entry = InstanceOfEntry {
        rhs_props_shape: 79,
        rhs_proto: 96,
        proto_slot: 1,
        proto_epoch: 0xfe12_3456,
        flags: 0,
    };
    let check = |e, cage: &[u32; 32], lhs, rhs| {
        let mut cache = [InstanceOfEntry::default(); INSTANCEOF_CACHE_LEN];
        cache[row] = e;
        let mut state = [0u64; core::mem::size_of::<ibex_vm::abi::VmState>() / 8 + 1];
        state[VM_OFF_INSTANCEOF_CACHE / 8] = cache.as_ptr() as u64;
        state[VM_OFF_PROTO_EPOCH / 8] = 0xfe12_3456u64 << (8 * (VM_OFF_PROTO_EPOCH % 8));
        unsafe { probe(state.as_ptr(), cage.as_ptr(), lhs, rhs) }
    };
    let rhs = VAL_PTAG_OBJECT | 8;
    let lhs = VAL_PTAG_OBJECT | 64;
    assert_eq!(check(entry, &cage, lhs, rhs), 1);
    assert_eq!(check(entry, &cage, VAL_ETAG_NULL, rhs), 0);
    assert_eq!(check(entry, &cage, lhs, VAL_ETAG_NULL), 2);
    for (word, value) in [
        (2, u32::from(CELL_NATIVE_FN)),
        (4, 104),
        (6, 0),
        (8, u32::from(CELL_OBJECT) | (1 << 16)),
        (9, 0),
        (9, 78),
        (13, SV_UNDEFINED_BITS),
        (13, 104),
        (16, u32::from(CELL_ARRAY)),
        (19, 0),
    ] {
        let mut changed = cage;
        changed[word] = value;
        assert_eq!(check(entry, &changed, lhs, rhs), 2);
    }
    entry.proto_slot = 2;
    assert_eq!(check(entry, &cage, lhs, rhs), 2);
    assert_eq!(check(entry, &cage, VAL_ETAG_NULL, rhs), 0);
    entry.proto_slot = 1;
    entry.proto_epoch ^= 1;
    assert_eq!(check(entry, &cage, VAL_ETAG_NULL, rhs), 2);
    assert_eq!(check(entry, &cage, lhs, rhs), 2);
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn compiled_field_calls_preserve_mutation_and_resume_boundaries() {
    use super::packed::tests::run;
    let src = r#"
      var mode={left:1}, calls=0;
      function List(items){this.items=items;}
      List.prototype.size=function(){return this.items.length;};
      List.prototype.at=function(i){return this.items[i];};
      List.prototype.add=function(v){this.items.push(v);};
      function Row(k){this.k=k;}
      Row.prototype.active=function(){return this.k!=mode.left;};
      function copy(pair,out){
        var skip=pair.skip, src=pair.list;
        for(var i=0;i<src.size();++i){
          var row=src.at(i);
          if(row!=skip && row.active()) out.add(row);
        }
      }
      var rows=[new Row(0),new Row(1),new Row(2)];
      var p={list:new List(rows),skip:rows[2]}, out=new List([]);
      for(var i=0;i<80;i++) copy(p,out);
      print(out.size(),out.at(0).k);
      var saved=List.prototype.size;
      List.prototype.size=function(){return this.items.length-1;};
      var short=new List([]);
      copy(p,short);
      print(short.items.length,short.items[0].k);
      List.prototype.size=17;
      try{copy(p,short);}catch(e){print(e instanceof TypeError);}
      List.prototype.size=saved;
      mode.left=0;
      copy(p,out);
      print(out.size(),out.items[out.size()-1].k);
      Object.defineProperty(rows[0],"k",{get:function(){++calls;return 7;}});
      copy(p,out);
      print(out.size(),calls);
      Object.defineProperty(rows,1,{get:function(){++calls;throw 76;}});
      try{copy(p,out);}catch(e){print(e,calls,out.size());}
      out.items.push=function(row){++calls;this[0]=row;};
      try{copy(p,out);}catch(e){print(e,calls,out.size());}
    "#;
    for step in [1, 2, 7, 19, 53, u64::MAX] {
        METHOD_ARITIES.set(0);
        let expected = run(src, step, false);
        assert!(expected.0.contains("76 6 84"));
        assert_eq!(run(src, step, true), expected, "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none() {
        assert_eq!(METHOD_ARITIES.get() & 3, 3);
    }
}

#[cfg(all(test, target_os = "macos"))]
#[test]
fn chained_calls_recheck_powers_and_resume_after_effects() {
    use super::packed::tests::run;
    let src = r#"
        var calls=0, reads=0, builtin=Math.pow, key={}, other={tag:{}};
        var ops={add:function(a,b){ ++calls; return a+b; }};
        function calculate(item,other,ops,n) {
            var sum=0;
            for (var i=0;i<4;i++) {
                if(item.tag!=other.tag) {
                    item.y=ops.add(i,ops.add(n,ops.add(item.x,Math.pow(item.x,item.exp))));
                    sum+=item.y;
                }
            }
            return sum;
        }
        var a={tag:key, x:3, exp:3, y:0};
        for (var n=0;n<40;n++) print(calculate(a,other,ops,n));
        function replace(x,e){ ++reads; return x-e; }
        Math.pow=builtin.bind(null,2);
        print(calculate(a,other,ops,3));
        Math.pow=builtin;
        a.exp={valueOf:function(){ ++reads; throw 17; }};
        try { calculate(a,other,ops,2); } catch (e) { print(e,calls,reads); }
        a.exp=3;
        var b={tag:key,x:3,get exp(){ Math.pow=replace; return 2; },y:0};
        print(calculate(b,other,ops,2),reads);
        Math.pow=builtin;
        a.exp={valueOf:function(){ ++reads; return 2; }};
        print(calculate(a,other,ops,2),reads);

        other.tag=5;
        a.tag={valueOf:function(){ ++reads; return 5; }};
        print(calculate(a,other,ops,1),calls,reads);
    "#;
    for step in [1, 7, 19, 53, u64::MAX] {
        POWER_SITE.set(false);
        assert_eq!(run(src, step, false), run(src, step, true), "step {step}");
    }
    if ["IBEX_JIT_NO_FACTORY_LOOP", "IBEX_JIT_NO_ARM_COLD", "IBEX_JIT_NO_ARM_CALL"]
        .iter().all(|key| std::env::var_os(key).is_none())
    {
        assert!(POWER_SITE.get());
    }
}
