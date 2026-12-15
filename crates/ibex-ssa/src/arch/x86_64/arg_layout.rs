//! Preserve the physical layout of a rooted entry argument across calls and CFG joins.
use super::*;
use crate::hir::{InlinePair, InlineSlots};

#[derive(Clone, Copy)]
pub(in crate::arch) struct Plan {
    value: ValId,
    register: u8,
    stack: i32,
}

impl Plan {
    // @ref LLP 0032.003#2.2 — this witness belongs to one native entry, below its spills.
    pub(super) fn select(hir: &HirFunction, lir: &LirFunction, stack: i32) -> Option<Self> {
        let block = &hir.blocks[0];
        if hir.entry_bc_pc != 0
            || !block.preds.is_empty()
            || lir.pairs.is_empty()
            || lir.selected_stores.is_some()
            || std::env::var_os("IBEX_JIT_NO_ARG_LAYOUT").is_some()
        {
            return None;
        }
        // Only the initial EntryRegs precede every user effect. Require repeated use to
        // amortize the check and reserve one private word for the most-used argument.
        let mut selected = None;
        let mut minimum = 4;
        for &id in &block.insts {
            let inst = &hir.insts[id.0 as usize];
            let HirOp::EntryReg(register) = inst.op else {
                break;
            };
            if inst.dead || !matches!(lir.val_loc[inst.val.0 as usize], Loc::RootSlot(_)) {
                continue;
            }
            let reads = hir
                .insts
                .iter()
                .filter(|i| {
                    !i.dead
                        && matches!(i.op,
                HirOp::LoadObjSlotPoly { obj, slots, .. }
                if obj == inst.val && slots.entries().len() == 2)
                })
                .count();
            if reads >= minimum {
                selected = Some(Self {
                    value: inst.val,
                    register,
                    stack,
                });
                minimum = reads + 1;
            }
        }
        selected
    }

    pub(super) fn initialize(self, e: &mut X64Emitter<'_>, rooted_prefix: usize) {
        let prefix = &e.hir.blocks[0].insts[..rooted_prefix];
        if prefix
            .iter()
            .any(|id| e.hir.insts[id.0 as usize].val == self.value)
        {
            e.load_gp(SCR0, self.value);
        } else {
            let mut a = X64Asm::new(&mut e.buf);
            a.mov_rm64(SCR1, Gpr::Rbp, OFF_FP_REGS);
            a.mov_rm64(SCR0, SCR1, i32::from(self.register) * 8);
        }
        save_capacity(&mut X64Asm::new(&mut e.buf), self.stack);
    }

    pub(in crate::arch) fn read(
        self,
        e: &mut X64Emitter<'_>,
        value: ValId,
        slots: InlineSlots,
        last: Option<u16>,
        miss: Label,
    ) -> bool {
        let &[first, second] = slots.entries() else {
            return false;
        };
        if self.value != value || last.is_some() || e.buf.active != Section::Hot {
            return false;
        }
        read_pair(
            &mut X64Asm::new(&mut e.buf),
            self.stack,
            [first, second],
            slots,
            miss,
        );
        true
    }
}

// Save only the inline capacity. A shape, a pointer or a packed field can change
// across user code or GC. Every successful field read requires capacity >= 1.
fn save_capacity(a: &mut X64Asm<'_>, stack: i32) {
    let save = a.buf.new_label();
    a.xor32_rr(SCR2, SCR2);
    crate::arch::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, save);
    a.mov32_rr(SCR0, SCR0);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp8_ri(SCR1, CELL_OBJECT);
    a.jcc(Cc::Ne, save);
    a.mov32_rr(SCR2, SCR1);
    a.shr32_imm(SCR2, 16);
    a.buf.bind(save);
    a.mov_mr32(Gpr::Rbp, stack, SCR2);
}

fn read_pair(
    a: &mut X64Asm<'_>,
    stack: i32,
    [first, second]: InlinePair,
    slots: InlineSlots,
    miss: Label,
) {
    let ordinary = a.buf.new_label();
    let done = a.buf.new_label();
    a.cmp32_mi(Gpr::Rbp, stack, i32::from(first.1.max(second.1)) + 1);
    a.jcc(Cc::B, ordinary);
    a.mov32_rr(SCR2, SCR0);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, 0);
    a.mov_rm32(SCR3, SCR2, 4);
    let load = |a: &mut X64Asm<'_>, slot| {
        a.mov_rm32(SCR0, SCR2, OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4);
    };
    if first.1 == second.1 {
        let matched = a.buf.new_label();
        a.cmp32_ri(SCR3, first.0 as i32);
        a.jcc(Cc::E, matched);
        a.cmp32_ri(SCR3, second.0 as i32);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(matched);
        load(a, first.1);
    } else {
        let other = a.buf.new_label();
        a.cmp32_ri(SCR3, first.0 as i32);
        a.jcc(Cc::Ne, other);
        load(a, first.1);
        a.jmp(done);
        a.buf.bind(other);
        a.cmp32_ri(SCR3, second.0 as i32);
        a.jcc(Cc::Ne, miss);
        load(a, second.1);
    }
    a.buf.bind(done);
    a.buf.set_section(Section::Far);
    a.buf.bind(ordinary);
    X64Emitter::read_inline_slots(a, slots, None, false, miss);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
}

#[cfg(test)]
mod tests;

impl X64Emitter<'_> {
    pub(super) fn plan_argument(&mut self, visitor: Option<Label>) {
        // Auxiliary entries and parent frames have separate private storage contracts.
        if visitor.is_some()
            || self.buf.parent_end != 0
            || self.lir.direct_step.is_some()
            || self.lir.mapper.is_some()
        {
            return;
        }
        let stack = self.spill_base_off
            - (self.lir.num_int_stack as i32 + self.lir.num_fp_stack as i32) * 8;
        self.argument_layout = Plan::select(self.hir, self.lir, stack);
        if self.argument_layout.is_some() {
            self.frame_bytes += 16;
        }
    }
}
