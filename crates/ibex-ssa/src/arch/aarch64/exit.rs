//! @ref LLP 0029#3.2 — AArch64 fuel, resume maps and interpreter exits.
use super::*;

impl Arm64Emitter<'_> {
    pub(super) fn alloc_deopt_stub(&mut self, deopt_id: u32) -> Label {
        self.exit_stub(deopt_id, ibex_vm::jit_exit::JIT_EXIT_REASON_SPEC_GUARD)
    }

    pub(super) fn exit_stub(&mut self, deopt_id: u32, reason: u8) -> Label {
        if let Some(&(lbl, ..)) = self
            .deopt_stubs
            .iter()
            .find(|&&(_, id, r)| id == deopt_id && r == reason)
        {
            return lbl;
        }
        let lbl = self.buf.new_label();
        self.deopt_stubs.push((lbl, deopt_id, reason));
        lbl
    }

    pub(super) fn charge_call_fuel(&mut self, count: u8, deopt: u32) {
        let c = u32::from(count.max(1));
        // @ref LLP 0032.000#2.3 — the unpaid call can retry without retiring the guard.
        let dlbl = self.exit_stub(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_FUEL);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(X_SCR0, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w_imm(X_SCR0, c);
        a.b_cond(ArmCond::Ls, dlbl);
        a.sub_w_imm(X_SCR0, X_SCR0, c);
        a.str_w(X_SCR0, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
    }

    pub(super) fn emit_backedge_fuel(&mut self, target_pc: u32, target_bb: usize) {
        let params = &self.hir.blocks[target_bb].params;
        let pregs = self.hir.block_param_bc_regs.get(target_bb);
        let registers: Vec<_> = params
            .iter()
            .enumerate()
            .map(|(pi, &pv)| {
                (
                    pregs.and_then(|r| r.get(pi)).copied().unwrap_or(pi as u8),
                    pv,
                )
            })
            .collect();
        self.emit_fuel_check(target_pc, &registers);
    }

    // @ref LLP 0029#3.2 — refill before resuming the header. The interpreter
    // expects a positive grant, even when the last tick came from a jump.
    pub(super) fn emit_fuel_check(&mut self, target_pc: u32, registers: &[(u8, ValId)]) {
        let lbl_refill = self.buf.new_label();
        let lbl_cont = self.buf.new_label();
        {
            let mut a = Arm64Asm::new(&mut self.buf);
            a.ldr_w(X_SCR0, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
            a.cbz_w(X_SCR0, lbl_refill);
            a.sub_w_imm(X_SCR0, X_SCR0, 1);
            a.str_w(X_SCR0, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
            a.cbz_w(X_SCR0, lbl_refill);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_refill);
        {
            let fn_id = self.hir.fn_id;
            let mut a = Arm64Asm::new(&mut self.buf);
            a.str_x(X_FP, X_VM, VM_OFF_FP as u32);
            a.ldr_x(X_SCR0, X_VM, VM_OFF_FUNCS as u32);
            a.mov_imm64(X_SCR1, (fn_id as u64) * (SIZE_FUNC_EXEC_META as u64));
            a.add_x(X_SCR0, X_SCR0, X_SCR1);
            a.ldr_x(X_SCR0, X_SCR0, FM_OFF_CODE as u32);
            a.mov_imm64(X_SCR1, target_pc as u64);
            a.add_x(X_SCR0, X_SCR0, X_SCR1);
            a.str_x(X_SCR0, X_VM, VM_OFF_CUR_IP as u32);
            a.mov_x(0, X_VM);
        }
        self.emit_call_helper(JitHelperId::SlowBudget);
        let lbl_paused = self.buf.new_label();
        {
            let mut a = Arm64Asm::new(&mut self.buf);
            a.cbz_w(0, lbl_paused);
            a.str_w(0, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
            a.b(lbl_cont);
            a.buf.bind(lbl_paused);
        }
        for &(bc_r, pv) in registers {
            self.materialize_val_to_scr0(pv);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.ldr_x(X_FP_REGS, X_FP, FP_OFF_REGS as u32);
            a.str_x(X_SCR0, X_FP_REGS, (bc_r as u32) * 8);
        }
        {
            let fn_id = self.hir.fn_id;
            let mut a = Arm64Asm::new(&mut self.buf);
            a.ldr_x(X_SCR0, X_FP, FP_OFF_REGS as u32);
            a.str_x(X_SCR0, X_VM, VM_OFF_PAUSED_REGS as u32);
            a.ldr_x(X_SCR0, X_VM, VM_OFF_FUNCS as u32);
            a.mov_imm64(X_SCR1, (fn_id as u64) * (SIZE_FUNC_EXEC_META as u64));
            a.add_x(X_SCR0, X_SCR0, X_SCR1);
            a.ldr_x(X_SCR0, X_SCR0, FM_OFF_ICS as u32);
            a.str_x(X_SCR0, X_VM, VM_OFF_PAUSED_ICS as u32);
            a.str_w(X_ZR, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
            a.mov_imm64(0, STATUS_BUDGET as u64);
        }
        self.emit_epilogue_return_w0();
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_cont);
    }

    pub(super) fn emit_all_deopt_stubs(&mut self) {
        self.buf.set_section(Section::Far);
        let stubs = self.deopt_stubs.clone();
        for (lbl, deopt_id, reason) in stubs {
            self.buf.bind(lbl);
            let d = self.hir.deopts[deopt_id as usize].clone();
            for &(bc_reg, val_id) in &d.reg_map {
                self.materialize_val_to_scr0(val_id);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.ldr_x(X_FP_REGS, X_FP, FP_OFF_REGS as u32);
                a.str_x(X_SCR0, X_FP_REGS, (bc_reg as u32) * 8);
            }
            let nroots = self.lir.num_root_slots as u32;
            {
                let mut a = Arm64Asm::new(&mut self.buf);
                if nroots > 0 {
                    a.str_x(X_ROOTS, X_VM, VM_OFF_JIT_ROOT_SP as u32);
                }
                a.mov_x(0, X_VM);
                a.mov_x(1, X_FP);
                a.mov_imm64(2, d.bc_pc as u64);
                a.mov_x(3, X_OUT);
            }
            #[cfg(feature = "jit")]
            if reason != ibex_vm::jit_exit::JIT_EXIT_REASON_SPEC_GUARD {
                let mut a = Arm64Asm::new(&mut self.buf);
                a.mov_x(4, X_OUT);
                a.mov_imm64(3, u64::from(reason));
                self.emit_call_helper(JitHelperId::DeoptWithReason);
                self.emit_epilogue_return_w0();
                continue;
            }
            #[cfg(not(feature = "jit"))]
            let _ = reason;
            self.emit_call_helper(JitHelperId::DeoptToInterp);
            self.emit_epilogue_return_w0();
        }
    }
}
