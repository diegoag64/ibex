//! @ref LLP 0029#3.2 — AArch64 fuel, resume maps and interpreter exits.
use super::*;

// @ref LLP 0029#3.3 — the entry, early root overflow and every later
// exit must agree on the same aligned callee-save area.
#[derive(Clone, Copy)]
pub(super) struct SavedPairs {
    gp: u16,
    fp: u16,
}

impl SavedPairs {
    pub(super) fn new(locations: &[Loc], fp: u16) -> Self {
        let mut gp = 0u16;
        for &loc in locations {
            if let Loc::GpReg(reg) = loc {
                gp |= 1 << reg;
            }
        }
        // x24 is always saved with x23. The remaining pairs start at x25.
        Self { gp: gp >> 1, fp }
    }

    fn pairs(regs: &[u32], used: u16) -> impl DoubleEndedIterator<Item = (u32, u32)> {
        regs.as_chunks::<2>()
            .0
            .iter()
            .enumerate()
            .filter_map(move |(i, &[x, y])| (used & (3 << (2 * i)) != 0).then_some((x, y)))
    }

    pub(super) fn push(self, a: &mut Arm64Asm<'_>) {
        for (x, y) in Self::pairs(&ALLOC_GP[1..], self.gp) {
            a.stp_x_pre(x, y, X_SP, -16);
        }
        for (x, y) in Self::pairs(&ALLOC_FP, self.fp) {
            a.stp_d_pre(x, y, X_SP, -16);
        }
    }

    pub(super) fn pop(self, a: &mut Arm64Asm<'_>) {
        for (x, y) in Self::pairs(&ALLOC_FP, self.fp).rev() {
            a.ldp_d_post(x, y, X_SP, 16);
        }
        for (x, y) in Self::pairs(&ALLOC_GP[1..], self.gp).rev() {
            a.ldp_x_post(x, y, X_SP, 16);
        }
    }
}

#[test]
fn each_allocated_register_pair_is_saved_once_and_restored_in_reverse() {
    for gp in 0u16..32 {
        let locations: Vec<_> = (0..5)
            .filter(|&r| gp & (1 << r) != 0)
            .map(Loc::GpReg)
            .collect();
        for fp in 0u16..64 {
            let saved = SavedPairs::new(&locations, fp);
            let mut buf = CodeBuf::new();
            let mut a = Arm64Asm::new(&mut buf);
            saved.push(&mut a);
            saved.pop(&mut a);
            let bytes = buf.cur_buf();
            let mut expected = Vec::new();
            for (mask, x, y) in [(0b00110, 25, 26), (0b11000, 27, 28)] {
                if gp & mask != 0 {
                    expected.push((false, x, y));
                }
            }
            for (mask, x, y) in [(3, 8, 9), (12, 10, 11), (48, 12, 13)] {
                if fp & mask != 0 {
                    expected.push((true, x, y));
                }
            }
            assert_eq!(bytes.len(), expected.len() * 8);
            let mut words = bytes
                .as_chunks::<4>()
                .0
                .iter()
                .copied()
                .map(u32::from_le_bytes);
            for (double, x, y) in expected {
                let operands = x | (X_SP << 5) | (y << 10);
                // STP [sp, #-16]! and LDP [sp], #16 in the respective register class.
                let (push, pop) = if double {
                    (0x6dbf_0000, 0x6cc1_0000)
                } else {
                    (0xa9bf_0000, 0xa8c1_0000)
                };
                assert_eq!(words.next(), Some(push | operands));
                assert_eq!(words.next_back(), Some(pop | operands));
            }
        }
    }
}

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
