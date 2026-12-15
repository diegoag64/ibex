//! @ref LLP 0032.003#2.1 — join a null edge to a preflighted call and a terminal store.
use super::*;
use crate::arch::x86_64::{OFF_OUT_RET, R_ROOTS};
use crate::arch::x86_64_ring::{branch, live};

#[derive(Clone, Copy)]
pub(crate) struct Finish {
    pub(super) entry: Label,
    pub(in super::super::super) repeat: Option<Label>,
    pub(super) reset: Option<loop_methods::reset::Reset>,
    pub(super) old: ValId,
    arg: ValId,
    callee_receiver: ValId,
    pub(in super::super::super) field: ObjectSlot,
    global: Global,
    exact_inline: Option<u16>,
    pub(in super::super::super) last: u16,
}

impl X64Emitter<'_> {
    pub(in super::super::super) fn finish_step(
        &mut self,
        first_call: ValId,
        out: ValId,
        obj: ValId,
        arg: ValId,
    ) -> Option<Finish> {
        let p = self.lir.direct_step.as_deref()?;
        let h = self.hir;
        if self.joined_step.is_some()
            || std::env::var_os("IBEX_JIT_NO_JOIN_STEP").is_some()
            || std::env::var_os("IBEX_JIT_NO_EARLY_LOOKUP").is_some()
        {
            return None;
        }
        let HirOp::Call {
            callee,
            this_val,
            args,
            ..
        } = &h.inst(p.result).op
        else {
            return None;
        };
        if args.as_slice() != [obj, arg]
            || !matches!(h.inst(*callee).op,HirOp::GetById{obj,..} if obj==*this_val)
        {
            return None;
        }
        // Match the same lookup as lookup_method. No other invocation
        // of this continuation can own the label.
        let first = self.lir.methods.iter().find(|m| {
            m.shape != 0 && matches!(h.inst(m.result).op,HirOp::Call{callee:c,..} if c==*callee)
        })?;
        if first.result != p.result || first.id != p.id {
            return None;
        }
        let b = h
            .blocks
            .iter()
            .find(|b| b.insts.contains(&h.inst(out).id))?;
        let mut tail = live(h, b);
        tail.find(|i| i.val == out)?;
        let read = tail.next()?;
        let old = tail.next()?;
        let cond = tail.next()?;
        // Require only the local use of each skipped guard/global,
        // including recovery maps. The null value and both method
        // arguments have root homes on the original lookup path.
        let single = |v: ValId| {
            self.val_inst_deopt_uses[v.0 as usize] == 1 && self.val_term_uses[v.0 as usize] == 0
        };
        let HirOp::LoadObjSlot { obj: base, slot } = old.op else {
            return None;
        };
        if tail.next().is_some()
            || base != read.val
            || !single(read.val)
            || !self.is_val_only_used_in_term(cond.val, b.id.0 as usize)
            || !matches!(cond.op,HirOp::TaggedIsNullish(v) if v==old.val)
            || !matches!(self.lir.val_loc[old.val.0 as usize], Loc::RootSlot(_))
        {
            return None;
        }
        let (yes, no) = branch(h, b, cond)?;
        if yes <= b.id.0 as usize {
            return None;
        }
        let mut it = live(h, &h.blocks[yes]);
        let guard = it.next()?;
        let store = it.next()?;
        let global = it.next()?;
        let g = it.next()?;
        let binding = it.next()?;
        if binding.val != *this_val
            || it.next()?.val != *callee
            || it.next()?.val != p.result
            || ![guard.val, global.val, g.val].into_iter().all(single)
            || !matches!(global.op, HirOp::LoadGlobal)
            || !matches!(store.op,HirOp::StoreObjSlot {obj:a,slot:s,val,..} if a==guard.val && s==slot && val==obj)
        {
            return None;
        }
        let HirOp::GuardObjShape {
            val,
            shape_id: shape,
            min_inline_cap: cap,
            ..
        } = g.op
        else {
            return None;
        };
        if val != global.val {
            return None;
        }
        let mut exact_inline = None;
        let global = match binding.op {
            HirOp::LoadObjSlot { obj, slot } if obj == g.val && slot.checked_add(1)? == cap => {
                if let Some(&known) = h.overflow_caps.get(&shape) {
                    let exact = u16::try_from(known).ok()?;
                    if exact < cap {
                        return None;
                    }
                    exact_inline = Some(exact);
                }
                Global::Inline(ObjectSlot { shape, slot })
            }
            HirOp::LoadObjOverflowSlot {
                obj, ov_slot: slot, ..
            } if obj == g.val => {
                let exact = u16::try_from(*h.overflow_caps.get(&shape)?).ok()?;
                if exact < cap {
                    return None;
                }
                Global::Overflow {
                    shape,
                    slot,
                    cap: exact,
                }
            }
            _ => return None,
        };
        let exit = &h.blocks[p.target];
        if !matches!(exit.term,Terminator::Return(v) if v==old.val) {
            return None;
        }
        let mut end = live(h, exit);
        let last_guard = end.next()?;
        let HirOp::StoreObjSlot {
            obj: dst,
            slot: last,
            val,
            ..
        } = end.next()?.op
        else {
            return None;
        };
        if dst != last_guard.val || val != arg || end.next().is_some() {
            return None;
        }
        let field = p.body.method.excluded?.omitted;
        if field.slot != slot
            || shape == field.shape
            || h.overflow_caps.contains_key(&field.shape)
            || !matches!(self.lir.val_loc[out.0 as usize], Loc::RootSlot(s) if i32::from(s)*8==p.body.predicted)
        {
            return None;
        }
        for (i, s) in [(read, slot), (guard, slot), (last_guard, last)] {
            if !matches!(i.op,HirOp::GuardObjShape {val,shape_id,min_inline_cap,..} if val==out && shape_id==field.shape && s.checked_add(1)?==min_inline_cap)
            {
                return None;
            }
        }
        let reset = loop_methods::reset::Reset::select(self, no, yes, old.val, shape, field.shape);
        let repeat = reset.and_then(|s| {
            p.repeat
                .as_ref()
                .filter(|r| {
                    r.receiver == obj
                        && r.argument == arg
                        && r.stable(first_call, [s.shape(), field.shape])
                })
                .map(|_| self.buf.new_label())
        });
        let plan = Finish {
            reset,
            repeat,
            entry: self.buf.new_label(),
            old: old.val,
            arg: obj,
            callee_receiver: *this_val,
            field,
            global,
            exact_inline,
            last,
        };
        self.joined_step = Some(plan);
        #[cfg(test)]
        super::EMITTED_FINISH.set(true);
        Some(plan)
    }
}
impl Finish {
    pub(in super::super::super) fn load_owner(self, a: &mut X64Asm<'_>, miss: Label) {
        if let (Global::Inline(slot), Some(cap)) = (self.global, self.exact_inline) {
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            crate::arch::x86_64_slots::global::guard(a, R_CAGE, SCR0, SCR1, slot.shape, cap, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot.slot));
            object(a, SCR0, miss);
        } else {
            self.global.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
        }
    }
    pub(in super::super::super) fn emit(self, e: &mut X64Emitter<'_>, miss: Label) {
        let mut a = X64Asm::new(&mut e.buf);
        self.field.guard_at(&mut a, R_CAGE, SCR3, SCR1, miss);
        if self.reset.is_none() {
            a.cmp32_mi_sib(
                R_CAGE,
                SCR3,
                offset_of(self.field.slot),
                SmallValue::NULL.0 as i32,
            );
            a.jcc(Cc::Ne, miss);
        }

        a.mov_rm32_sib(SCR1, R_CAGE, SCR3, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        e.load_gp(SCR2, self.arg);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov32_rr(SCR2, SCR2);
        // Keep old-to-young writes on the ordinary path.
        let safe = a.buf.new_label();
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        for (reg, fail) in [(SCR3, safe), (SCR2, miss)] {
            a.mov32_rr(SCR0, reg);
            a.sub32_rr(SCR0, SCR1);
            a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.jcc(Cc::B, fail);
        }
        a.buf.bind(safe);
        // The global shape is disjoint from the destination.
        self.load_owner(&mut a, miss);
        // Commit the store once and publish the only two live results.
        // Every later miss must resume at the lookup, including failures
        // before any of the private method's fuel is charged.
        if let Some(reset) = self.reset {
            a.cmp32_mi_sib(
                R_CAGE,
                SCR3,
                offset_of(self.field.slot),
                SmallValue::NULL.0 as i32,
            );
            let ready = a.buf.new_label();
            a.mov_ri64(SCR1, VAL_ETAG_NULL);
            a.jcc(Cc::E, ready);
            reset.emit(&mut a, self.field.slot, miss);
            a.buf.bind(ready);
        }
        a.mov_mr32_sib(R_CAGE, SCR3, 1, offset_of(self.field.slot), SCR2);
        if self.reset.is_none() {
            a.mov_ri64(SCR1, VAL_ETAG_NULL);
        }
        e.store_gp(self.old, SCR1);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        e.store_gp(self.callee_receiver, SCR0);
        X64Asm::new(&mut e.buf).jmp(self.entry);
    }
    pub(super) fn end(self, e: &mut X64Emitter<'_>, root: i32) {
        let mut a = X64Asm::new(&mut e.buf);
        // Every successful update verified the writable destination
        // against this root. The filter guard covers the final slot.
        // There is no call, safepoint or exit between these stores.
        a.mov_rm32(SCR0, R_ROOTS, root);
        a.mov_rm32(SCR1, Gpr::Rbp, PACKED);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(self.last), SCR1);
        if let Some(again) = self.repeat {
            e.lir
                .direct_step
                .as_ref()
                .unwrap()
                .repeat
                .as_ref()
                .unwrap()
                .emit(e, self.old, again);
        }
        e.load_gp(SCR0, self.old);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_rm64(SCR1, Gpr::Rbp, OFF_OUT_RET);
        a.mov_mr64(SCR1, 0, SCR0);
        a.mov_ri32(Gpr::Rax, STATUS_OK);
        e.emit_epilogue_return_eax();
    }
}
