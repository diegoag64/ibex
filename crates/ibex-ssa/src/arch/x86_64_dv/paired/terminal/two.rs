//! @ref LLP 0032.002#2.4 — successive bindings with proven lookup misses.
use super::*;

pub(in super::super) struct Nested {
    plan: Plan,
    shape: u32,
    parents: [Gpr; 2],
    homes: [i32; 4],
    step: usize,
}

pub(in super::super) fn select_nested(
    h: &HirFunction,
    lir: &LirFunction,
    init: &HirBlock,
    child: &Child,
    parents: [Gpr; 2],
) -> Option<Nested> {
    if !child.advances
        || !child.callee.0
        || child.method.shape != 0
        || parents[0] == parents[1]
        || std::env::var_os("IBEX_JIT_NO_BIND_TWO").is_some()
    {
        return None;
    }
    let plan = select(h, lir)?;
    let shape = plan.lookup.1.lookup_shape()?;
    // Child::select proved the non-null edges. Here also prove that
    // exhausting both child cursors returns true without other effects.
    let Terminator::Jump { target, .. } = init.term else {
        return None;
    };
    let bi = target.0 as usize;
    let [x, y] = h.blocks[bi].params[..] else {
        return None;
    };
    let mut tail = live(h, init).rev();
    let right_null = tail.next()?.val;
    let left_null = tail.next()?.val;
    let state = [x, y, right_null, left_null];
    let head = Branch::forward(&h.blocks[bi])?;
    let end = &h.blocks[head.no];
    let mut it = live(h, end);
    let cmp = it.next()?;
    if !end.params.is_empty()
        || it.next().is_some()
        || !matches!(cmp.op, TaggedStrictEq { a, b } if a == y && b == left_null)
        || !matches!(end.term, Terminator::Return(v) if v == cmp.val)
    {
        return None;
    }
    let body = Branch::select(&h.blocks[head.yes])?.yes;
    let step = Branch::select(&h.blocks[body])?.no;
    if lir.block_live_in[step].iter().any(|v| !state.contains(v)) {
        return None;
    }
    let mut homes = [0; 4];
    for (home, val) in homes.iter_mut().zip(state) {
        let Loc::RootSlot(slot) = lir.val_loc[val.0 as usize] else {
            return None;
        };
        *home = i32::from(slot) * 8;
    }
    Some(Nested {
        plan,
        shape,
        homes,
        step,
        parents,
    })
}

impl Nested {
    pub(in super::super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        labels: &[Label],
        child: &Child,
        roots: u16,
        miss: Label,
    ) {
        #[cfg(test)]
        EMITTED_BIND_TWO.set(true);
        let longer = std::env::var_os("IBEX_JIT_NO_BIND_LONG")
            .is_none()
            .then(|| a.buf.new_label());
        collect(a, child, miss, longer, |a, reg, i| {
            a.mov32_rr(reg, self.parents[i])
        });
        self.finish(a, labels, child, roots, miss, false);
        if let Some(longer) = longer {
            a.buf.bind(longer);
            extend(
                a,
                child,
                |a, reg, i| a.mov32_rr(reg, self.parents[i]),
                false,
                miss,
            );
            self.finish(a, labels, child, roots, miss, true);
        }
    }

    fn finish(
        &self,
        a: &mut X64Asm<'_>,
        labels: &[Label],
        child: &Child,
        roots: u16,
        miss: Label,
        longer: bool,
    ) {
        let Nested {
            ref plan,
            shape,
            homes,
            step,
            parents,
        } = *self;
        // The parent test already checked both cursor paths, child
        // prototypes, capacities and equal object keys without a safepoint.
        let link = |i: usize| OBJ_OFF_SLOTS as i32 + 4 * i32::from(child.next[i]);

        let callee = child.callee.1;
        plan.guard_inputs(a, callee, miss);
        a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, slot(plan.list), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        remembered(a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(callee));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        child.method.closure(a, miss);
        child.method.check_entry(a, miss, 1);
        a.lea(SCR0, R_ROOTS, i32::from(roots) * 24);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);

        // Both cases pay the child entry and five entries per binding.
        // Add two or five advances and one or ten lookup backedges.
        // Resume at the ordinary parent advance, which pays its own tick.
        let binding = if longer {
            Binding::Longer { shape }
        } else {
            Binding::Two { shape }
        };
        plan.commit(a, child.method, binding, miss);
        a.mov_ri64(SCR0, VAL_ETAG_NULL);
        for home in &homes[2..] {
            a.mov_mr64(R_ROOTS, *home, SCR0);
        }
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        for (i, parent) in parents.into_iter().enumerate() {
            a.mov32_rr(SCR0, parent);
            for _ in 0..if longer { 3 } else { 1 } {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, link(i));
            }
            a.or_rr(SCR0, SCR1);
            a.mov_mr64(R_ROOTS, homes[i], SCR0);
        }
        a.jmp(labels[step]);
    }
}

// Both first children are checked records with equal object keys.
// Keep the two pairs private until all subsequent operations are proven.
fn collect(
    a: &mut X64Asm<'_>,
    child: &Child,
    miss: Label,
    longer: Option<Label>,
    load: impl Fn(&mut X64Asm<'_>, Gpr, usize),
) {
    let link = |i: usize| OBJ_OFF_SLOTS as i32 + 4 * i32::from(child.next[i]);
    let field = |i: usize| OBJ_OFF_SLOTS as i32 + 4 * i32::from(child.cursor[i].1);
    for (i, reg) in [SCR0, SCR3].into_iter().enumerate() {
        load(a, reg, i);
        a.mov_rm32_sib(reg, R_CAGE, reg, 1, link(i));
        a.mov_rm32_sib(reg, R_CAGE, reg, 1, field(i));
    }
    // Preserve both parent registers for the original comparison on a miss.
    for saved in [F_SCR0, F_SCR1] {
        stage(a, child, miss);
        a.movq_xmm_gpr(saved, SCR1);
    }
    for (i, reg) in [SCR0, SCR3].into_iter().enumerate() {
        a.cmp32_mi_sib(R_CAGE, reg, link(i), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, if i == 0 { longer.unwrap_or(miss) } else { miss });
    }
    a.movq_gpr_xmm(SCR0, F_SCR0);
    for reg in [SCR0, SCR2] {
        a.and32_ri(reg, !SV_TAG_MASK);
        a.jcc(Cc::E, miss);
    }
    compare_strings(a, miss, None);
}

fn stage(a: &mut X64Asm<'_>, child: &Child, miss: Label) {
    let field = |i: usize| OBJ_OFF_SLOTS as i32 + 4 * i32::from(child.cursor[i].1);
    advance::cursor(a, child, 1, SCR3, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR3, 1, field(1));
    a.mov32_rr(SCR1, SCR2);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, miss);
    advance::cursor(a, child, 0, SCR0, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, field(0));
    const {
        assert!(SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
    }
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.test32_ri(SCR1, SV_TAG_MASK & !SV_TAG_STRING);
    a.jcc(Cc::Ne, miss);
    a.shl_imm(SCR1, 32);
    a.or_rr(SCR1, SCR2);
}

// @ref LLP 0032.002#2.4 — stage a third child and two further parent
// bindings privately. No calls or collection can observe argument scratch.
const fn temp(i: i32) -> i32 {
    OFF_TMP_OUT - 16 - i * 8
}

fn extend(
    a: &mut X64Asm<'_>,
    child: &Child,
    load: impl Fn(&mut X64Asm<'_>, Gpr, usize),
    complete: bool,
    miss: Label,
) {
    let link = |i: usize| OBJ_OFF_SLOTS as i32 + 4 * i32::from(child.next[i]);
    stage(a, child, miss);
    a.mov_mr64(Gpr::Rbp, temp(2), SCR1);
    for (i, reg) in [SCR0, SCR3].into_iter().enumerate() {
        a.cmp32_mi_sib(R_CAGE, reg, link(i), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        // The parent test already checked this first link. Check the
        // capacity for both fields before following it any further.
        load(a, reg, i);
        advance::cursor(a, child, i, reg, miss);
    }
    for i in 3..5 {
        stage(a, child, miss);
        a.mov_mr64(Gpr::Rbp, temp(i), SCR1);
    }
    if complete {
        for (i, reg) in [SCR0, SCR3].into_iter().enumerate() {
            a.cmp32_mi_sib(R_CAGE, reg, link(i), SmallValue::NULL.0 as i32);
            a.jcc(Cc::Ne, miss);
        }
    }
    for (i, saved) in [F_SCR0, F_SCR1].into_iter().enumerate() {
        a.movq_gpr_xmm(SCR0, saved);
        a.mov_mr64(Gpr::Rbp, temp(i as i32), SCR0);
    }
    // Every earlier string offset survived its own nonzero check.
    // Prove all ten inequalities before starting any allocation.
    for i in 0..5 {
        a.mov_rm32(SCR0, Gpr::Rbp, temp(i));
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.jcc(Cc::E, miss);
        for j in 0..i {
            a.mov_rm32(SCR2, Gpr::Rbp, temp(j));
            a.and32_ri(SCR2, !SV_TAG_MASK);
            compare_strings(a, miss, None);
        }
    }
}

pub(super) fn publish(
    a: &mut X64Asm<'_>,
    list: u16,
    shape: u32,
    ticks: Option<i32>,
    longer: bool,
    miss: Label,
) {
    // The second lookup visits the first two fresh records. Their live
    // constructor must install the exact shape used by that lookup.
    a.mov_rr(SCR1, Gpr::Rdi);
    a.sar_imm(SCR1, 32);
    a.cmp32_ri(SCR1, shape as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    let bytes = if longer { 320 } else { 128 };
    a.lea(SCR0, SCR2, bytes + 32);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    for off in (0..bytes).step_by(32) {
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off, Gpr::Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 8, SCR3);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 24, SCR0);
    }
    a.mov_ri32(SCR1, SmallValue::NULL.0 as i32);
    for off in (0..bytes).step_by(64) {
        if longer {
            a.mov_rm64(SCR0, Gpr::Rbp, temp(off / 64));
        } else {
            a.movq_gpr_xmm(SCR0, if off == 0 { F_SCR0 } else { F_SCR1 });
        }
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 16, SCR0);
        a.lea(SCR0, SCR2, off);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, off + 48, SCR0);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, off + 52, SCR1);
        a.lea(SCR1, SCR2, off + 32);
    }
    a.lea(SCR0, SCR2, bytes);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
    a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(list), SCR1);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    if let Some(ticks) = ticks {
        a.sub_ri32(SCR0, ticks);
    } else {
        a.mov_rm32(SCR1, Gpr::Rbp, CHARGE);
        a.sub32_rr(SCR0, SCR1);
    }
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
}

// @ref LLP 0032.002#2.4 — compose the two-bind and lookup-hit proofs in a direct caller.
#[derive(Clone, Copy, Debug)]
pub(in super::super) struct AfterTwo {
    callback: reject::Reject,
    shape: u32,
}

// The direct call has two arguments. Keep the charge in the unused third
// argument slot, separate from the evaluated operands used for recovery.
const CHARGE: i32 = OFF_TMP_OUT - 32;

impl AfterTwo {
    pub(in super::super) fn select(
        h: &HirFunction,
        lir: &LirFunction,
        init: &HirBlock,
        child: &Child,
        fields: [Field; 2],
    ) -> Option<Self> {
        let callback = lir.lookup_reject?;
        // A fresh binding stores its payload in slot one.
        if callback.field != 1 || std::env::var_os("IBEX_JIT_NO_BIND_REJECT").is_some() {
            return None;
        }
        let nested = select_nested(h, lir, init, child, fields.map(|f| f.dst))?;
        Some(Self {
            callback,
            shape: nested.shape,
        })
    }

    pub(in super::super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        pred: &Predicate,
        plan: &Plan,
        scan: &repeat::Scan,
        reset: bool,
        miss: Label,
    ) {
        #[cfg(test)]
        EMITTED_BIND_REJECT.set(true);
        let left = scan.left;
        let c = &pred.child;
        let load = |a: &mut X64Asm<'_>, reg, i: usize| {
            if i == 0 {
                a.mov_rm32(reg, R_ROOTS, left);
            } else {
                a.mov32_rr(reg, Gpr::Rdi);
            }
        };
        let long = scan.completion().map(|target| (a.buf.new_label(), target));
        collect(a, c, miss, long.map(|(entry, _)| entry), load);
        if let Some((entry, target)) = long {
            #[cfg(test)]
            EMITTED_SCAN_SUCCESS.set(true);
            let short = a.buf.new_label();
            a.jmp(short);
            a.buf.bind(entry);
            // @ref LLP 0032.002#2.4 — the projected scan proved the
            // independent reset, live target, instance hook and entry.
            // Staging may overwrite its private scratch. Either exit
            // leaves the scan at the current rooted cursor.
            extend(a, c, load, true, miss);
            a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
            a.lea(SCR0, SCR0, i32::from(pred.roots) * 24);
            a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
            a.jcc(Cc::A, miss);
            plan.guard_inputs(a, c.callee.1, miss);
            remembered(a, miss);
            // The caller pays the parent entry and final advance in
            // addition to the 41 ticks of the nested continuation.
            plan.commit(a, c.method, Binding::Complete { shape: self.shape }, miss);
            a.finish_binding();
            a.jmp(target);
            a.buf.bind(short);
        }

        // Following both outer links requires capacity for the next field
        // even in the first cursor. The child probe checked just its key.
        for (i, reg) in [(1, SCR0), (0, SCR3)] {
            load(a, reg, i);
            for _ in 0..2 {
                advance::cursor(a, c, i, reg, miss);
            }
            a.mov_rm32_sib(
                reg,
                R_CAGE,
                reg,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(c.cursor[i].1),
            );
        }
        a.test32_ri(SCR3, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::E, miss);
        a.cmp8_mi_sib(R_CAGE, SCR3, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR2, R_ROOTS, left);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_PROTO as i32);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR3, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);

        let charged = a.buf.new_label();
        if std::env::var_os("IBEX_JIT_NO_BIND_NEXT").is_none() {
            let lookup = a.buf.new_label();
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, lookup);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            for (reg, f) in [SCR3, SCR0].into_iter().zip(pred.fields) {
                Child::check_cell(a, reg, f.shape, f.cap, Some(SCR1), miss);
            }
            a.cmp_rm_sib(false, SCR2, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
            a.jcc(Cc::Ne, miss);
            for (reg, f) in [SCR3, SCR0].into_iter().zip(pred.fields) {
                a.mov_rm32_sib(
                    reg,
                    R_CAGE,
                    reg,
                    1,
                    OBJ_OFF_SLOTS as i32 + 4 * i32::from(f.slot),
                );
                a.test32_ri(reg, SV_TAG_MASK);
                a.jcc(Cc::Ne, miss);
            }
            a.cmp32_rr(SCR3, SCR0);
            a.jcc(Cc::E, miss);
            // The parent and its advance, fourteen for the child, then
            // one recursive call whose own object keys differ.
            a.mov_ri32(SCR2, 17);
            a.jmp(charged);
            a.buf.bind(lookup);
        }
        // Both keys are packed strings already proven distinct. Identity
        // with either one proves the hit and its exact position. A string
        // payload makes the callback's second instance test fail.
        let found = a.buf.new_label();
        a.movq_gpr_xmm(SCR1, F_SCR1);
        // 14 for the child, one parent entry and advance, one more
        // recursive call, lookup, callback and one or two backedges.
        a.mov_ri32(SCR2, 20);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::E, found);
        a.movq_gpr_xmm(SCR1, F_SCR0);
        a.mov_ri32(SCR2, 21);
        a.cmp32_rr(SCR1, SCR0);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(found);
        a.sar_imm(SCR1, 32);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(charged);
        a.mov_mr32(Gpr::Rbp, CHARGE, SCR2);

        // The prior rejection checked the recursive closure, entry,
        // constructor and hook. No call, mutation or GC has intervened.
        // Reserve a third recursive frame and check the new helpers.
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, i32::from(pred.roots) * 24);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        let r = self.callback;
        plan.guard_inputs(a, r.target.max(c.callee.1), miss);
        // The caller clears the same slot immediately before the predicate.
        // Leave the prior head visible until the two fresh bindings commit.
        if !reset {
            a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, slot(plan.list), SmallValue::NULL.0 as i32);
            a.jcc(Cc::Ne, miss);
        }
        remembered(a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(r.target));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        guard_known_closure(a, r.id, miss);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
        if std::env::var_os("IBEX_JIT_NO_PAIR_RESUME").is_none() {
            r.check_entry(a, miss);
        } else {
            a.mov_rm64(SCR0, SCR1, r.id as i32 * 8);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
        }
        plan.commit(
            a,
            c.method,
            Binding::AfterTwo {
                shape: self.shape,
                callback_regs: r.regs,
            },
            miss,
        );
    }
}
