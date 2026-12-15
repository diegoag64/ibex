//! @ref LLP 0032.003#2.1 — reset a displaced record before replacing its link.
use super::*;
use crate::arch::x86_64_ring::live;
use crate::hir::Terminator;

#[derive(Clone, Copy)]
pub(in super::super) struct Reset {
    arm: Arm,
    epoch: u32,
}

impl Reset {
    pub(in super::super) fn shape(self) -> u32 {
        self.arm.first.shape
    }

    // @ref LLP 0032.003#2.1 — the only effect of the reset is
    // an integer assignment. The output is already disjoint from
    // these reads by the filter preflight.
    pub(in super::super) fn establishes(
        self,
        field: ObjectSlot,
        global: Global,
        rhs: ObjectSlot,
    ) -> bool {
        let binding = match global {
            Global::Inline(slot) => slot.shape,
            Global::Overflow { shape, .. } => shape,
        };
        self.arm.first == field
            && ![binding, rhs.shape].contains(&field.shape)
            && matches!(self.arm.leaf, Leaf::Store(g,r) if g==global && r==rhs)
    }

    pub(in super::super) fn select(
        e: &X64Emitter<'_>,
        no: usize,
        yes: usize,
        old: ValId,
        global: u32,
        out: u32,
    ) -> Option<Self> {
        if std::env::var_os("IBEX_JIT_NO_RESULT_CHAIN").is_some()
            || std::env::var_os("IBEX_JIT_NO_LINK_RESET").is_some()
        {
            return None;
        }
        let b = &e.hir.blocks[no];
        let mut ops = live(e.hir, b);
        let i = ops.next()?;
        if ops.next().is_some()
            || !matches!(&b.term,Terminator::Jump{target,args,is_backedge:false} if target.0 as usize==yes && args.is_empty())
            || !matches!(&i.op,HirOp::CallProp{obj,args,..} if *obj==old && args.is_empty())
            || e.val_inst_deopt_uses[i.val.0 as usize] != 0
            || e.val_term_uses[i.val.0 as usize] != 0
        {
            return None;
        }
        let site = e.lir.loop_methods.iter().find(|s| s.result == i.val)?;
        if site.write.is_some() || site.argument.is_some() {
            return None;
        }
        let arm = site.arms.iter().find(|a| {
            matches!(a.leaf, Leaf::Store(..)) && ![global, out].contains(&a.first.shape)
        })?;
        Some(Self {
            arm: *arm,
            epoch: site.epoch,
        })
    }
    pub(in super::super) fn emit(self, a: &mut X64Asm<'_>, slot: u16, miss: Label) {
        // Keep all three checked operands across the existing leaf. Its
        // only effect writes an ordinary own slot disjoint from both
        // the previously read global and the selected output.
        a.cmp32_mi_sib(R_CAGE, SCR2, 4, self.arm.first.shape as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR3);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, self.epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(a, miss, 1, i32::from(self.arm.regs), SCR2);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, offset_of(slot));
        object(a, SCR0, miss);
        // The two records have the same shape but distinct identities.
        // A joined selector reads only the original receiver and globals
        // of other shapes, so both saved records still apply.
        a.cmp_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.jcc(Cc::E, miss);
        self.arm.emit(a, miss, false, None);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR1, SCR2);
        a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16);
    }
}
