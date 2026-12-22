//! @ref LLP 0032.003#2.2 — wide products from split integers. The
//! original scalar header handles short fuel and any unfinished suffix.
use super::*;
use crate::arch::products::{
    Product,
    entry::{Array, array, entry},
};

impl Arm64Emitter<'_> {
    pub(super) fn wide_product(&mut self, bi: usize, p: Product) {
        if !p.allocated(self.hir, self.lir, bi) {
            return;
        }
        #[cfg(test)]
        crate::arch::products::EMITTED.set(true);
        let scalar = self.buf.new_label();
        let finish = self.buf.new_label();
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
        steps(&mut a, bits, finish, None);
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

// w7 counts committed stores. The entry path also saves the old values
// for rollback. A partial update at the scalar header just resumes there.
fn steps(a: &mut Arm64Asm<'_>, bits: u32, finish: Label, undo: Option<Label>) {
    let doubles = a.buf.new_label();
    let done = finish;
    let finish = undo.unwrap_or(done);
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
    if undo.is_some() {
        a.str_w_scaled(10, 13, 7);
    }
    accumulate(a, bits, top);
    a.b(done);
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
    if undo.is_some() {
        a.str_w_scaled(10, 13, 7);
    }
    accumulate(a, bits, top);
}

// All entry operands are still in the guest register file. Reject
// tags, negative zero and fractional indices by round-tripping the bits.
fn exact_arg(a: &mut Arm64Asm<'_>, r: u8, out: u32, limit: u32, miss: Label) {
    a.ldr_x(10, 17, u32::from(r) * 8);
    a.fmov_d_x(0, 10);
    a.fcvtzs_x_d(out, 0);
    a.mov_imm64(11, u64::from(limit));
    a.cmp_x(out, 11);
    a.b_cond(ArmCond::Hi, miss);
    a.scvtf_d_w(0, out);
    a.fmov_x_d(11, 0);
    a.cmp_x(11, 10);
    a.b_cond(ArmCond::Ne, miss);
}

impl Arm64Emitter<'_> {
    pub(super) fn try_product_entry(&mut self) {
        let Some(p) = entry(self.hir) else { return };
        if [
            "IBEX_JIT_NO_PRODUCT_ENTRY",
            "IBEX_JIT_NO_WIDE_PRODUCTS",
            "IBEX_JIT_NO_PRODUCT_RETURN",
        ]
        .iter()
        .any(|e| std::env::var_os(e).is_some())
        {
            return;
        }
        let (Some(src), Some(dst)) = (array(self.hir, p.src), array(self.hir, p.dst)) else {
            return;
        };
        if src.slot >= 1024 || dst.slot >= 1024 {
            return;
        }
        #[cfg(test)]
        ENTRY_EMITTED.set(true);
        // No SSA allocations have been filled yet. x17 holds the guest
        // register file. Keep fuel in w16 until every store succeeds.
        let miss = self.buf.new_label();
        let mut a = Arm64Asm::new(&mut self.buf);
        a.ldr_x(17, X_FP, FP_OFF_REGS as u32);
        exact_arg(&mut a, p.count, 6, 64, miss);
        a.cbz_w(6, miss);
        a.ldr_w(16, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.cmp_w(16, 6);
        a.b_cond(ArmCond::Ls, miss);
        exact_arg(&mut a, p.carry, 5, p.carry_max as u32, miss);
        let bits = u32::from(p.bits);
        // This factor feeds only bitwise operators. Reject tags and NaN
        // before conversion because FCVTZS would otherwise produce zero.
        a.ldr_d(0, 17, u32::from(p.factor) * 8);
        a.fcmp_d(0, 0);
        a.b_cond(ArmCond::Vs, miss);
        a.fcvtzs_x_d(4, 0);
        a.mov_imm64(10, p.bound as u64);
        a.cmp_x(4, 10);
        a.b_cond(ArmCond::Hi, miss);
        if p.masked {
            a.mov_imm64(10, (1u64 << bits) - 1);
            a.and_w(4, 4, 10);
        }
        array_start(&mut a, 0, src, p.i, miss);
        array_start(&mut a, 1, dst, p.j, miss);
        a.mov_w(7, X_ZR);
        a.mov_imm64(2, (1u64 << (bits + 3)) - 1);
        a.mov_imm64(3, u64::from(0x80000000 | SV_TAG_MASK));
        // No calls, allocation, or suspension in this interval. Save up
        // to 64 prior words on the native stack, addressed through x13.
        a.sub_x_imm(X_SP, X_SP, 256);
        a.add_x_imm(13, X_SP, 0);
        let undo = a.buf.new_label();
        let success = a.buf.new_label();
        steps(&mut a, bits, success, Some(undo));
        a.buf.bind(success);
        a.add_x_imm(X_SP, X_SP, 256);
        a.sub_w(16, 16, 6);
        a.str_w(16, X_VM, VM_OFF_FUEL_BUDGET_LEFT as u32);
        a.scvtf_d_w(0, 5);
        a.str_d(0, X_OUT, 0);
        a.mov_imm64(0, STATUS_OK as u64);
        self.emit_epilogue_return_w0();
        let mut a = Arm64Asm::new(&mut self.buf);
        a.buf.set_section(Section::Far);
        // A replay can observe overlapping arrays. Restore every word
        // before returning to the first instruction with the original fuel.
        a.buf.bind(undo);
        let empty = a.buf.new_label();
        a.cbz_w(7, empty);
        let reverse = a.buf.new_label();
        a.buf.bind(reverse);
        a.sub_w_imm(7, 7, 1);
        a.ldr_w_scaled(9, 13, 7);
        a.str_w_scaled(9, 1, 7);
        a.cbnz_w(7, reverse);
        a.buf.bind(empty);
        a.add_x_imm(X_SP, X_SP, 256);
        a.b(miss);
        a.buf.set_section(Section::Hot);
        a.buf.bind(miss);
    }
}

// x0 and x1 are the first source and destination addresses. w8 is
// the source representation. w6 is the positive trip count.
fn array_start(a: &mut Arm64Asm<'_>, reg: u32, f: Array, base: u8, miss: Label) {
    let Array {
        slot,
        cap,
        shape,
        alternate,
        ..
    } = f;
    exact_arg(a, base, 15, i32::MAX as u32 - 1, miss);
    if let Some(r) = f.arg {
        a.ldr_x(9, 17, u32::from(r) * 8);
    } else {
        a.ldr_x(9, X_FP, FP_OFF_THIS_VAL as u32);
    }
    a.cmp_pointer_tag(9, 10, VAL_PTAG_OBJECT);
    a.b_cond(ArmCond::Ne, miss);
    a.cbz_w(9, miss);
    a.add_x_uxtw(9, X_CAGE, 9);
    a.ldrb_w(10, 9, 0);
    a.cmp_w_imm(10, u32::from(CELL_OBJECT));
    a.b_cond(ArmCond::Ne, miss);
    a.ldrh_w(10, 9, 2);
    a.cmp_w_const(10, 11, cap.into());
    a.b_cond(ArmCond::Cc, miss);
    a.ldr_w(10, 9, 4);
    a.cmp_w_const(10, 11, shape);
    if shape != alternate {
        let yes = a.buf.new_label();
        a.b_cond(ArmCond::Eq, yes);
        a.cmp_w_const(10, 11, alternate);
        a.buf.bind(yes);
    }
    a.b_cond(ArmCond::Ne, miss);
    a.ldr_w(9, 9, OBJ_OFF_SLOTS as u32 + u32::from(slot) * 4);
    a.and_w_low_three(10, 9);
    a.cbnz_w(10, miss);
    a.cbz_w(9, miss);
    a.add_x(9, X_CAGE, 9);

    super::numeric::checked_backing(a, reg == 1, miss);
    if reg == 0 {
        a.mov_w(8, 10);
    } else {
        a.cbz_w(10, miss);
    }
    a.add_x(9, 15, 6);
    a.cmp_x(9, 12);
    a.b_cond(ArmCond::Hi, miss);
    a.add_x_imm(reg, 11, SVA_OFF_DATA as u32);
    a.add_x_lsl(reg, reg, 15, 2);
    if reg == 0 {
        let next = a.buf.new_label();
        a.cbnz_w(8, next);
        a.add_x_lsl(0, 0, 15, 2);
        a.buf.bind(next);
    }
}

#[cfg(test)]
thread_local! {
    static ENTRY_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn product_entry_recovers_the_last_slot_and_live_getters() {
    use crate::arch::products::tests::{SOURCE, run};
    for tail in [
        "",
        "n=65;",
        "y[65]=0.5;",
        "y=x; j=0; x[64]={valueOf(){print(x[1]); return 33}};",
        "y=x; j=2; x[65]=-1;",
        "Object.defineProperty(src, 'data', {get(){ print('get'); return y; }});",
        "dst.data = x; Object.freeze(x);",
    ] {
        let src = SOURCE
            .replace(
                "CHANGE",
                &format!(
                    r#"
            for (let t=9;t<68;t++) x[t]=y[t]=t;
            n=64;
            const src={{data:x}}, dst={{data:y}};
            {tail}
        "#
                ),
            )
            .replace("advance({data:x}, {data:y},", "advance(src, dst,")
            .replace("print(y.join", "print(x.join(',')); print(y.join");
        for step in [61, 64, 65, u64::MAX] {
            let (expected, pauses, _) = run(&src, step, false);
            ENTRY_EMITTED.set(false);
            let (actual, stops, _) = run(&src, step, true);
            if step == u64::MAX
                && ["PRODUCT_ENTRY", "WIDE_PRODUCTS", "PRODUCT_RETURN"]
                    .iter()
                    .all(|v| std::env::var_os(format!("IBEX_JIT_NO_{v}")).is_none())
            {
                assert!(ENTRY_EMITTED.get(), "no entry for {tail}");
            }
            assert_eq!((actual, stops), (expected, pauses), "{tail} at {step}");
        }
    }
}
