//! @ref LLP 0029#3.3 — revocable method entry and guest stack checks.
use super::*;

impl Method {
    pub(in crate::arch) fn check_entry(&self, a: &mut X64Asm<'_>, miss: Label, extra: i32) {
        // @ref LLP 0029#3.3 — the live method selects a verified, non-class function.
        // Look up its revocable entry every time.
        if !a.buf.record_module_zero || self.module != 0 {
            a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, self.module as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.guard_record_calls(1 + extra, miss);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov_rm64(SCR1, SCR1, self.id as i32 * 8);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
    }

    pub(in crate::arch) fn prepare(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        nested: Option<&Forward>,
    ) {
        let bound = nested
            .and_then(|n| n.dispatch)
            .map(|d| d.bounds)
            .unwrap_or_default();
        let extra = (bound.frames - 1).max(0);
        self.check_entry(a, miss, extra);
        let ticks = if self.product.is_some() || nested.is_some() {
            2
        } else {
            1
        };
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks.max(bound.ticks));
        a.jcc(Cc::Be, miss);
        a.lea(SCR2, R_FP, SIZE_CALL_FRAME as i32);
        // @ref LLP 0032.002#2.4 — include any nested dispatch high water.
        let child = nested.map_or(0, Forward::child_regs);
        if !a.record_frames_fit(extra) {
            if nested.is_some() {
                a.lea(SCR0, SCR2, extra.max(1) * SIZE_CALL_FRAME as i32);
                a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
            } else {
                a.cmp_rm64(SCR2, R_VM, VM_OFF_FRAMES_END as i32);
            }
            a.jcc(Cc::Ae, miss);
        }
        a.movzx_rm16(SCR3, R_FP, FP_OFF_NUM_REGS as i32);
        a.mov_rm64(SCR0, R_FP, FP_OFF_REGS as i32);
        a.lea_sib(SCR3, SCR0, SCR3, 8, 0);
        let regs = (i32::from(self.regs) + child).max(i32::from(bound.regs));
        a.lea(SCR0, SCR3, regs * 8);
        if !a.record_regs_fit(regs) {
            a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
            a.jcc(Cc::A, miss);
        }
    }
}

impl Method {
    pub(in crate::arch) fn overflow_slot(&self) -> Option<u16> {
        self.overflow.then_some(self.slot)
    }

    // @ref LLP 0032.003#2.1 — the receiver and holder are shared.
    // Check both live slots, even if neither shape nor epoch changed.
    // Leave the holder in R8 and the second closure in SCR0 for a weak fill.
    pub(in crate::arch) fn guard_pair(&self, other: &Self, a: &mut X64Asm<'_>, miss: Label) {
        guard_receiver(a, miss, self.shape, self.epoch, false);
        guard_holder(a, miss);
        a.mov32_rr(Gpr::R8, SCR0);
        guard_slot(a, miss, self.slot, self.overflow);
        self.closure(a, miss);
        a.mov32_rr(SCR0, Gpr::R8);
        guard_slot(a, miss, other.slot, other.overflow);
        other.closure(a, miss);
    }
}

// @ref LLP 0032.002#2.2 — the residual predicate call can spend unused
// direct method cases on receivers with larger callees.
pub(crate) fn add_flag_methods(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
    lir: &mut crate::lir::LirFunction,
) {
    use crate::arch::x86_64_baseline::access::pairs::chains::Chain;
    let Some(Chain::Flag(flag)) = lir.record_chains.first() else {
        return;
    };
    let Some(result) = flag.secondary_call() else {
        return;
    };
    let HirOp::CallProp {
        obj,
        ic,
        bc_pc,
        ref args,
        ..
    } = hir.inst(result).op
    else {
        return;
    };
    if !snap.live_realm
        || !lir.methods.is_empty()
        || !matches!(hir.inst(obj).op, HirOp::LoadPackedValuesElem { .. })
        || cfg.build.despec_pcs.contains(&bc_pc)
        || std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_some()
        || std::env::var_os("IBEX_JIT_NO_SCAN_DISPATCH").is_some()
    {
        return;
    }
    let Some(pic) = vm.modules[module as usize]
        .ics_storage
        .get(hir.fn_id as usize)
        .and_then(|p| p.get(ic as usize))
    else {
        return;
    };
    collect_methods(vm, module, pic, result, args.len(), 24, &mut lir.methods);
    #[cfg(test)]
    if !lir.methods.is_empty() {
        crate::arch::x86_64_baseline::access::pairs::chains::SELECTED_SCAN_METHOD.set(true);
    }
}
