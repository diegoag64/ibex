//! Commit a new traversal cursor after a call without revisiting the loop header.
use super::*;

impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — no effects until the edge, including the tick, is certain.
    pub(super) fn try_cursor(&mut self, bi: usize, next: usize, result: ValId) -> Option<()> {
        use crate::arch::predicate::{Cursor, Uses, cursor_after_call};
        let counts = Uses {
            internal: &self.val_inst_deopt_uses,
            edges: &self.val_term_uses,
        };
        let Cursor {
            base,
            cursor,
            owner,
            shape,
            min,
            slot,
            backedge,
        } = cursor_after_call(self.hir, self.lir, bi, next, result, Some(counts))?;

        // Use the post-call roots. A failed check rejoins the ordinary assignment.
        let miss = self.buf.new_label();
        self.load_gp(SCR0, result);
        self.load_gp(SCR2, base);
        let mut a = X64Asm::new(&mut self.buf);
        super::super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov_rr(SCR1, SCR2);
        a.sar_imm(SCR1, 48);
        a.cmp32_ri(SCR1, ((VAL_PTAG_OBJECT as i64) >> 48) as i32);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR3, SCR2);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR3, 1, 0);
        a.cmp8_ri(SCR1, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp32_ri(SCR1, i32::from(min) << 16);
        a.jcc(Cc::B, miss);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR3, 4, shape as i32);
        a.jcc(Cc::Ne, miss);
        // Keep old destinations on the regular barrier path.
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::B, miss);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        a.mov_mr32_sib(
            R_CAGE,
            SCR3,
            1,
            OBJ_OFF_SLOTS as i32 + i32::from(slot) * 4,
            SCR0,
        );
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        self.store_gp(cursor, SCR0);
        self.store_gp(owner, SCR2);
        self.emit_edge_moves(backedge, &[base]);
        X64Asm::new(&mut self.buf).jmp(self.bb_labels[backedge]);
        self.buf.bind(miss);
        self.last_store = None;
        Some(())
    }
}
