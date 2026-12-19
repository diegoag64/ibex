//! @ref LLP 0032.003#2.2 — keep each completed byte in the original view.
//! A character miss leaves the current iteration to the scalar loop.
use super::*;
use crate::arch::distance::Row;

impl Arm64Emitter<'_> {
    pub(super) fn distance_row(&mut self, r: Row) {
        if !r.allocated(self.lir) {
            return;
        }
        #[cfg(test)]
        crate::arch::distance::EMITTED.set(true);
        let scalar = self.buf.new_label();
        let finish = self.buf.new_label();
        let top = self.buf.new_label();
        // x0 = byte view, w1 = length, x2 = text, x3 = comparison key.
        for (reg, v) in [r.data, r.len, r.text, r.key].into_iter().enumerate() {
            self.load_gp(reg as u32, v);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_pointer_tag(3, 9, VAL_PTAG_STRING);
        a.b_cond(ArmCond::Ne, scalar);
        // The text guard also accepts external strings. Only read an
        // inline payload after checking the representation of both strings.
        a.mov_imm64(10, (0xff | C_FLAG_TWO_BYTE) as u64);
        for reg in [2, 3] {
            a.add_x_uxtw(reg, X_CAGE, reg);
            a.ldr_w(9, reg, 0);
            a.and_w(9, 9, 10);
            a.cmp_w_imm(9, CELL_STRING_INLINE as u32);
            a.b_cond(ArmCond::Ne, scalar);
        }
        a.ldr_w(9, 3, 4);
        a.cmp_w_imm(9, 1);
        a.b_cond(ArmCond::Ne, scalar);
        a.ldrb_w(3, 3, STR_INLINE_OFF_DATA as u32);
        // These exact signed integers exclude negative zero. Taking the
        // scalar edge before the first cell must preserve every seed bit.
        if self.use_jscvt {
            a.mov_imm64(11, i32::MAX as u64);
        }
        for (reg, v) in [
            (4, r.index),
            (5, r.limit),
            (6, r.prev),
            (7, r.curr),
            (12, r.best),
        ] {
            if self.use_jscvt {
                // Z requires an exact signed i32, excluding -0. One unsigned
                // comparison rejects negatives and exact_seed's reserved MAX.
                self.load_fp(D_SCR0, v);
                let mut a = Arm64Asm::new(&mut self.buf);
                a.fjcvtzs_w_d(reg, D_SCR0);
                a.b_cond(ArmCond::Ne, scalar);
                a.cmp_w(reg, 11);
                a.b_cond(ArmCond::Cs, scalar);
                continue;
            }
            self.exact_seed(v, scalar);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.cmp_w_imm(9, 0);
            a.b_cond(ArmCond::Lt, scalar);
            a.mov_w(reg, 9);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w(4, 5);
        a.b_cond(ArmCond::Cs, scalar);
        a.ldr_w(9, 2, 4);
        a.cmp_w(5, 9);
        a.b_cond(ArmCond::Hi, scalar);
        a.add_x(2, 2, 4);
        // Last access in either row is base + limit. The sum fits u32
        // and must also fit signed i32 before GuardIndex can be skipped.
        for reg in [6, 7] {
            a.add_w(9, reg, 5);
            a.cmp_w_imm(9, 0);
            a.b_cond(ArmCond::Lt, scalar);
            a.cmp_w(9, 1);
            a.b_cond(ArmCond::Cs, scalar);
            a.add_x(reg, reg, 0);
            a.add_x(reg, reg, 4);
        }
        // No poll can occur within this prefix. Subtract the actual
        // completed count at finish, including when a character is absent.
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as u32;
        a.sub_w(9, 5, 4);
        a.ldr_w(0, X_VM, fuel);
        a.cmp_w(0, 9);
        a.b_cond(ArmCond::Ls, scalar);
        a.add_w(0, 0, 4);
        a.ldr_x(1, X_VM, VM_OFF_ASCII_CHARS as u32);
        // @ref LLP 0032.003#2.2 — the previous store supplies the next
        // insertion byte. The full row minimum stays in W12.
        a.ldrb_w(13, 7, 0);
        a.mov_imm64(14, 255);
        a.buf.bind(top);
        a.ldrb_w(9, 2, STR_INLINE_OFF_DATA as u32);
        a.cmp_w_imm(9, 128);
        a.b_cond(ArmCond::Cs, finish);
        a.ldr_w_scaled(10, 1, 9);
        a.cbz_w(10, finish);
        // Reload both previous-row bytes because the rows may overlap.
        a.ldrb_w(11, 6, 1);
        a.ldrb_w(10, 6, 0);
        a.cmp_w(9, 3);
        a.cset_w(9, ArmCond::Ne);
        a.add_w(10, 10, 9);
        a.cmp_w(11, 13);
        a.csel_w(11, 11, 13, ArmCond::Cc);
        a.add_x_imm(11, 11, 1);
        a.cmp_w(10, 11);
        a.csel_w(10, 10, 11, ArmCond::Cc);
        // A cost of 256 stores zero, but still compares as 256.
        a.strb_w(10, 7, 1);
        a.and_w(13, 10, 14);
        a.cmp_w(12, 10);
        a.csel_w(12, 12, 10, ArmCond::Cc);
        for reg in [2, 4, 6, 7] {
            a.add_x_imm(reg, reg, 1);
        }
        a.cmp_w(4, 5);
        a.b_cond(ArmCond::Cc, top);
        a.buf.bind(finish);
        a.sub_w(0, 0, 4);
        a.str_w(0, X_VM, fuel);
        a.scvtf_d_w(0, 12);
        a.scvtf_d_w(1, 4);
        self.store_fp(r.best, 0);
        self.store_fp(r.index, 1);
        self.buf.bind(scalar);
    }
}
