//! Exact numeric remainder lowering for the Unix x86-64 JIT.

use super::*;
use crate::arch::Label;

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_f64_mod(&mut self, va: ValId, vb: ValId) {
        let const_divisor = match self.hir.inst(vb).op {
            crate::hir::HirOp::ConstF64(bits) => {
                let d = f64::from_bits(bits);
                let k = d as i32;
                (d.is_finite() && (k as f64) == d && k >= 1).then_some(k as u32)
            }
            _ => None,
        };
        let lbl_mod_slow = self.buf.new_label();
        let lbl_mod_done = self.buf.new_label();
        if self.lir.fractional_remainder
            && let Some(divisor) = const_divisor.filter(|d| d.is_power_of_two())
        {
            // @ref LLP 0032.003#2.2 — subtract a multiple in magnitude space and restore the sign.
            let mut a = X64Asm::new(&mut self.buf);
            a.movq_gpr_xmm(SCR2, F_SCR0);
            a.mov_ri64(SCR1, i64::MAX as u64);
            a.and_rr(SCR1, SCR2);
            a.sub_rr(SCR2, SCR1); // Preserve only the dividend's sign.
            a.movq_xmm_gpr(F_SCR1, SCR1);
            a.cvttsd2si_r64(SCR0, F_SCR1);
            // SSE2 returns INT64_MIN for NaN, infinity and magnitudes >= 2^63.
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::L, lbl_mod_slow);
            a.mov_ri64(SCR1, !(u64::from(divisor) - 1));
            a.and_rr(SCR0, SCR1);
            // Clearing bits of the truncated magnitude leaves an exactly
            // representable multiple even when its magnitude exceeds 2^53.
            a.cvtsi2sd_r64(F_SCR0, SCR0);
            a.subsd(F_SCR1, F_SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR1);
            a.or_rr(SCR0, SCR2);
            a.movq_xmm_gpr(F_SCR0, SCR0);
            a.jmp(lbl_mod_done);
            self.finish_mod(va, vb, lbl_mod_slow, lbl_mod_done);
            return;
        }
        {
            let mut a = X64Asm::new(&mut self.buf);
            // Preserve `-0.0 % d == -0.0`: if sign bit is set (negative or `-0.0`), route to slow!
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.mov_ri64(SCR2, 0x41E0_0000_0000_0000u64); // 2^31 (rejects negative, -0.0, >= 2^31, NaN, Inf!)
            a.cmp_rr(SCR0, SCR2);
            a.jcc(Cc::Ae, lbl_mod_slow);
            a.cvttsd2si_r64(SCR0, F_SCR0); // ia in rax (`0 <= ia <= 0x7FFF_FFFF`)
            if const_divisor == Some(3)
                && self.lir.fractional_remainder
                && std::env::var_os("IBEX_JIT_NO_THIRDS").is_none()
            {
                // @ref LLP 0032.003#2.2 — floor(trunc(x)/3) is floor(x/3) for x >= 0.
                // With n < 2^31 the reciprocal error is below one third,
                // so even n % 3 == 2 cannot advance the quotient.
                a.mov_ri32(SCR2, 0x5555_5556);
                a.imul64_rr(SCR0, SCR2);
                a.buf.emit_bytes(&[0x48, 0xC1, 0xE8, 0x20]); // shr rax, 32
                a.lea_sib(SCR0, SCR0, SCR0, 2, 0);
                a.cvtsi2sd_r32(F_SCR1, SCR0);
                a.subsd(F_SCR0, F_SCR1);
                self.finish_mod(va, vb, lbl_mod_slow, lbl_mod_done);
                return;
            }
            a.cvtsi2sd_r32(F_SCR1, SCR0);
            a.ucomisd(F_SCR0, F_SCR1);
            a.jcc(Cc::Ne, lbl_mod_slow);
        }
        if let Some(d) = const_divisor
            && d.is_power_of_two()
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.and32_ri(SCR0, d - 1);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.jmp(lbl_mod_done);
        } else if const_divisor == Some(3) {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR1, SCR0);
            a.mov_ri64(SCR2, 0xAAAA_AAABu64);
            a.buf.emit_bytes(&[0x48, 0x0F, 0xAF, 0xC2]); // imul rax, rdx
            a.buf.emit_bytes(&[0x48, 0xC1, 0xE8, 0x21]); // shr rax, 33
            a.lea_sib(SCR0, SCR0, SCR0, 2, 0);
            a.sub32_rr(SCR1, SCR0);
            a.cvtsi2sd_r32(F_SCR0, SCR1);
            a.jmp(lbl_mod_done);
        } else {
            self.load_fp(F_SCR1, vb);
            let mut a = X64Asm::new(&mut self.buf);
            a.cvttsd2si_r64(SCR1, F_SCR1);
            a.mov_ri64(SCR2, 0x7FFF_FFFFu64);
            a.cmp_rr(SCR1, SCR2);
            a.jcc(Cc::A, lbl_mod_slow);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_mod_slow);
            a.cvtsi2sd_r32(F_SCR0, SCR1);
            a.ucomisd(F_SCR1, F_SCR0);
            a.jcc(Cc::P, lbl_mod_slow);
            a.jcc(Cc::Ne, lbl_mod_slow);
            a.xor32_rr(Gpr::Rdx, Gpr::Rdx);
            a.buf.emit_bytes(&[0x41, 0xF7, 0xF3]); // div r11d
            a.cvtsi2sd_r32(F_SCR0, Gpr::Rdx);
            a.jmp(lbl_mod_done);
        }
        self.finish_mod(va, vb, lbl_mod_slow, lbl_mod_done);
    }

    fn finish_mod(&mut self, va: ValId, vb: ValId, lbl_mod_slow: Label, lbl_mod_done: Label) {
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_mod_slow);
        self.load_fp(F_SCR0, va);
        self.load_fp(F_SCR1, vb);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movq_gpr_xmm(SCR2, F_SCR0);
            a.movq_gpr_xmm(SCR3, F_SCR1);
        }
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(Gpr::Rcx, SCR3);
            a.mov_rr(Gpr::Rdx, SCR2);
            a.mov_ri32(Gpr::Rsi, 4);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowNumBinop);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.movq_xmm_gpr(F_SCR0, Gpr::Rax);
            a.jmp(lbl_mod_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_mod_done);
    }
}
