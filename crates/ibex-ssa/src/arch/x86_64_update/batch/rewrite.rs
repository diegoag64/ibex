//! @ref LLP 0032.003#2.1 — repeated scans with a changed affine coefficient.
use super::*;
use crate::arch::x86_64::{F_SCR0, F_SCR1};

// Outgoing call slots below INDEX, dead before any exit to ordinary code.
const ARG: i32 = INDEX - 4;
const SELECT: i32 = ARG - 4;
const REVERSE: i32 = SELECT - 4;
const VALUE: i32 = REVERSE - 4;

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Repeat {
    // The prospective store must change exactly one coefficient. Rcx is
    // the first checked row, SCR1 the caller's packed argument. Keep the
    // replacement factor in SCR2 and the packed bias in SINK.
    fn replace_coefficient(&self, a: &mut X64Asm<'_>, miss: Label, factor: u16, bias: u16) {
        a.cmp32_mi(R_CAGE, 0, 0);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64_sib(R13, R_CAGE, Rcx, 1, 0);
        a.mov_mr32(Rbp, SELECT, R10);
        a.mov_mr32(Rbp, ARG, SCR1);
        self.cache_coefficients(a, miss, factor, bias);
        a.mov_rm32(SCR1, Rbp, SOURCE);
        let replace_bias = a.buf.new_label();
        let ready = a.buf.new_label();
        a.cmp32_rr(SCR1, R10);
        a.jcc(Cc::Ne, replace_bias);
        a.cmp_rm_sib(false, SCR1, R_CAGE, Rcx, offset(bias));
        a.jcc(Cc::E, miss);
        a.mov_rm32(SCR2, Rbp, ARG);
        a.sar32_imm(SCR2, 3);
        a.jmp(ready);
        a.buf.bind(replace_bias);
        a.cmp_rm_sib(false, SCR1, R_CAGE, Rcx, offset(bias));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, Rbp, ARG);
        a.mov_mr32(Rbp, SINK, SCR0);
        a.buf.bind(ready);
    }

    // One leading inverse row can be evaluated once. Its packed difference
    // fits i32 and the divisor is positive, so the truncated quotient fits
    // i32 too. Multiplying back proves exact division. Zero stays positive.
    fn leading_inverse(&self, a: &mut X64Asm<'_>, miss: Label, link: Label) {
        a.xor32_rr(SCR1, SCR1);
        a.mov_mr32(Rbp, REVERSE, SCR1);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.selector.test));
        check_number(a, miss);
        a.cmp_rm32(SCR0, Rbp, SELECT);
        a.jcc(Cc::E, link);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::Le, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.selector.selected));
        same_header(a, R15, miss);
        a.mov32_rr(Rbx, SCR0);
        a.mov_mr32(Rbp, REVERSE, Rbx);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.output));
        same_header(a, R15, miss);
        a.cmp32_rr(Rbx, SCR0);
        a.jcc(Cc::Ae, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset(self.slot));
        check_number(a, miss);
        a.mov_rm32(SCR1, Rbp, SINK);
        a.sub32_rr(SCR0, SCR1);
        a.jcc(Cc::O, miss);
        a.cvtsi2sd_r32(F_SCR0, SCR0);
        a.cvtsi2sd_r32(F_SCR1, SCR2);
        a.divsd(F_SCR0, F_SCR1);
        a.cvttsd2si_r64(SCR1, F_SCR0);
        a.test32_ri(SCR1, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(Rcx, SCR1);
        a.imul32_rr(Rcx, SCR2);
        a.jcc(Cc::O, miss);
        a.cmp32_rr(Rcx, SCR0);
        a.jcc(Cc::Ne, miss);
        a.or32_ri(SCR1, SV_TAG_SMI);
        a.mov_mr32(Rbp, VALUE, SCR1);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::Ae, miss);
    }

    // Prove disjointness with one descending address sequence. Require
    // y > x for each pair, x > the next y and both coefficients below the
    // last x. Check those inequalities on live offsets after every pause.
    pub(super) fn rewrite(&self, a: &mut X64Asm<'_>, miss: Label, factor: u16, bias: u16) {
        #[cfg(test)]
        EMITTED.set(true);
        self.replace_coefficient(a, miss, factor, bias);
        a.mov_ri32(Rbx, -1);
        let validate = a.buf.new_label();
        let link = a.buf.new_label();
        self.leading_inverse(a, miss, link);
        a.buf.bind(validate);
        a.mov_rm32_sib(SCR0, R8, Rdi, 4, 0);
        same_header(a, R13, miss);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(Rcx, SCR0);
        a.buf.bind(link);
        a.mov_rm32(SCR0, Rbp, SELECT);
        a.cmp_rm_sib(false, SCR0, R_CAGE, Rcx, offset(self.selector.test));
        a.jcc(Cc::Ne, miss);
        a.cmp_rm_sib(true, R10, R_CAGE, Rcx, offset(factor));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.output));
        same_header(a, R15, miss);
        a.cmp32_rr(SCR0, Rbx);
        a.jcc(Cc::Ae, miss);
        a.mov32_rr(SCR1, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.selector.selected));
        same_header(a, R15, miss);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.mov32_rr(Rbx, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset(self.slot));
        a.sub_ri32(SCR0, SV_TAG_SMI as i32);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.imul32_rr(SCR0, SCR2);
        a.jcc(Cc::O, miss);
        a.mov_rm32(SCR1, Rbp, SINK);
        a.add32_rr(SCR0, SCR1);
        a.jcc(Cc::O, miss);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, validate);
        a.cmp32_rr(Rbx, R10);
        a.jcc(Cc::Be, miss);
        a.cmp_rm_sib(false, Rbx, R_CAGE, Rcx, offset(bias));
        a.jcc(Cc::Be, miss);

        self.commit_rows(a);
    }

    // At least one forward row followed any inverse. SCR1 holds the
    // checked bias. No input can be changed by an endpoint store, so the
    // first pass produces all subsequent results. The enclosing fuel guard
    // already covers this pass. No call, miss or poll until publication.
    fn commit_rows(&self, a: &mut X64Asm<'_>) {
        a.mov_rm32(SCR0, Rbp, SOURCE);
        a.mov_rm32(SCR3, Rbp, ARG);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset(self.slot), SCR3);
        a.mov_ri32(Rdi, i32::from(self.empty.is_some()));
        let update = a.buf.new_label();
        a.mov_rm32(SCR0, Rbp, REVERSE);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, update);
        a.mov_rm32(SCR3, Rbp, VALUE);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset(self.slot), SCR3);
        a.add_ri32(Rdi, 1);
        a.buf.bind(update);
        a.mov_rm32_sib(Rcx, R8, Rdi, 4, 0);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, offset(self.selector.selected));
        a.mov_rm32_sib(Rcx, R_CAGE, Rcx, 1, offset(self.output));
        a.mov_rm32_sib(Rbx, R_CAGE, SCR0, 1, offset(self.slot));
        a.sub_ri32(Rbx, SV_TAG_SMI as i32);
        a.imul32_rr(Rbx, SCR2);
        a.add32_rr(Rbx, SCR1);
        a.mov_mr32_sib(R_CAGE, Rcx, 1, offset(self.slot), Rbx);
        a.add_ri32(Rdi, 1);
        a.cmp32_rr(Rdi, R9);
        a.jcc(Cc::B, update);
    }
}
