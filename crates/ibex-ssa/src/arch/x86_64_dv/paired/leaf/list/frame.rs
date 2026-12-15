//! @ref LLP 0032.002#2.4 — retain a real helper frame across two visitor calls.
use super::*;
use crate::arch::x86_64_method::{continuation, fill_unused};
use Gpr::{R8, R9, R10, Rbp, Rcx, Rdi};

#[derive(Clone, Copy, Debug)]
pub(in super::super) struct Slots {
    ctor: [u8; 2],
    result: [u8; 2],
    link: u8,
    post: [u32; 2],
}

fn offset(r: u8) -> i32 {
    i32::from(r) * 8
}

impl Slots {
    // The short-list proof checks control flow and operands. We also need the
    // complete register maps immediately after either nested visitor returns.
    pub(in super::super) fn select(
        h: &HirFunction,
        [arg, outer, first, link, inner, second]: [&HirInst; 6],
    ) -> Option<Self> {
        if std::env::var_os("IBEX_JIT_NO_LIST_FRAME").is_some() {
            return None;
        }
        let state = |ins: &HirInst| {
            let Call {
                dst_bc_reg,
                post_pc,
                ..
            } = ins.op
            else {
                return None;
            };
            let map = &h.deopts.iter().find(|d| d.bc_pc == post_pc)?.reg_map;
            Some((dst_bc_reg, post_pc, map))
        };
        let (r1, p1, m1) = state(first)?;
        let (r2, p2, m2) = state(second)?;
        let reg = |m: &[(u8, ValId)], val| m.iter().find_map(|&(r, v)| (v == val).then_some(r));
        let c1 = reg(m1, outer.val)?;
        let c2 = reg(m2, inner.val)?;
        let tail = reg(m2, link.val)?;
        if m1.len() != 3
            || m2.len() != 5
            || reg(m1, arg.val)? != 0
            || reg(m1, first.val)? != r1
            || reg(m2, outer.val)? != c1
            || reg(m2, first.val)? != r1
            || reg(m2, second.val)? != r2
        {
            return None;
        }
        Some(Self {
            ctor: [c1, c2],
            result: [r1, r2],
            link: tail,
            post: [p1, p2],
        })
    }

    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        plan: &Plan,
        list: List,
        p: Method,
        input: i32,
        hit: Label,
    ) {
        let Some((t, first, done)) = list.wrappers(e, plan, p) else {
            return;
        };
        let Call {
            dst_bc_reg,
            post_pc,
            ..
        } = e.hir.inst(p.result).op
        else {
            return;
        };
        if p.id >= i32::MAX as u32 / SIZE_FUNC_EXEC_META as u32 {
            return;
        }
        #[cfg(test)]
        EMITTED_LIST_FRAME.set(true);
        let mask = e.lir.caller_mask(p.result);
        let miss = e.buf.new_label();
        let after_first = e.buf.new_label();
        let after_last = e.buf.new_label();
        let returned = e.buf.new_label();
        let targets = (returned, e.local_visit);
        let one = e.buf.new_label();
        let finish = e.buf.new_label();

        Self::reserve(&mut X64Asm::new(&mut e.buf), list, p, plan, miss);
        e.emit_save_caller_regs(mask.0, mask.1);
        let mut a = X64Asm::new(&mut e.buf);
        Self::enter(&mut a, p, input, dst_bc_reg, post_pc);
        self.visit(&mut a, 0, list, p, plan, targets);

        // The first visitor could have replaced the tail, the globals or
        // either record's layout. Only speculate on an ordinary last link.
        a.mov_rm32(SCR2, R10, 0);
        plan.record(&mut a, list.cap, after_first);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(plan.tail));
        a.cmp32_ri(SCR2, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, one);
        a.test32_ri(SCR2, SV_TAG_MASK);
        a.jcc(Cc::Ne, after_first);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, after_first);
        plan.record(&mut a, list.cap, after_first);
        a.cmp32_mi_sib(R_CAGE, SCR2, field(plan.tail), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, after_first);
        a.mov32_rr(Rcx, SCR2);
        child(&mut a, plan.head, after_first);
        a.mov_mr32(Rbp, OFF_TMP_OUT - 16, SCR2);
        list.bindings(&mut a, plan, after_first);
        list.visitor.check_entry(&mut a, after_first, 1);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, after_first);
        a.mov_rr(R8, SCR0);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(Rcx, SCR0);
        a.mov_mr64(R10, offset(self.link), Rcx);
        self.visit(&mut a, 1, list, p, plan, targets);
        // R8 records the byte count through the final guards. A miss there
        // chooses the corresponding post-call map from this count.
        a.mov_ri32(R8, 128);
        // A second visit owes the recursive call on null. Reread its live
        // closure and the saved sibling's link after the child returns.
        a.mov_rm32(SCR2, R10, offset(self.link));
        plan.record(&mut a, list.cap, after_last);
        a.cmp32_mi_sib(R_CAGE, SCR2, field(plan.tail), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, after_last);
        global_slots(
            &mut a,
            plan.global.shape,
            plan.global.cap,
            list.recur_slot.max(plan.global.slot),
            after_last,
        );
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(list.recur_slot));
        a.mov_rm32(SCR1, R9, FP_OFF_CLOSURE as i32);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, after_last);
        p.check_entry(&mut a, after_last, 1);
        a.mov_rm64(SCR0, R10, offset(self.ctor[1]));
        a.cmp_rm64(SCR0, R10, offset(self.ctor[0]));
        a.jcc(Cc::Ne, after_last);
        a.mov_rm64(SCR0, R10, offset(self.result[1]));
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, after_last);
        a.mov32_rr(Rcx, SCR0);
        a.jmp(finish);
        a.buf.bind(one);
        a.mov_ri32(R8, 96);
        global_slots(
            &mut a,
            plan.global.shape,
            plan.global.cap,
            plan.global.slot,
            after_last,
        );
        a.buf.bind(finish);
        // Compare the values saved before each call. Identical closures
        // allow a single live prototype and pair of transition checks.
        a.mov_rm64(SCR0, R10, offset(self.result[0]));
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, after_last);
        a.mov_rm64(SCR0, R_ROOTS, first);
        crate::arch::x86_64_baseline::access::pairs::pack(&mut a, after_last);
        a.mov_mr32(Rbp, OFF_TMP_OUT - 16, SCR0);
        a.mov_rm64(SCR0, R_ROOTS, t.head);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, after_last);
        a.mov_rm64(SCR0, R_ROOTS, t.ctor);
        a.cmp_rm64(SCR0, R10, offset(self.ctor[0]));
        a.jcc(Cc::Ne, after_last);
        a.cmp_rm_sib(false, SCR0, R_CAGE, Rdi, slot(plan.global.slot));
        a.jcc(Cc::Ne, after_last);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 5);
        a.jcc(Cc::Be, after_last);
        plan.guard_constructor(&mut a, after_last);
        // Each construction reserves 64 bytes but publishes only 32.
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea_sib(SCR0, SCR2, R8, 1, 32);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, after_last);
        self.publish(&mut a, t.head, t.param);
        a.xor32_rr(SCR0, SCR0);
        e.restore_direct_caller(mask);
        let mut a = X64Asm::new(&mut e.buf);
        a.jmp(done);
        self.resume(&mut a, after_first, after_last);
        a.buf.bind(returned);
        e.restore_direct_caller(mask);
        let mut a = X64Asm::new(&mut e.buf);
        a.jmp(hit);
        a.buf.set_section(Section::Hot);
        a.buf.bind(miss);
    }

    // The early misses have only changed scratch registers. The standard
    // helper call still owns the evaluated argument, closure and receiver.
    fn reserve(a: &mut X64Asm<'_>, list: List, p: Method, plan: &Plan, miss: Label) {
        // The helper and its first field have passed the two ordinary
        // record guards. SCR2 is that first field with a non-null tail.
        a.mov_mr32(Rbp, OFF_TMP_OUT - 16, SCR2);
        p.prepare(a, miss, None);
        a.lea(SCR0, SCR2, SIZE_CALL_FRAME as i32);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
        a.jcc(Cc::Ae, miss);
        a.lea(
            SCR0,
            SCR3,
            8 * (i32::from(p.regs) + i32::from(list.visitor.regs.max(plan.regs))),
        );
        a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
        a.jcc(Cc::A, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
        a.jcc(Cc::Be, miss);
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, 16 * i32::from(plan.roots));
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        a.mov_mr64(Rbp, OFF_TMP_OUT - 24, SCR3);
        list.bindings(a, plan, miss);
        list.visitor.check_entry(a, miss, 1);
    }

    fn enter(a: &mut X64Asm<'_>, p: Method, input: i32, dst: u8, post_pc: u32) {
        // Keep both guest frames, including the list constructor evaluated
        // before any child code. No raw pointer survives a visitor call.
        a.mov_rm64(SCR3, Rbp, OFF_TMP_OUT - 24);
        a.lea(SCR2, R_FP, SIZE_CALL_FRAME as i32);
        a.mov_mr64(SCR2, FP_OFF_REGS as i32, SCR3);
        a.mov_rm64(R8, R_ROOTS, input);
        a.mov_mr64(SCR3, 0, R8);
        fill_unused(a, 1, p.regs, R8);
        a.mov_rm64(R8, Rbp, OFF_TMP_OUT);
        a.mov_mr64(SCR2, FP_OFF_CLOSURE as i32, R8);
        a.mov_rm64(R8, Rbp, OFF_TMP_OUT - 8);
        a.mov_mr64(SCR2, FP_OFF_THIS_VAL as i32, R8);
        a.mov_rr(R10, SCR3);
        a.mov_rr(R9, SCR2);
        a.mov_rr(R8, SCR0);
        a.mov_rm64(SCR0, Rbp, OFF_FM_PTR);
        continuation(a, R_FP, post_pc);
        p.identity(a, dst, 1);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    }

    // No miss, call or allocation helper is possible after the first write.
    // The two-item path additionally owes one null call and one constructor.
    fn publish(self, a: &mut X64Asm<'_>, head: i32, param: i32) {
        let three = a.buf.new_label();
        a.mov_ri64(SCR1, u64::from(SV_EMPTY_BITS) * 0x100000001);
        a.mov_ri32(R9, SmallValue::NULL.0 as i32);
        a.cmp32_ri(R8, 96);
        a.jcc(Cc::E, three);
        header(a, 0);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 16, Rcx);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 20, R9);
        a.mov32_rr(R9, SCR2);
        a.add_ri32(SCR2, 32);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.buf.bind(three);
        for off in [0, 32, 64] {
            header(a, off);
        }
        a.mov_rm32(SCR1, R10, offset(self.result[0]));
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 16, SCR1);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 20, R9);
        Self::finish(a, head, param, 3);
    }

    // The three headers and the innermost record are complete. Restore
    // the join root before resuming after the outer construction.
    pub(super) fn finish(a: &mut X64Asm<'_>, head: i32, param: i32, ticks: i32) {
        a.mov_rm32(SCR1, Rbp, OFF_TMP_OUT - 16);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 48, SCR1);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 52, SCR2);
        a.mov_rm32(SCR1, R_ROOTS, head);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 80, SCR1);
        a.lea(SCR0, SCR2, 32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 84, SCR0);
        a.lea(SCR1, SCR2, 96);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.mov_mr64(R_ROOTS, param, SCR0);
        a.lea(SCR0, SCR0, 32);
        a.mov_mr64(Rbp, OFF_TMP_OUT, SCR0);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, ticks);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    }

    // @ref LLP 0029#3.2 — only the helper resumes. Its frame contains the
    // entire post-call map, including the return value just stored by visit.
    fn resume(self, a: &mut X64Asm<'_>, after_first: Label, after_last: Label) {
        a.buf.set_section(Section::Far);
        a.buf.bind(after_first);
        a.mov_ri32(SCR2, self.post[0] as i32);
        let resume = a.buf.new_label();
        a.jmp(resume);
        a.buf.bind(after_last);
        a.mov_ri32(SCR2, self.post[1] as i32);
        a.cmp32_ri(R8, 96);
        // Constructor misses after a singleton still resume after visit one.
        a.mov_ri32(SCR0, self.post[0] as i32);
        a.cmov32(Cc::E, SCR2, SCR0);
        a.buf.bind(resume);
        a.mov_mr64(R_VM, VM_OFF_FP as i32, R9);
        a.mov_rr(Rdi, R_VM);
        a.mov_rr(SCR3, R9);
        a.mov_ri32(Rcx, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP as i32);
        a.lea(R8, Rbp, OFF_TMP_OUT);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
        a.mov_rm64(SCR1, SCR1, JitHelperId::DeoptWithReason as i32 * 8);
        a.call_r(SCR1);
    }

    fn visit(
        &self,
        a: &mut X64Asm<'_>,
        n: usize,
        list: List,
        p: Method,
        plan: &Plan,
        (returned, local): (Label, Option<Entries>),
    ) {
        // R9/R10 name the helper and its initialized window. R8 is the
        // live visitor closure and RDI the global overflow backing.
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.mov_rm32_sib(SCR2, R_CAGE, Rdi, 1, slot(plan.global.slot));
        a.or_rr(SCR2, SCR0);
        a.mov_mr64(R10, offset(self.ctor[n]), SCR2);
        a.lea(SCR2, R9, SIZE_CALL_FRAME as i32);
        a.lea(SCR3, R10, 8 * i32::from(p.regs));
        a.mov_mr64(SCR2, FP_OFF_REGS as i32, SCR3);
        a.or_rr(R8, SCR0);
        a.mov_mr64(SCR2, FP_OFF_CLOSURE as i32, R8);
        a.mov_rm32(R8, Rbp, OFF_TMP_OUT - 16);
        a.or_rr(R8, SCR0);
        a.mov_mr64(SCR3, 0, R8);
        fill_unused(a, 1, list.visitor.regs, SCR0);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        a.mov_mr64(SCR2, FP_OFF_THIS_VAL as i32, SCR0);
        a.mov_rm64(SCR0, R_VM, VM_OFF_FUNCS as i32);
        a.add_ri32(SCR0, p.id as i32 * SIZE_FUNC_EXEC_META as i32);
        continuation(a, R9, self.post[n]);
        list.visitor.identity(a, self.result[n], 1);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_mr64(R_VM, VM_OFF_FP as i32, SCR2);
        // check_entry loaded the live entry into SCR1. Only a call to
        // this exact body can inherit its pinned registers and global proof.
        if let Some(Entries { public, child, last, replay, traversal }) = local {
            #[cfg(test)]
            EMITTED_LOCAL_VISIT.set(true);
            let other = a.buf.new_label();
            let done = a.buf.new_label();
            a.lea_rip_label(SCR0, public);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, other);
            X64Emitter::enter_depth(a);
            if let Some(reset) = replay.filter(|_| n == 0) {
                super::super::replay::emit(a, plan, reset, traversal.unwrap_or(child));
            } else {
                a.call_private(if n == 1 { last } else { child });
            }
            a.dec_m32(R_VM, VM_OFF_JIT_DEPTH as i32);
            a.jmp(done);
            a.buf.bind(other);
            X64Emitter::invoke_direct(a, false);
            a.buf.bind(done);
        } else {
            X64Emitter::invoke_direct(a, false);
        }
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, returned);
        a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
        a.lea(R9, R_FP, SIZE_CALL_FRAME as i32);
        a.mov_rm64(R10, R9, FP_OFF_REGS as i32);
        a.mov_rm64(SCR0, Rbp, OFF_TMP_OUT);
        a.mov_mr64(R10, offset(self.result[n]), SCR0);
    }
}

impl List {
    fn bindings(self, a: &mut X64Asm<'_>, plan: &Plan, miss: Label) {
        global_slots(
            a,
            plan.global.shape,
            plan.global.cap,
            self.visit_slot.max(plan.global.slot),
            miss,
        );
        for k in [plan.global.slot, self.visit_slot] {
            a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(k));
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
        }
        self.visitor.closure(a, miss);
    }
}

pub(super) fn header(a: &mut X64Asm<'_>, off: i32) {
    a.mov_mr64_sib(R_CAGE, SCR2, 1, off, Rdi);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 8, SCR3);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 24, SCR1);
}
