//! @ref LLP 0032.002#2.1 — keep the caller compiled across a compact call.
use super::*;

impl Arm64Emitter<'_> {
    pub(super) fn compact_call(&mut self, inst: &crate::hir::HirInst, miss: Label) -> bool {
        if self.hir.has_exc_handlers || std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_some() {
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
            } if args.len() <= 5 => {
                self.load_gp(5, *callee);
                (*this_val, args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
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
            } if args.is_empty() && *bc_pc == self.hir.deopts[*deopt as usize].bc_pc => {
                self.probe_field(*obj, *atom, *ic, miss);
                Arm64Asm::new(&mut self.buf).ldr_x(5, X_SP, 0);
                #[cfg(test)]
                METHOD_EMITTED.set(true);
                (*obj, args, *dst_bc_reg, *bc_pc, *post_pc, *deopt)
            }
            _ => return false,
        };
        #[cfg(test)]
        CALL_ARITIES.set(CALL_ARITIES.get() | (1 << args.len()));
        // Only a same-module closure uses the ordinary guest-frame helper.
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(X_SCR1, VAL_PTAG_MASK);
        a.and_x(X_SCR2, 5, X_SCR1);
        a.mov_imm64(X_SCR1, VAL_PTAG_OBJECT);
        a.cmp_x(X_SCR2, X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(X_SCR2, 5);
        a.add_x(X_SCR2, X_CAGE, X_SCR2);
        a.ldrb_w(X_SCR1, X_SCR2, 0);
        a.cmp_w_imm(X_SCR1, u32::from(CELL_CLOSURE));
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(X_SCR1, X_SCR2, CL_OFF_MOD_ID as u32);
        a.ldr_w(X_SCR0, X_VM, VM_OFF_CUR_MODULE_ID as u32);
        a.cmp_w(X_SCR0, X_SCR1);
        a.b_cond(ArmCond::Ne, miss);
        a.ldr_w(X_SCR1, X_VM, VM_OFF_JIT_DEPTH as u32);
        a.cmp_w_imm(X_SCR1, C_AOT_MAX_DEPTH);
        a.b_cond(ArmCond::Cs, miss);
        // Load every operand while SP still points at this frame's spills.
        self.load_gp(6, this_val);
        for (i, &arg) in args.iter().enumerate() {
            self.load_gp(i as u32, arg);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        // Stack arguments occupy [0,24), followed by an 8-byte output
        // and at most five tagged arguments. Keep SP 16-byte aligned.
        const SPACE: u32 = 80;
        a.sub_x_imm(X_SP, X_SP, SPACE);
        a.add_x_imm(7, X_SP, 32);
        for i in 0..args.len() {
            a.str_x(i as u32, 7, (i as u32) * 8);
        }
        a.mov_x(0, X_VM);
        a.mov_x(1, X_FP);
        a.ldr_x(2, X_VM, VM_OFF_FUNCS as u32);
        a.mov_imm64(
            X_SCR0,
            u64::from(self.hir.fn_id) * SIZE_FUNC_EXEC_META as u64,
        );
        a.add_x(2, 2, X_SCR0);
        a.mov_imm64(3, u64::from(bc_pc));
        a.mov_imm64(4, u64::from(post_pc));
        // Darwin packs stack arguments at their natural alignment.
        let stride = if cfg!(target_vendor = "apple") { 4 } else { 8 };
        a.mov_imm64(X_SCR0, args.len() as u64);
        a.str_w(X_SCR0, X_SP, 0);
        a.mov_imm64(X_SCR0, u64::from(dst_bc_reg));
        a.str_w(X_SCR0, X_SP, stride);
        a.add_x_imm(X_SCR0, X_SP, 24);
        a.str_x(X_SCR0, X_SP, 2 * stride);
        self.emit_call_helper(JitHelperId::CompactCallNoleaf);
        let mut a = Arm64Asm::new(&mut self.buf);
        let failed = a.buf.new_label();
        a.cbnz_w(0, failed);
        a.ldr_x(X_SCR2, X_SP, 24);
        a.add_x_imm(X_SP, X_SP, SPACE);
        self.store_gp(inst.val, X_SCR2);
        self.buf.set_section(Section::Far);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.buf.bind(failed);
        a.add_x_imm(X_SP, X_SP, SPACE);
        let other = a.buf.new_label();
        // @ref LLP 0032.001#2.2 — a paused child owns the destination
        // and suspended frame pointers. Restore only its caller's live map.
        a.cmp_w_imm(0, STATUS_BUDGET as u32);
        a.b_cond(ArmCond::Ne, other);
        for &(reg, v) in &self.hir.deopts[deopt as usize].reg_map {
            if reg == dst_bc_reg {
                continue;
            }
            self.materialize_val_to_scr0(v);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.ldr_x(X_FP_REGS, X_FP, FP_OFF_REGS as u32);
            a.str_x(X_SCR0, X_FP_REGS, u32::from(reg) * 8);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(0, STATUS_BUDGET as u64);
        a.buf.bind(other);
        self.emit_epilogue_return_w0();
        self.buf.set_section(Section::Hot);
        true
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static METHOD_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static CALL_ARITIES: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}
