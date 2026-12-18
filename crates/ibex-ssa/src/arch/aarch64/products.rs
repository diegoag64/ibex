//! @ref LLP 0032.003#2.2 — wide products from split integers. The
//! original scalar header handles short fuel and any unfinished suffix.
use super::*;
use crate::arch::products::Product;

impl Arm64Emitter<'_> {
    pub(super) fn wide_product(&mut self, bi: usize, p: Product) {
        if !p.allocated(self.hir, self.lir, bi) {
            return;
        }
        #[cfg(test)]
        crate::arch::products::EMITTED.set(true);
        let scalar = self.buf.new_label();
        let finish = self.buf.new_label();
        let doubles = self.buf.new_label();
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as u32;
        self.exact_seed(p.count, scalar);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.cmp_w_imm(9, 1);
        a.b_cond(ArmCond::Lt, scalar);
        a.mov_w(6, 9);
        a.ldr_w(10, X_VM, fuel);
        a.cmp_w(10, 6);
        a.b_cond(ArmCond::Ls, scalar);
        // Keep the original SSA locations untouched. x0 and x1 point to
        // the first source and destination, x8 selects the source layout.
        for (reg, storage, start) in [(1, p.dst, p.j), (0, p.src, p.i)] {
            self.load_gp(reg, storage);
            self.load_gp(9, start);
            let mut a = Arm64Asm::new(&mut self.buf);
            a.mov_w(9, 9);
            a.mov_imm64(8, 1);
            a.and_x(8, reg, 8);
            if reg == 1 {
                a.cbz_w(8, scalar);
            }
            a.sub_x(reg, reg, 8);
            const {
                assert!(DA_OFF_LEN == SVA_OFF_LEN && DA_OFF_DATA == SVA_OFF_DATA);
            }
            a.ldr_w(10, reg, SVA_OFF_LEN as u32);
            a.add_x(11, 9, 6);
            a.cmp_x(11, 10);
            a.b_cond(ArmCond::Hi, scalar);
            a.add_x_lsl(reg, reg, 9, 2);
            if reg == 0 {
                let ready = a.buf.new_label();
                a.cbnz_w(8, ready);
                a.add_x_lsl(0, 0, 9, 2);
                a.buf.bind(ready);
            }
        }
        self.load_gp(4, p.lo);
        self.load_gp(9, p.hi);
        self.load_gp(5, p.carry);
        let mut a = Arm64Asm::new(&mut self.buf);
        let bits = u32::from(p.bits);
        a.mov_w(4, 4);
        a.mov_w(9, 9);
        a.add_x_lsl(4, 4, 9, bits / 2);
        a.mov_w(5, 5);
        a.mov_w(7, X_ZR);
        a.mov_imm64(2, (1u64 << (bits + 3)) - 1);
        a.mov_imm64(3, u64::from(0x8000_0000 | SV_TAG_MASK));
        a.add_x_imm(0, 0, SVA_OFF_DATA as u32);
        a.add_x_imm(1, 1, SVA_OFF_DATA as u32);
        a.cbz_w(8, doubles);
        let top = a.buf.new_label();
        a.buf.bind(top);
        a.ldr_w_scaled(9, 0, 7);
        a.ldr_w_scaled(10, 1, 7);
        // Check both lanes together. After subtracting the SMI tag, a
        // negative SMI has its sign bit set and any other representation
        // has a nonzero low tag. Keep the original tagged addend in w10.
        a.sub_w_imm(9, 9, SV_TAG_SMI);
        a.sub_w_imm(8, 10, SV_TAG_SMI);
        a.orr_w(8, 8, 9);
        a.and_w(8, 8, 3);
        a.cbnz_w(8, finish);
        accumulate(&mut a, bits, top);
        a.b(finish);
        a.buf.bind(doubles);
        // Only bitwise operations consume the source, so truncation is
        // sufficient. Multiply the invariant factor by eight instead.
        a.add_x_lsl(4, X_ZR, 4, 3);
        a.mov_imm64(12, ibex_value::SMI_MAX as u64);
        let top = a.buf.new_label();
        a.buf.bind(top);
        a.ldr_d_scaled(0, 0, 7);
        a.ldr_w_scaled(10, 1, 7);
        a.and_w(8, 10, 3);
        a.cmp_w_imm(8, SV_TAG_SMI);
        a.b_cond(ArmCond::Ne, finish);
        a.fcmp_d(0, 0);
        a.b_cond(ArmCond::Vs, finish);
        a.fcvtzs_x_d(9, 0);
        a.cmp_x(9, 12);
        a.b_cond(ArmCond::Hi, finish);
        accumulate(&mut a, bits, top);
        a.buf.bind(finish);
        // w7 is exactly the number of committed stores. w5 still holds
        // the incoming carry if the very first element failed.
        a.ldr_w(9, X_VM, fuel);
        a.sub_w(9, 9, 7);
        a.str_w(9, X_VM, fuel);
        a.sub_w(6, 6, 7);
        if p.returns_carry(self.hir, bi) && std::env::var_os("IBEX_JIT_NO_PRODUCT_RETURN").is_none()
        {
            let partial = a.buf.new_label();
            a.cbnz_w(6, partial);
            a.scvtf_d_w(0, 5);
            a.str_d(0, X_OUT, 0);
            a.mov_imm64(0, STATUS_OK as u64);
            self.emit_epilogue_return_w0();
            self.buf.bind(partial);
        }
        self.store_gp(p.carry, 5);
        for id in [p.i, p.j] {
            self.load_gp(9, id);
            Arm64Asm::new(&mut self.buf).add_w(9, 9, 7);
            self.store_gp(id, 9);
        }
        Arm64Asm::new(&mut self.buf).scvtf_d_w(0, 6);
        self.store_fp(p.count, 0);
        self.buf.bind(scalar);
    }
}

// Both loads precede this store, including for overlapping ranges.
// The proof bounds the result to 28 remainder bits and 31 carry bits.
// After scaling by eight, the destination tag stays in the low three bits.
fn accumulate(a: &mut Arm64Asm<'_>, bits: u32, top: Label) {
    a.madd_x(9, 9, 4, 10);
    a.add_x_lsl(9, 9, 5, 3);
    a.and_w(10, 9, 2);
    a.lsr_x_imm(5, 9, bits + 3);
    a.str_w_scaled(10, 1, 7);
    a.add_x_imm(7, 7, 1);
    a.cmp_w(7, 6);
    a.b_cond(ArmCond::Cc, top);
}
