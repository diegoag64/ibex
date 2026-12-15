//! @ref LLP 0032.002#2.4 — numeric powers at saved two-argument calls.
use super::*;
use crate::arch::Label;

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl X64Emitter<'_> {
    pub(super) fn emit_power(&mut self, dst: ValId, pc: u32, args: &[ValId]) -> Option<Label> {
        let &[base, exponent] = args else {
            return None;
        };
        if !self.hir.power_calls.contains(&pc)
            || std::env::var_os("IBEX_JIT_NO_LIVE_POW").is_some()
            || args.iter().any(|v| {
                matches!(
                    self.lir.val_loc[v.0 as usize],
                    crate::lir::Loc::RematUpval(_)
                )
            })
        {
            return None;
        }
        #[cfg(test)]
        EMITTED.set(true);

        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        let save = self.buf.new_label();
        let square = self.buf.new_label();
        let root = self.buf.new_label();
        let other = std::env::var_os("IBEX_JIT_NO_FINITE_POW")
            .is_none()
            .then(|| self.buf.new_label());
        // Argument evaluation can replace Math.pow. Check the original
        // callee and keep both saved words intact for the ordinary call.
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        guard_native_fn(&mut a, BID_MATH_POW, miss);
        a.cmp32_mi_sib(R_CAGE, SCR2, NF_OFF_BOUND_CAP as i32, 0);
        a.jcc(Cc::Ne, miss);
        self.load_gp(SCR0, base);
        self.load_gp(SCR2, exponent);
        let mut a = X64Asm::new(&mut self.buf);
        // Unsigned bit order admits exactly +0 and positive finite bases.
        // This excludes -0, NaNs, tagged inputs and any coercion.
        a.mov_ri64(SCR1, f64::INFINITY.to_bits());
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ae, miss);
        a.movq_xmm_gpr(F_SCR0, SCR0);
        a.mov_ri64(SCR1, 2.0f64.to_bits());
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::E, square);
        a.mov_ri64(SCR1, 0.5f64.to_bits());
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::E, root);

        // +0 raised to any exponent in (0, +Infinity] stays +0.
        // Subtracting one wraps +0 beyond the unsigned upper bound.
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, other.unwrap_or(miss));
        a.sub_ri32(SCR2, 1);
        a.mov_ri64(SCR1, f64::INFINITY.to_bits());
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::B, save);
        a.jmp(miss);
        a.buf.bind(square);
        a.mulsd(F_SCR0, F_SCR0);
        a.jmp(save);
        a.buf.bind(root);
        a.sqrtsd(F_SCR0, F_SCR0);
        a.buf.bind(save);
        a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT, F_SCR0);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(done);
        if let Some(other) = other {
            self.buf.bind(other);
            self.emit_positive_power(dst, done, miss);
        }
        self.buf.bind(miss);
        Some(done)
    }

    // SCR0 and SCR2 still contain the original tagged argument words. A
    // failed exponent check can replay without touching the saved callee.
    fn emit_positive_power(&mut self, dst: ValId, done: Label, miss: Label) {
        use crate::arch::x86_64_enc::Xmm;
        use ibex_vm::jit_rt::JitHelperId;

        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rr(SCR3, SCR2);
        a.shl_imm(SCR3, 1);
        a.mov_ri64(SCR1, f64::INFINITY.to_bits() << 1);
        a.cmp_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, miss);

        let (gp, fp) = self.lir.caller_mask(dst);
        self.emit_save_caller_regs(gp, fp);
        let mut a = X64Asm::new(&mut self.buf);
        a.movq_xmm_gpr(Xmm::Xmm0, SCR0);
        a.movq_xmm_gpr(Xmm::Xmm1, SCR2);
        if std::env::var_os("IBEX_JIT_NO_POW_MEMO").is_none() {
            let at = std::mem::offset_of!(ibex_vm::abi::VmState, numeric_powers);
            a.lea(Gpr::Rdi, R_VM, at as i32);
        } else {
            a.xor32_rr(Gpr::Rdi, Gpr::Rdi);
        }
        // This leaf uses raw doubles and a VM-owned array of bits. It has
        // no guest entry, allocation, root movement or fuel charge.
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
        a.mov_rm64(SCR1, SCR1, JitHelperId::PositivePower as i32 * 8);
        a.call_r(SCR1);
        a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT, Xmm::Xmm0);
        self.emit_restore_caller_regs(gp, fp);
        let mut a = X64Asm::new(&mut self.buf);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(done);
    }
}
