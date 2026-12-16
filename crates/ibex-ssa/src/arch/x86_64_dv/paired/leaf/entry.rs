//! @ref LLP 0032.002#2.4 — reach the live recursive branch using a single global lookup.
mod closed;
use super::*;

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static COPIED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(in crate::arch) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Plan {
    fn visitor_fields(&self, a: &mut X64Asm<'_>, miss: Label) {
        global::small_record(a, SCR3, SCR1, self.shape, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, field(self.head));
        a.mov_rm32_sib(SCR2, R_CAGE, SCR3, 1, field(self.tail));
        for reg in [SCR0, SCR2] {
            a.test32_ri(reg, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.test32_rr(reg, reg);
            a.jcc(Cc::E, miss);
        }
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.or_rr(SCR2, SCR1);
        // The only incoming value is rooted. Keep the two fields private
        // until the global and inherited instance checks have passed.
        a.mov_rr(Gpr::R8, SCR0);
        a.mov_rr(Gpr::R9, SCR2);
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.4 — bind the public entry before its prologue.
    // The helper's global check must already cover the counter slot.
    pub(in crate::arch) fn visitor_address(&mut self) -> Option<Label> {
        let p = self.lir.leaf_copy.as_ref()?;
        p.list?.frame?;
        if self.ta_cache.reserved()
            || self.hir.fn_id != p.id
            || p.global.slot < p.count?
            || self.lir.num_root_slots != p.roots
            || std::env::var_os("IBEX_JIT_NO_LOCAL_VISIT").is_some()
        {
            return None;
        }
        let here = self.buf.new_label();
        self.buf.bind(here);
        self.buf.private_cursor = super::super::repeat::row::select(self);
        if self.buf.private_cursor.is_some()
            && self.lir.used_fp_mask >> 8 == 0
            && std::env::var_os("IBEX_JIT_NO_VISIT_CTOR").is_none()
            && std::env::var_os("IBEX_JIT_NO_PAIR_PROOF").is_none()
        {
            use crate::arch::x86_64::ALLOC_FP;
            self.buf.private_pair = Some((p.ctor, [ALLOC_FP[8], ALLOC_FP[9], ALLOC_FP[10]]));
        }
        self.buf.private_replay = self.buf.private_pair.is_some()
            && self.lir.used_fp_mask >> 2 == 0
            && std::env::var_os("IBEX_JIT_NO_CLOSED_COPY").is_none()
            && std::env::var_os("IBEX_JIT_NO_VISIT_REPLAY").is_none();
        X64Asm::new(&mut self.buf).forget_cursor();
        if self.buf.private_replay
            && self.lir.mapper.as_ref().is_some_and(|p| p.early.is_some())
            && std::env::var_os("IBEX_JIT_NO_WALK_REUSE").is_none()
        {
            let private = self.buf.new_label();
            self.buf.bind(private);
            self.buf.walk_entry = Some((here, private));
        }
        Some(here)
    }

    // Only the two sibling edges and the checked first child can call
    // here from this body. RDI still names
    // the checked overflow storage, R8 the object argument and SCR2 the new
    // guest frame. Keep the normal stack, root publication and exit paths.
    fn enter_local_visitor(&mut self, prefix: usize) {
        use crate::arch::x86_64::{OFF_FP_REGS, OFF_OUT_RET};
        use Gpr::Rbp;
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, Rbp, OFF_FM_PTR);
        a.lea(SCR1, Rbp, OFF_TMP_OUT);
        Self::push_frame(&mut a, self.frame_bytes);
        a.mov_mr64(Rbp, OFF_OUT_RET, SCR1);
        a.mov_mr64(Rbp, OFF_FM_PTR, SCR0);
        a.mov_rr(R_FP, SCR2);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        a.mov_mr64(Rbp, OFF_FP_REGS, SCR2);
        let roots = i32::from(self.lir.num_root_slots);
        a.mov_rm64(R_ROOTS, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, R_ROOTS, roots * 8);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, self.prologue_overflow_lbl.unwrap());
        self.initialize_roots(roots, prefix);
    }

    pub(in crate::arch) fn try_visitor_entry(
        &mut self,
        visitor: Option<Label>,
        prefix: usize,
    ) -> Option<()> {
        let p = self.lir.leaf_copy.as_deref()?;
        let count = p.count?;
        let h = self.hir;
        if h.fn_id != p.id
            || p.global.shape == p.shape
            || p.cap > 4
            || std::env::var_os("IBEX_JIT_NO_VISITOR_ENTRY").is_some()
        {
            return None;
        }
        let entry = h.blocks.first()?;
        let arg = live(h, entry).next()?.val;
        let one = live(h, entry).find(|i| matches!(i.op, ConstF64(_)))?.val;
        let body = &h.blocks[Branch::select(entry)?.yes];
        let target = Branch::select(body)?.yes;
        // Plan::select matched this exact branch and both of its reads.
        let mut reads = live(h, body).map(|i| i.val);
        let (_, global, ctor) = (reads.next()?, reads.next()?, reads.next()?);
        let (_, head, tail) = (reads.next()?, reads.next()?, reads.next()?);
        // This is the visitor's own plan. Its prologue already loaded the
        // argument. Restore every other live value, including recovery uses.
        let kept = [arg, one, global, ctor, head, tail];
        let inputs = &self.lir.block_live_in[target];
        if inputs.len() != kept.len()
            || !kept.iter().all(|v| inputs.contains(v))
            || !matches!(self.lir.val_loc[one.0 as usize], Loc::FpReg(_))
            || !matches!(self.lir.val_loc[global.0 as usize], Loc::GpReg(_))
            || ![arg, ctor, head, tail]
                .iter()
                .all(|v| matches!(self.lir.val_loc[v.0 as usize], Loc::RootSlot(_)))
        {
            return None;
        }
        #[cfg(test)]
        EMITTED.set(true);
        let copy = Visit::select(self, p, [arg, global, tail], target);
        let miss = self.buf.new_label();
        self.load_gp(SCR0, arg);
        let mut a = X64Asm::new(&mut self.buf);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR3, SCR0);
        p.visitor_fields(&mut a, miss);
        global_slots(
            &mut a,
            p.global.shape,
            p.global.cap,
            p.global.slot.max(count),
            miss,
        );
        if let Some(public) = visitor {
            let checked = a.buf.new_label();
            a.jmp(checked);
            let local = a.buf.new_label();
            let last = a.buf.new_label();
            a.buf.bind(last);
            let helper = copy
                .as_ref()
                .and_then(|copy| closed::emit(self, p, copy, tail));
            let replay = helper.and_then(|_| super::replay::select(self, p));
            let traversal = replay
                .zip(helper)
                .and_then(|(reset, helper)| super::traversal::emit(self, p, reset, helper, local));
            self.local_visit = Some(Entries {
                public,
                child: local,
                replay,
                traversal,
                last,
            });
            self.buf.bind(local);
            self.enter_local_visitor(prefix);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR3, Gpr::R8);
            p.visitor_fields(&mut a, miss);
            a.buf.bind(checked);
        }
        let mut a = X64Asm::new(&mut self.buf);
        p.checked_globals(&mut a, miss);
        a.mov32_rr(SCR0, SCR2);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR3, 1, OBJ_OFF_PROTO as i32);
        let known = (a.buf.private_cursor.is_some()
            && self
                .lir
                .predicate
                .as_ref()
                .is_some_and(|scan| scan.global == p.global)
            && std::env::var_os("IBEX_JIT_NO_SCAN_BINDINGS").is_none())
        .then(|| super::super::repeat::row::instance(&mut a, miss));
        p.instance.guard_common(&mut a, miss);
        if let Some(done) = known {
            a.buf.bind(done);
        }
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.mov_rm32(SCR2, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.or_rr(SCR2, SCR1);
        // The small-integer store cannot alias either field. The current
        // entry was already charged and all nested calls remain ahead.
        a.movq_gpr_xmm(SCR3, F_SCR1);
        a.sar_imm(SCR3, 32);
        a.mov_mr32_sib(R_CAGE, Gpr::Rdi, 1, slot(count), SCR3);
        self.store_gp(head, Gpr::R8);
        self.store_gp(tail, Gpr::R9);
        self.store_gp(ctor, SCR0);
        self.store_gp(global, SCR2);
        X64Asm::new(&mut self.buf).mov_ri64(SCR0, 1.0f64.to_bits());
        self.store_gp(one, SCR0);
        let retry = self.bb_labels[target];
        self.visitor_copy = copy;
        let next = self.visitor_copy.as_ref().map_or(retry, |v| v.entry);
        X64Asm::new(&mut self.buf).jmp(next);
        self.buf.bind(miss);
        Some(())
    }
}

// @ref LLP 0032.002#2.4 — carry the parent's immediate prototype and
// global storage proof into a terminal recursive call without a safepoint.
pub(in crate::arch) struct Visit {
    pub(super) call: ValId,
    entry: Label,
    retry: Label,
    binding: u16,
    parent: i32,
    tail: i32,
    callee: ValId,
    item: ValId,
    receiver: ValId,
}

impl Visit {
    fn select(
        e: &mut X64Emitter<'_>,
        p: &Plan,
        [arg, global, tail]: [ValId; 3],
        target: usize,
    ) -> Option<Self> {
        if std::env::var_os("IBEX_JIT_NO_VISIT_COPY").is_some() {
            return None;
        }
        let h = e.hir;
        let mut path = live(h, &h.blocks[target]);
        let (load, guard, item, u, call) = (
            path.next()?,
            path.next()?,
            path.next()?,
            path.next()?,
            path.next()?,
        );
        let LoadObjOverflowSlot {
            obj,
            ov_slot: binding,
            ..
        } = load.op
        else {
            return None;
        };
        let root = |v: ValId| match e.lir.val_loc[v.0 as usize] {
            Loc::RootSlot(r) => Some(i32::from(r) * 8),
            _ => None,
        };
        if obj != global
            || binding > p.global.slot.max(p.count?)
            || !matches!(guard.op,GuardObjShape{val,shape_id,min_inline_cap,..} if val==tail && shape_id==p.shape && min_inline_cap<=4 && p.head<min_inline_cap)
            || !matches!(item.op,LoadObjSlot{obj,slot} if obj==guard.val && slot==p.head)
            || !matches!(u.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !matches!(&call.op,Call{callee,this_val,args,..} if *callee==load.val && *this_val==u.val && args==&[item.val])
            || e.val_inst_deopt_uses[guard.val.0 as usize] != 1
            || e.val_term_uses[guard.val.0 as usize] != 0
            || !e
                .lir
                .methods
                .iter()
                .any(|m| m.result == call.val && m.id == p.id && m.shape == 0)
            || root(load.val)? == root(arg)?
            || root(item.val)? == root(arg)?
            || !matches!(e.lir.val_loc[u.val.0 as usize], Loc::GpReg(_))
        {
            return None;
        }
        Some(Self {
            call: call.val,
            entry: e.buf.new_label(),
            retry: e.bb_labels[target],
            binding,
            parent: root(arg)?,
            tail: root(tail)?,
            callee: load.val,
            item: item.val,
            receiver: u.val,
        })
    }

    // A competing lowering can consume the call. Keep the ordinary
    // nonempty branch as the destination if the paired path never emitted.
    pub(in crate::arch) fn fallback(self, buf: &mut crate::arch::CodeBuf) {
        buf.bind(self.entry);
        X64Asm::new(buf).jmp(self.retry);
    }

    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        plan: &Plan,
        p: Method,
        [restore, primitive, hit]: [Label; 3],
    ) {
        #[cfg(test)]
        COPIED.set(true);
        // Entry has committed the parent increment and restored all
        // live-ins. RDI and F_SCR1 still hold the checked storage and count.
        let miss = self.retry;
        let a = &mut X64Asm::new(&mut e.buf);
        let resume = a.buf.new_label();
        a.jmp(resume);
        a.buf.bind(self.entry);
        a.mov_rm32(SCR2, R_ROOTS, self.tail);
        global::small_record(a, SCR2, SCR1, plan.shape, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(plan.head));
        const {
            assert!(SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
        }
        a.test32_ri(SCR2, SV_TAG_MASK & !SV_TAG_STRING);
        a.jcc(Cc::Ne, miss);
        a.cmp32_ri(SCR2, 1);
        a.jcc(Cc::Be, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(self.binding));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        p.closure(a, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        let tagged = a.buf.new_label();
        a.test32_ri(SCR2, SV_TAG_STRING);
        a.jcc(Cc::E, tagged);
        a.and32_ri(SCR2, !SV_TAG_MASK);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.buf.bind(tagged);
        a.or_rr(SCR2, SCR1);
        a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR1);
        e.store_gp(self.callee, SCR0);
        e.store_gp(self.item, SCR2);
        e.store_gp(self.receiver, SCR1);
        let a = &mut X64Asm::new(&mut e.buf);
        // From here the evaluated call is complete, including the saved
        // closure, receiver and both roots. Its miss invokes that same call.
        let miss = restore;
        a.mov_rr(SCR0, SCR2);
        check_tag(a, VAL_PTAG_OBJECT);
        let packed = a.buf.new_label();
        a.jcc(Cc::Ne, packed);
        a.mov32_rr(SCR2, SCR2);
        global::small_record(a, SCR2, SCR1, plan.shape, miss);
        a.mov_rm32(SCR0, R_ROOTS, self.parent);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
        a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
        let local = e
            .local_visit
            .filter(|_| std::env::var_os("IBEX_JIT_NO_PRIVATE_DESCENT").is_none());
        let child = local.map(|_| a.buf.new_label());
        plan.payload_or(a, miss, child.unwrap_or(miss));
        a.buf.bind(packed);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        p.check_entry(a, miss, 1);
        a.lea(SCR0, R_ROOTS, i32::from(plan.roots) * 16);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        terminal::frame_space(a, p, 1, plan.regs, miss);
        // The child's increment remains private until its normal
        // primitive return or constructor continuation commits.
        a.movq_gpr_xmm(SCR0, F_SCR1);
        a.sar_imm(SCR0, 32);
        a.mov_ri32(SCR1, 8);
        a.add32_rr(SCR0, SCR1);
        a.jcc(Cc::O, miss);
        a.shl_imm(SCR0, 32);
        a.or_rr(SCR0, Gpr::Rdi);
        a.movq_xmm_gpr(F_SCR1, SCR0);
        e.load_gp(SCR0, self.item);
        let a = &mut X64Asm::new(&mut e.buf);
        check_tag(a, VAL_PTAG_STRING);
        a.jcc(Cc::E, primitive);
        if let Some((branch, entries)) = child.zip(local) {
            a.jmp(resume);
            a.buf.bind(branch);
            self.descend(e, p, entries.public, entries.child, restore, hit);
        }
        e.buf.bind(resume);
    }

    // @ref LLP 0032.002#2.4 — the first nonterminal child inherits the
    // parent's checked global storage. Its regular frame is fully visible.
    fn descend(
        &self,
        e: &mut X64Emitter<'_>,
        p: Method,
        public: Label,
        target: Label,
        miss: Label,
        hit: Label,
    ) {
        use crate::arch::x86_64_method::{continuation, fill_unused};
        use Gpr::{R8, Rbp};
        #[cfg(test)]
        EMITTED_PRIVATE_DESCENT.set(true);
        let Call {
            dst_bc_reg,
            post_pc,
            ..
        } = e.hir.inst(self.call).op
        else {
            unreachable!()
        };
        // The global backing stays in RDI. A replacement entry must see
        // the ordinary ABI and the captured closure, even for this same ID.
        let mut a = X64Asm::new(&mut e.buf);
        p.prepare(&mut a, miss, None);
        a.lea_rip_label(SCR0, public);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
        // R8 is allocatable in the parent. Preserve the post-call live
        // set before loading the rooted object into the private argument.
        let mask = e.lir.caller_mask(self.call);
        e.emit_save_caller_regs(mask.0, mask.1);
        e.load_gp(R8, self.item);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_mr64(SCR2, FP_OFF_REGS as i32, SCR3);
        a.mov_mr64(SCR3, 0, R8);
        fill_unused(&mut a, 1, p.regs, SCR0);
        a.mov_rm64(SCR0, Rbp, OFF_TMP_OUT);
        a.mov_mr64(SCR2, FP_OFF_CLOSURE as i32, SCR0);
        a.mov_rm64(SCR0, Rbp, OFF_TMP_OUT - 8);
        a.mov_mr64(SCR2, FP_OFF_THIS_VAL as i32, SCR0);
        a.mov_rm64(SCR0, Rbp, OFF_FM_PTR);
        continuation(&mut a, R_FP, post_pc);
        p.identity(&mut a, dst_bc_reg, 1);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_mr64(R_VM, VM_OFF_FP as i32, SCR2);
        X64Emitter::enter_depth(&mut a);
        a.call_private(target);
        a.dec_m32(R_VM, VM_OFF_JIT_DEPTH as i32);
        // The normal call continuation handles exceptions and pauses.
        // On a budget pause it must still see the active child frame.
        e.restore_direct_caller(mask);
        X64Asm::new(&mut e.buf).jmp(hit);
    }
}
