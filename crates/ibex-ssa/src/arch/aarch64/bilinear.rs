//! @ref LLP 0032.003#2.2 — no effects until the whole sample row fits.
use super::*;
use crate::arch::stencil::bilinear;

impl Arm64Emitter<'_> {
    pub(super) fn try_bilinear(&mut self, bi: usize) {
        let Some(row) = bilinear::checked(self.hir, self.lir, bi) else {
            return;
        };
        let slow = self.buf.new_label();
        self.stencil_stride(row.pitch, slow);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w_imm(1, 1);
        a.b_cond(ArmCond::Lt, slow);

        // x0 is the width, x1 the pitch and x2 the starting index.
        self.exact_seed(row.start, slow);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w_imm(X_SCR0, 0);
        a.b_cond(ArmCond::Lt, slow);
        a.mov_w(2, X_SCR0);
        self.exact_seed(row.width, slow);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_w(0, X_SCR0);
        a.cmp_w_imm(0, 1);
        a.b_cond(ArmCond::Lt, slow);

        // Keep all allocated registers intact, including edge arguments
        // required by the original loop on a miss.
        for (i, v) in row.arrays().into_iter().enumerate() {
            self.load_gp(3 + i as u32, v);
        }
        self.load_fp(17, row.y_origin());
        for (i, v) in row.pairs().into_iter().enumerate() {
            self.load_fp(18 + i as u32, v);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        // Clamping leaves NaN unordered. FCVTZS maps it to zero. All
        // other indices are bounded by the ordered, nonnegative interval.
        a.fmov_d_x(0, X_ZR);
        a.mov_imm64(11, i32::MAX as u64);
        for i in 0..2 {
            a.fcmp_d(20 + i, 0);
            a.b_cond(ArmCond::Lt, slow);
            a.fcmp_d(22 + i, 20 + i);
            a.b_cond(ArmCond::Lt, slow);
            a.fcvtzs_x_d(9 + i, 22 + i);
            a.cmp_x(9 + i, 11);
            a.b_cond(ArmCond::Cs, slow);
            a.add_x_imm(9 + i, 9 + i, 1);
        }
        // The lower right neighbor bounds all four loads. Prove that
        // corner in wide arithmetic, then check the three linear streams.
        a.madd_x(11, 10, 1, 9);
        a.ldr_w(12, 5, DA_OFF_LEN as u32);
        a.cmp_x(11, 12);
        a.b_cond(ArmCond::Cs, slow);
        a.add_x(7, 2, 0);
        for reg in [3, 4, 6] {
            a.ldr_w(12, reg, DA_OFF_LEN as u32);
            a.cmp_x(7, 12);
            a.b_cond(ArmCond::Cs, slow);
        }
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as u32;
        a.ldr_w(9, X_VM, fuel);
        a.cmp_x(9, 0);
        a.b_cond(ArmCond::Ls, slow);
        a.sub_w(9, 9, 0);
        a.str_w(9, X_VM, fuel);

        // x3 and x4 walk the displacements, x5 holds the source base
        // and x6 advances through the output. Nothing here can collect.
        for reg in [3, 4, 6] {
            a.add_x_lsl(reg, reg, 2, 3);
            a.add_x_imm(reg, reg, DA_OFF_DATA as u32 + 8);
        }
        a.add_x_imm(5, 5, DA_OFF_DATA as u32);
        a.add_x_lsl(7, 6, 0, 3);
        a.mov_imm64(9, 1.0f64.to_bits());
        a.fmov_d_x(24, 9);
        a.fmov_d(16, 24);
        a.mov_imm64(9, VAL_CANONICAL_NAN);
        a.fmov_d_x(25, 9);
        let top = a.buf.new_label();
        a.buf.bind(top);
        emit_sample(&mut a);
        a.cmp_x(6, 7);
        a.b_cond(ArmCond::Cc, top);
        a.b(self.bb_labels[row.exit]);
        a.buf.bind(slow);
        #[cfg(test)]
        bilinear::EMITTED.set(true);
    }
}

fn emit_sample(a: &mut Arm64Asm<'_>) {
    // Select the original coordinate on a tie or NaN. Keep both
    // displacements read before any write, even on overlapping arrays.
    for i in 0..2 {
        a.ldr_d(i, 3 + i, 0);
        a.fmul_d(i, 18 + i, i);
        a.fsub_d(i, 16 + i, i);
        a.fcmp_d(i, 20 + i);
        a.fcsel_d(i, 20 + i, i, ArmCond::Cc);
        a.fcmp_d(i, 22 + i);
        a.fcsel_d(i, 22 + i, i, ArmCond::Gt);
        a.fcvtzs_x_d(9 + i, i);
        a.scvtf_d_w(2 + i, 9 + i);
        a.fsub_d(4 + i, i, 2 + i);
        a.fsub_d(6 + i, 24, 4 + i);
    }
    a.madd_x(11, 10, 1, 9);
    a.add_x_lsl(11, 5, 11, 3);
    a.add_x_lsl(12, 11, 1, 3);
    a.ldp_d(26, 27, 11);
    a.ldp_d(28, 29, 12);
    // Keep distinct rounding points and the original operand order.
    for i in 0..2 {
        a.fmul_d(26 + i, 7, 26 + i);
        a.fmul_d(28 + i, 5, 28 + i);
        a.fadd_d(26 + i, 26 + i, 28 + i);
    }
    a.fmul_d(26, 6, 26);
    a.fmul_d(27, 4, 27);
    a.fadd_d(26, 26, 27);
    a.fcmp_d(26, 26);
    a.fcsel_d(26, 26, 25, ArmCond::Vc);
    a.str_d(26, 6, 0);
    a.fadd_d(16, 16, 24);
    for reg in [3, 4, 6] {
        a.add_x_imm(reg, reg, 8);
    }
}
