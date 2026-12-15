//! Commit a new traversal cursor after a call without revisiting the loop header.
use super::*;

impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — no effects until the edge, including the tick, is certain.
    pub(super) fn try_cursor(&mut self, bi: usize, next: usize, result: ValId) -> Option<()> {
        use HirOp::*;
        let h = self.hir;
        let arm = &h.blocks[bi];
        let live = |id: &crate::hir::InstId| Some(&h.insts[id.0 as usize]).filter(|i| !i.dead);
        let Terminator::Jump {
            target,
            args,
            is_backedge: false,
        } = &arm.term
        else {
            return None;
        };
        if args.as_slice() != [result] {
            return None;
        }
        let mut it = arm.insts[next..].iter().filter_map(live);
        let first = it.next()?;
        let GuardObjShape {
            val: base,
            shape_id,
            min_inline_cap: cap,
            ..
        } = first.op
        else {
            return None;
        };
        let StoreObjSlot { obj, slot, val, .. } = it.next()?.op else {
            return None;
        };
        if obj != first.val
            || val != result
            || slot >= cap
            || it.next().is_some()
            || self.val_inst_deopt_uses[obj.0 as usize] != 1
            || self.val_term_uses[obj.0 as usize] != 0
            || !matches!(h.inst(base).op, LoadThis)
            || h.overflow_caps.contains_key(&shape_id)
        {
            return None;
        }
        let head = &h.blocks[target.0 as usize];
        let &[cursor] = head.params.as_slice() else {
            return None;
        };
        let mut it = head.insts.iter().filter_map(live);
        let last = it.next()?;
        let GuardObjShape {
            val: owner,
            shape_id: dst,
            min_inline_cap: limit,
            ..
        } = last.op
        else {
            return None;
        };
        let test = it.next()?;
        let Terminator::Branch {
            cond,
            else_bb,
            else_args,
            else_backedge: true,
            ..
        } = &head.term
        else {
            return None;
        };
        if base != owner
            || shape_id != dst
            || it.next().is_some()
            || !matches!(test.op,TaggedIsNullish(v) if v==cursor)
            || *cond != test.val
            || !self.is_val_only_used_in_term(*cond, target.0 as usize)
            || else_args.as_slice() != [base]
            || ![base, cursor, result]
                .into_iter()
                .all(|v| matches!(self.lir.val_loc[v.0 as usize], Loc::RootSlot(_)))
            || !matches!(self.lir.val_loc[last.val.0 as usize], Loc::GpReg(_))
            || std::env::var_os("IBEX_JIT_NO_CALL_CURSOR").is_some()
        {
            return None;
        }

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
        a.cmp32_ri(SCR1, i32::from(cap.max(limit)) << 16);
        a.jcc(Cc::B, miss);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR3, 4, shape_id as i32);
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
        self.store_gp(last.val, SCR2);
        self.emit_edge_moves(else_bb.0 as usize, else_args);
        X64Asm::new(&mut self.buf).jmp(self.bb_labels[else_bb.0 as usize]);
        self.buf.bind(miss);
        self.last_store = None;
        Some(())
    }
}
