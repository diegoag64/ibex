//! @ref LLP 0032.003#2.2 — preflight adjacent rows before the first write.
use super::*;
use crate::arch::stencil::{Input, Stencil, Stride, checked_coefficients};

// d0..d7 can carry one value per row. x0..x7, x9 and x10 hold the
// corresponding row addresses plus the two neighboring rows.
const ROW_REGS: [u32; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 9, 10];

impl Arm64Emitter<'_> {
    pub(super) fn stencil_stride(&mut self, stride: Stride, slow: Label) {
        let uv = match stride {
            Stride::Cell(uv) => uv,
            Stride::Number(v) => {
                self.exact_seed(v, slow);
                Arm64Asm::new(&mut self.buf).mov_w(1, X_SCR0);
                return;
            }
        };
        // The three stride reads are from the same captured variable.
        // Reload the cell because the last read can already be dead.
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_w(1, X_FP, FP_OFF_CLOSURE as u32);
        a.add_x(1, X_CAGE, 1);
        a.ldr_w(1, 1, (CL_OFF_UPVALS + usize::from(uv) * 4) as u32);
        a.mov_imm64(9, u64::from(SV_TAG_MASK));
        a.and_w(10, 1, 9);
        a.cmp_w_imm(10, SV_TAG_CELL);
        a.b_cond(ArmCond::Ne, slow);
        a.mov_imm64(10, u64::from(!SV_TAG_MASK));
        a.and_w(1, 1, 10);
        a.cbz_w(1, slow);
        a.add_x(1, X_CAGE, 1);
        a.ldrb_w(10, 1, 0);
        a.cmp_w_imm(10, u32::from(CELL_UPVAL_CELL));
        a.b_cond(ArmCond::Ne, slow);
        a.ldr_w(1, 1, UPVAL_OFF_VALUE as u32);
        a.and_w(10, 1, 9);
        a.cmp_w_imm(10, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, slow);
        a.asr_w_imm(1, 1, 3);
    }

    pub(super) fn emit_stencil(&mut self, s: &Stencil) {
        if checked_coefficients(s, self.hir, self.lir).is_none() {
            return;
        }
        // Near a refill or the end of the grid a smaller group often
        // still fits. Either success jumps to the same outer backedge.
        self.sweep::<8>(s);
        self.sweep::<4>(s);
        #[cfg(test)]
        crate::arch::stencil::EMITTED.set(true);
    }

    fn sweep<const ROWS: u32>(&mut self, s: &Stencil) {
        const { assert!(ROWS.is_power_of_two() && ROWS >= 2 && ROWS <= 8) }
        let slow = self.buf.new_label();
        // The outer test passed for this row. Its successor must be
        // exact, and the final row must pass the same ordered comparison.
        self.exact_seed(s.next, slow);
        self.load_fp(0, s.height);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w_imm(9, 2);
        a.b_cond(ArmCond::Lt, slow);
        a.mov_imm64(10, u64::from(i32::MAX as u32 - (ROWS - 1)));
        a.cmp_w(9, 10);
        a.b_cond(ArmCond::Gt, slow);
        a.add_x_imm(9, 9, ROWS - 2);
        a.scvtf_d_w(1, 9);
        a.fcmp_d(0, 1);
        a.b_cond(ArmCond::Lt, slow);

        self.exact_seed(s.width, slow);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(0, X_SCR0);
        a.cmp_w_imm(0, 1);
        a.b_cond(ArmCond::Lt, slow);
        self.stencil_stride(s.stride, slow);
        self.load_gp(2, s.above);
        self.load_gp(3, s.first);
        self.load_gp(4, s.below);
        self.load_gp(5, s.src);
        self.load_gp(6, s.dst);
        let mut a = Arm64Asm::new(&mut self.buf);
        // Keep both boundary columns outside the write set. Match the
        // exact three stream starts and bound the whole rectangle in u64.
        a.cmp_w_imm(1, 3);
        a.b_cond(ArmCond::Lt, slow);
        a.sub_w_imm(9, 1, 1);
        a.cmp_w(0, 9);
        a.b_cond(ArmCond::Cs, slow);
        a.cmp_w_imm(2, 0);
        a.b_cond(ArmCond::Lt, slow);
        a.mov_w(2, 2);
        a.add_x(9, 2, 1);
        a.add_x_imm(9, 9, 1);
        a.mov_w(3, 3);
        a.cmp_x(3, 9);
        a.b_cond(ArmCond::Ne, slow);
        a.add_x_lsl(9, 2, 1, 1);
        a.mov_w(4, 4);
        a.cmp_x(4, 9);
        a.b_cond(ArmCond::Ne, slow);
        a.cmp_x(5, 6);
        a.b_cond(ArmCond::Eq, slow);
        a.add_x_lsl(9, 2, 1, ROWS.trailing_zeros());
        a.add_x(9, 9, 0);
        a.ldr_w(10, 5, DA_OFF_LEN as u32);
        a.cmp_x(9, 10);
        a.b_cond(ArmCond::Cs, slow);
        a.add_x(9, 9, 1);
        a.ldr_w(10, 6, DA_OFF_LEN as u32);
        a.cmp_x(9, 10);
        a.b_cond(ArmCond::Cs, slow);

        // Stay inside this grant. The common outer backedge still
        // charges the last tick of ROWS * (width + 1).
        a.add_x_imm(9, 0, 1);
        a.add_x_lsl(9, X_ZR, 9, ROWS.trailing_zeros());
        a.ldr_w(10, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_x(10, 9);
        a.b_cond(ArmCond::Ls, slow);
        a.sub_w(10, 10, 9);
        a.add_x_imm(10, 10, 1);
        a.str_w(10, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);

        // x11 is the end of the upper halo, x12 the displacement to
        // the source. No allocated register is overwritten by the batch.
        a.sub_x(12, 5, 6);
        a.add_x_imm(12, 12, 8);
        a.add_x_lsl(14, 6, 2, 3);
        a.add_x_imm(14, 14, DA_OFF_DATA as u32);
        a.add_x_lsl(11, 14, 0, 3);
        a.mov_x(0, 14);
        a.mov_x(14, 1);
        let rows = &ROW_REGS[..ROWS as usize + 2];
        for pair in rows.windows(2) {
            a.add_x_lsl(pair[1], pair[0], 14, 3);
        }
        for r in 0..ROWS {
            a.ldr_d(r, rows[r as usize + 1], 0);
        }
        a.mov_imm64(14, VAL_CANONICAL_NAN);
        a.fmov_d_x(29, 14);
        // The matcher allows at most twelve operations. Load coefficients
        // even from spill slots once per group, outside the column loop.
        for (i, &(_, input)) in s.ops.iter().enumerate() {
            if let Input::Invariant(v) = input {
                self.load_fp(16 + i as u32, v);
            }
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        let top = a.buf.new_label();
        a.buf.bind(top);
        // Address each row from the cell just to the left. The upper
        // neighbor is ready while right and below retain the old values.
        for r in 0..ROWS {
            let i = r as usize;
            let base = rows[i + 1];
            for (j, &(op, input)) in s.ops.iter().enumerate() {
                let rhs = match input {
                    Input::Invariant(_) => 16 + j as u32,
                    Input::Above if r != 0 => r - 1,
                    _ => {
                        match input {
                            Input::Right => a.ldr_d(28, base, 16),
                            Input::Above => a.ldr_d(28, rows[i], 8),
                            Input::Below => a.ldr_d(28, rows[i + 2], 8),
                            Input::Source => a.ldr_d_reg(28, base, 12),
                            Input::Invariant(_) => unreachable!(),
                        }
                        28
                    }
                };
                match op {
                    NumBinOp::Add => a.fadd_d(r, r, rhs),
                    NumBinOp::Sub => a.fsub_d(r, r, rhs),
                    NumBinOp::Mul => a.fmul_d(r, r, rhs),
                    NumBinOp::Div => a.fdiv_d(r, r, rhs),
                    NumBinOp::Mod => unreachable!(),
                }
            }
            // Only the stored value needs canonical bits. The carry
            // feeds arithmetic alone, so a NaN stays NaN until a store.
            a.fcmp_d(r, r);
            a.fcsel_d(30, r, 29, ArmCond::Vc);
            a.str_d(30, base, 8);
        }
        for &reg in rows {
            a.add_x_imm(reg, reg, 8);
        }
        a.cmp_x(0, 11);
        a.b_cond(ArmCond::Cc, top);
        self.load_fp(0, s.next);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(9, f64::from(ROWS - 1).to_bits());
        a.fmov_d_x(1, 9);
        a.fadd_d(0, 0, 1);
        self.store_fp(s.next, 0);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.b(self.bb_labels[s.exit]);
        a.buf.bind(slow);
    }
}
