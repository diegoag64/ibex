//! x86-64 loop prefixes entered normally or through on-stack replacement. Leave
//! any unsupported iteration and fuel refill to the original scalar loop.

use super::x86_64::{F_SCR0, F_SCR1, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use super::x86_64_enc::{Cc, Gpr, X64Asm};
use crate::abi::VM_OFF_FUEL_BUDGET_LEFT;

#[cfg(all(unix, target_arch = "x86_64"))]
mod ordered;

impl<'a> X64Emitter<'a> {
    pub(super) fn emit_loop_prefix(&mut self, bi: usize) {
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.ordered(bi);
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.emit_filter_run(bi);
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.emit_repeated(bi);
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.emit_update_scan(bi);
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.emit_product_matrix(bi);
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.emit_shift_prefix(bi);
        #[cfg(all(unix, target_arch = "x86_64"))]
        if let Some(fill) = self.lir.counter_fill.as_deref()
            && fill.header == bi
        {
            self.emit_counter_fill(bi, *fill);
        }
        #[cfg(all(unix, target_arch = "x86_64"))]
        if let Some(k) = super::x86_64_fill::filter::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_FILTER_ARRAY").is_none()
            && std::env::var_os("IBEX_JIT_NO_FILTER_PREFIX").is_none()
        {
            self.emit_filter_prefix(bi, k);
        }
        if let Some(k) = super::x86_64_fill::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_DESCENDING_FILL").is_none()
        {
            self.emit_descending_fill(bi, k);
        }
        if let Some(k) = super::x86_64_products::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_WIDE_PRODUCTS").is_none()
        {
            self.emit_products(bi, k);
        }
        if let Some(k) = super::x86_64_distance::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_DISTANCE").is_none()
        {
            self.emit_distance_row(k);
        }
        if let Some(k) = super::x86_64_interval::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_INTERVAL").is_none()
        {
            let exit = self.bb_labels[k.exit];
            self.emit_interval(bi, k, exit);
        }
        if let Some(k) = super::x86_64_ring::select(self.hir, bi)
            && std::env::var_os("IBEX_JIT_NO_RING").is_none()
        {
            let exit = self.bb_labels[k.exit];
            self.emit_ring(bi, k, exit);
        }

        if self.hir.entry_bc_pc != 0 {
            if let Some(kernel) = crate::sink::osr_byte_sum(self.hir, bi) {
                self.emit_osr_byte_sum(kernel);
            } else if let Some(kernel) = crate::sink::osr_reduction(self.hir, bi) {
                self.emit_osr_reduction(kernel);
            }
        }
    }

    // @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — consume only full, exactly representable iterations in this slice
    pub(super) fn emit_osr_byte_sum(&mut self, k: crate::sink::OsrByteSum) {
        let scalar = self.buf.new_label();
        // Reject non-integral and very large seeds before reassociating any adds.
        // An i32 plus at most i32::MAX bytes is exactly representable in f64.
        self.guard_exact_i32(k.sum, SCR3, scalar);
        self.guard_exact_i32(k.index, SCR3, scalar);
        // SCR3 holds the index. The loop bound is a distinct OSR input.
        self.load_gp(SCR2, k.data);
        self.load_gp(Gpr::Rdi, k.len);
        self.load_fp(F_SCR0, k.limit);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.cvtsi2sd_r32(F_SCR1, Gpr::Rdi);
            a.ucomisd(F_SCR0, F_SCR1);
            a.jcc(Cc::P, scalar);
            a.jcc(Cc::Ne, scalar);
            a.cmp32_ri(SCR3, 0);
            a.jcc(Cc::L, scalar);
            a.cmp32_rr(SCR3, Gpr::Rdi);
            a.jcc(Cc::Ge, scalar);

            // Leave one scalar iteration to handle either exit or a slice refill.
            // Every skipped iteration is therefore a taken, one-tick backedge.
            a.sub32_rr(Gpr::Rdi, SCR3);
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            let bounded = a.buf.new_label();
            a.cmp32_rr(Gpr::Rdi, SCR0);
            a.jcc(Cc::Be, bounded);
            a.mov32_rr(Gpr::Rdi, SCR0);
            a.buf.bind(bounded);
            a.cmp32_ri(Gpr::Rdi, 16);
            a.jcc(Cc::Be, scalar);
            a.sub_ri32(Gpr::Rdi, 1);
            a.sub32_rr(SCR0, Gpr::Rdi);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.add_rr(SCR2, SCR3);
            a.add_rr(SCR3, Gpr::Rdi);
            a.cvtsi2sd_r32(F_SCR0, SCR3);
        }
        self.store_fp(k.index, F_SCR0);
        Self::emit_byte_sum(&mut X64Asm::new(&mut self.buf));
        self.load_fp(F_SCR1, k.sum);
        X64Asm::new(&mut self.buf).addsd(F_SCR0, F_SCR1);
        self.store_fp(k.sum, F_SCR0);
        self.buf.bind(scalar);
    }

    // @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — leave the exit and the next budget poll to the scalar loop
    pub(super) fn emit_osr_reduction(&mut self, k: crate::sink::OsrReduction) {
        let scalar = self.buf.new_label();
        if let Some((val, id)) = k.closure {
            self.load_gp(SCR0, val);
            super::x86_64_call::guard_closure(&mut X64Asm::new(&mut self.buf), id, scalar);
        }
        self.guard_exact_i32(k.sum, SCR0, scalar);
        self.guard_exact_i32(k.index, SCR3, scalar);
        self.guard_exact_i32(k.limit, SCR2, scalar);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(SCR3, 0);
            a.jcc(Cc::L, scalar);
            a.cmp32_rr(SCR3, SCR2);
            a.jcc(Cc::Ge, scalar);

            // Compute min((limit - index - 1) / stride, (budget - 1) / ticks).
            // A skipped trip always takes the backedge and never triggers a poll.
            a.sub32_rr(SCR2, SCR3);
            a.sub_ri32(SCR2, 1);
            a.shr32_imm(SCR2, k.stride_shift);
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(SCR0, 1);
            a.jcc(Cc::Be, scalar);
            a.mov32_rr(SCR1, SCR0);
            a.sub_ri32(SCR1, 1);
            if k.call_tick {
                a.shr32_imm(SCR1, 1);
            }
            let bounded = a.buf.new_label();
            a.cmp32_rr(SCR2, SCR1);
            a.jcc(Cc::Be, bounded);
            a.mov32_rr(SCR2, SCR1);
            a.buf.bind(bounded);
            if k.period_mask != 0 {
                a.and32_ri(SCR2, !k.period_mask);
            }
            a.test32_rr(SCR2, SCR2);
            a.jcc(Cc::E, scalar);

            a.sub32_rr(SCR0, SCR2);
            if k.call_tick {
                a.sub32_rr(SCR0, SCR2);
            }
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.cvtsi2sd_r32(F_SCR0, SCR2);
            a.mov_ri64(SCR1, k.mean_per_backedge.to_bits());
            a.movq_xmm_gpr(F_SCR1, SCR1);
            a.mulsd(F_SCR0, F_SCR1);
            a.shl32_imm(SCR2, k.stride_shift);
            a.add32_rr(SCR3, SCR2);
        }
        self.load_fp(F_SCR1, k.sum);
        X64Asm::new(&mut self.buf).addsd(F_SCR0, F_SCR1);
        self.store_fp(k.sum, F_SCR0);
        X64Asm::new(&mut self.buf).cvtsi2sd_r32(F_SCR0, SCR3);
        self.store_fp(k.index, F_SCR0);
        self.buf.bind(scalar);
    }
}
