//! @ref LLP 0032.002#2.4 — retain a first binding when the next comparison fails.
use super::*;

// Prove that a successful child advances both cursors along the same
// links used to enter the loop. The only other effect must be its tick.
pub(in super::super) fn advances(
    h: &HirFunction,
    step: &HirBlock,
    header: usize,
    cursor: [(u32, u16); 2],
    next: [u16; 2],
) -> bool {
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &step.term
    else {
        return false;
    };
    if !args.is_empty() || !step.params.is_empty() {
        return false;
    }
    let tick = &h.blocks[target.0 as usize];
    let Terminator::Jump {
        target,
        args,
        is_backedge: true,
    } = &tick.term
    else {
        return false;
    };
    let mut fuel = live(h, tick);
    if target.0 as usize != header
        || !tick.params.is_empty()
        || !matches!(fuel.next().map(|i| &i.op), Some(FuelCheck { .. }))
        || fuel.next().is_some()
        || args.len() != 2
    {
        return false;
    }
    let mut it = live(h, step);
    for i in 0..2 {
        let (Some(g), Some(r)) = (it.next(), it.next()) else {
            return false;
        };
        if !matches!(g.op,GuardObjShape{val,shape_id,min_inline_cap,..}
            if val == h.blocks[header].params[i] && shape_id == cursor[i].0 && next[i] < min_inline_cap)
            || !matches!(r.op,LoadObjSlot{obj,slot} if obj == g.val && slot == next[i] && args[i] == r.val)
        {
            return false;
        }
    }
    it.next().is_none()
}

// Each cursor must hold both the key and the link to the next item.
// The normal first-child probe checked only enough space for the key.
pub(super) fn cursor(a: &mut X64Asm<'_>, c: &Child, i: usize, reg: Gpr, restore: Label) {
    let (shape, key) = c.cursor[i];
    let next = c.next[i];
    a.mov_rm32_sib(
        reg,
        R_CAGE,
        reg,
        1,
        OBJ_OFF_SLOTS as i32 + 4 * i32::from(next),
    );
    a.test32_ri(reg, SV_TAG_MASK);
    a.jcc(Cc::Ne, restore);
    a.test32_rr(reg, reg);
    a.jcc(Cc::E, restore);
    Child::check_cell(a, reg, shape, next.max(key) + 1, Some(SCR1), restore);
}

impl Plan {
    pub(in super::super) fn bind_then_fail(
        &self,
        e: &mut X64Emitter<'_>,
        pred: &Predicate,
        right: ValId,
        restore: Label,
        done: Label,
    ) {
        // The outer probe left the first right value in SCR3 and the
        // parents' common prototype in SCR2. Only a string can bind here.
        let mut a = X64Asm::new(&mut e.buf);
        let c = &pred.child;
        Self::stage_first(&mut a, c, restore);
        e.load_gp(SCR3, right);
        let mut a = X64Asm::new(&mut e.buf);
        Self::check_second(&mut a, pred, restore, restore, None);
        c.method.prepare(&mut a, restore, None);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, i32::from(pred.roots) * 16);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, restore);
        let callee = c.callee.1;
        self.guard_inputs(&mut a, callee, restore);
        // Publishing changes only the null head. The recursive closure
        // and constructor must still be identical for the second call.
        a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT);
        a.cmp_rm_sib(false, SCR1, R_CAGE, Gpr::Rdi, slot(callee));
        a.jcc(Cc::Ne, restore);
        a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, slot(self.list), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, restore);
        e.load_gp(SCR0, right);
        let mut a = X64Asm::new(&mut e.buf);
        let miss = InstanceSite::emit(
            &[self.instance],
            &mut a,
            self.instance.result,
            restore,
            restore,
        )
        .unwrap();
        remembered(&mut a, restore);
        a.movq_xmm_gpr(F_SCR1, Gpr::Rdi);
        self.commit(&mut a, c.method, Binding::BeforeMismatch, restore);
        a.jmp(done);
        a.buf.bind(miss);
    }

    fn stage_first(a: &mut X64Asm<'_>, c: &Child, restore: Label) {
        a.mov32_rr(SCR1, SCR3);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, restore);
        a.mov32_rr(SCR0, SCR0);
        cursor(a, c, 0, SCR0, restore);
        let key = OBJ_OFF_SLOTS as i32 + 4 * i32::from(c.cursor[0].1);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, key);
        // Keep only packed objects and strings, as in the direct constructor.
        const {
            assert!(SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
        }
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, restore);
        a.test32_ri(SCR1, SV_TAG_MASK & !SV_TAG_STRING);
        a.jcc(Cc::Ne, restore);
        a.shl_imm(SCR1, 32);
        a.or_rr(SCR1, SCR3);
        a.movq_xmm_gpr(F_SCR0, SCR1);
    }

    fn check_second(
        a: &mut X64Asm<'_>,
        pred: &Predicate,
        restore: Label,
        primitive: Label,
        nested: Option<Label>,
    ) {
        let c = &pred.child;
        a.mov32_rr(SCR3, SCR3);
        cursor(a, c, 1, SCR3, restore);
        let probe = |primitive| {
            Some(CallerProbe {
                zero_checked: false,
                published: None,
                temp: SCR1,
                primitive,
            })
        };
        c.child_key(a, 1, &pred.fields[1], SCR3, restore, probe(primitive));
        let primitive_left = (pred.primitive_false
            && std::env::var_os("IBEX_JIT_NO_BIND_NEXT").is_none())
        .then(|| a.buf.new_label());
        // Only the first fresh binding can use this scratch register.
        // A repeated binding still needs its checked overflow vector.
        if nested.is_some() {
            a.movq_xmm_gpr(F_SCR1, SCR0);
        }
        c.child_key(
            a,
            0,
            &pred.fields[0],
            SCR0,
            restore,
            probe(primitive_left.unwrap_or(restore)),
        );
        a.cmp32_rr(SCR0, SCR3);
        a.jcc(Cc::E, nested.unwrap_or(restore));
        if let Some(primitive) = primitive_left {
            let mismatch = a.buf.new_label();
            a.jmp(mismatch);
            a.buf.bind(primitive);
            // The right operand already passed its object and prototype guards.
            // A primitive left operand fails the predicate's second instance test.
            a.and32_ri(SCR0, SV_TAG_MASK);
            a.cmp32_ri(SCR0, SV_TAG_SMI as i32);
            a.jcc(Cc::A, restore);
            a.buf.bind(mismatch);
        }
    }

    // @ref LLP 0032.002#2.4 — a prior rejection checked the unchanged
    // recursive closure, instance hook, root capacity and reset slot.
    pub(in super::super) fn bind_after_rejection(
        &self,
        a: &mut X64Asm<'_>,
        pred: &Predicate,
        r: reject::Reject,
        primitive: Label,
        miss: Label,
        walk: bool,
    ) {
        #[cfg(test)]
        EMITTED_BIND_LITERAL.set(true);
        let c = &pred.child;
        let strings = r.strings.unwrap();
        let nested = (!walk
            && self.independent_reset
            && pred.after_two.is_some()
            && strings.hits
            && std::env::var_os("IBEX_JIT_NO_NESTED_REJECT").is_none())
        .then(|| a.buf.new_label());
        if walk {
            Self::fresh_input(a, pred, primitive, miss);
        } else {
            Self::stage_first(a, c, miss);
            a.mov32_rr(SCR3, Gpr::Rdi);
            Self::check_second(a, pred, miss, primitive, nested);
        }
        // Parent entry + five binding calls + the cursor backedge.
        // Object mismatch costs one more call. The primitive path
        // costs six and one lookup backedge. Reserve at least fourteen.
        let ready = a.buf.new_label();
        a.mov_ri32(SCR1, 8);
        a.jmp(ready);
        if let Some(entry) = nested {
            a.buf.bind(entry);
            #[cfg(test)]
            EMITTED_NESTED_REJECT.set(true);
            Self::nested_hit(a, pred, miss);
            strings.nested(a, r, self, c, miss);
            // The extra recursive descent costs one more entry than
            // a direct singleton hit. Keep a spare tick in both cases.
            a.mov_ri32(SCR1, 15);
            a.jmp(ready);
        }
        a.buf.bind(primitive);
        strings.singleton(a, r, self, c, miss, walk);
        a.mov_ri32(SCR1, 14);
        a.buf.bind(ready);
        // Only the charge goes into scratch. A miss still observes the
        // preceding binding and restarts at the advanced caller cursor.
        a.movq_xmm_gpr(F_SCR1, SCR1);
        // @ref LLP 0032.002#2.4 — the first successful binding proved
        // the helpers, entry windows, barrier and constructor. Only
        // fresh writes and the independent reset can intervene.
        let cached = walk.then(|| {
            let yes = a.buf.new_label();
            a.mov_rm32(SCR0, R_ROOTS, 68);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, yes);
            yes
        });
        self.guard_inputs(a, c.callee.1, miss);
        remembered(a, miss);
        a.movq_gpr_xmm(SCR1, F_SCR1);
        a.shl_imm(SCR1, 32);
        a.or_rr(SCR1, Gpr::Rdi);
        a.movq_xmm_gpr(F_SCR1, SCR1);
        self.commit(
            a,
            c.method,
            Binding::AfterRejection {
                shape: self.lookup.1.lookup_shape().unwrap(),
            },
            miss,
        );
        if let Some(yes) = cached {
            let done = a.buf.new_label();
            a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, slot(self.list));
            a.mov_mr32(R_ROOTS, 68, SCR0);
            a.jmp(done);
            a.buf.bind(yes);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 14);
            a.jcc(Cc::Be, miss);
            a.mov_rm32(Gpr::Rdi, R_ROOTS, 28);
            a.shl_imm(SCR1, 32);
            a.or_rr(SCR1, Gpr::Rdi);
            a.movq_xmm_gpr(F_SCR1, SCR1);
            a.mov_rm64_sib(Gpr::Rdi, R_CAGE, SCR0, 1, 0);
            a.mov_rm64_sib(SCR3, R_CAGE, SCR0, 1, 8);
            publish(a, self.list, false, None, miss);
            a.buf.bind(done);
        }
        // The scan needs only the zero-extended storage offset again.
        a.movq_xmm_gpr(F_SCR1, SCR1);
    }

    // @ref LLP 0032.002#2.4 — both second children passed the
    // object, shape, prototype and equal-key checks. Follow their first
    // links only after rechecking the enclosing cursors for both slots.
    fn nested_hit(a: &mut X64Asm<'_>, pred: &Predicate, miss: Label) {
        let c = &pred.child;
        let off = |k: u16| OBJ_OFF_SLOTS as i32 + 4 * i32::from(k);
        a.movq_gpr_xmm(SCR0, F_SCR1);
        a.mov32_rr(SCR3, Gpr::Rdi);
        cursor(a, c, 1, SCR3, miss);
        for (i, reg) in [SCR0, SCR3].into_iter().enumerate() {
            cursor(a, c, i, reg, miss);
            a.mov_rm32_sib(reg, R_CAGE, reg, 1, off(c.cursor[i].1));
            cursor(a, c, i, reg, miss);
            a.mov_rm32_sib(reg, R_CAGE, reg, 1, off(c.cursor[i].1));
        }
        // The staged key must be identical. A string argument
        // differs from the packed object payload and fails both
        // checked primitive instance tests.
        a.movq_gpr_xmm(SCR1, F_SCR0);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::Ne, miss);
        a.sar_imm(SCR1, 32);
        a.test32_ri(SCR1, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(SCR0, SV_TAG_MASK);
        a.cmp32_ri(SCR0, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, i32::from(pred.roots) * 24);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 15);
        a.jcc(Cc::Be, miss);
    }

    // The first list wrapper immediately precedes the fresh result.
    // Every left child is a string or another checked result. A second
    // wrapper exists only if the first link is non-null. Keep the
    // original checks for the right side and both singleton operands.
    fn fresh_input(a: &mut X64Asm<'_>, pred: &Predicate, primitive: Label, miss: Label) {
        #[cfg(test)]
        EMITTED_WALK_BINDINGS.set(true);
        let c = &pred.child;
        a.mov32_rr(SCR1, SCR3);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, miss);
        a.lea(SCR0, SCR0, -32);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32);
        a.shl_imm(SCR1, 32);
        a.or_rr(SCR1, SCR3);
        a.movq_xmm_gpr(F_SCR0, SCR1);
        a.mov32_rr(SCR3, Gpr::Rdi);
        cursor(a, c, 1, SCR3, miss);
        c.child_key(
            a,
            1,
            &pred.fields[1],
            SCR3,
            miss,
            Some(CallerProbe {
                zero_checked: false,
                published: None,
                temp: SCR1,
                primitive,
            }),
        );
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32 + 4);
        a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32);
        let done = a.buf.new_label();
        a.test32_ri(SCR0, SV_TAG_MASK);
        if std::env::var_os("IBEX_JIT_NO_BIND_NEXT").is_some() {
            a.jcc(Cc::Ne, miss);
        } else {
            a.jcc(Cc::Ne, done);
        }
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, OBJ_OFF_SLOTS as i32);
        a.jcc(Cc::E, miss);
        a.buf.bind(done);
    }

    // No guest call, allocation outside publish, or collection intervenes.
    // The first binding proved all frame, root, entry and barrier guards.
    // Take the header and prototype from its freshly published outer pair.
    // Replace the previous head only after checking fuel and nursery room.
    pub(in super::super) fn repeat_binding(
        &self,
        a: &mut X64Asm<'_>,
        pred: &Predicate,
        miss: Label,
        primitive: Label,
        walk: bool,
    ) {
        if walk {
            Self::fresh_input(a, pred, primitive, miss);
        } else {
            Self::stage_first(a, &pred.child, miss);
            a.mov32_rr(SCR3, Gpr::Rdi);
            Self::check_second(a, pred, miss, primitive, None);
        }
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 8);
        a.jcc(Cc::Be, miss);
        a.movq_gpr_xmm(SCR0, F_SCR1);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, slot(self.list));
        a.mov_rm64_sib(Gpr::Rdi, R_CAGE, SCR0, 1, 0);
        a.mov_rm64_sib(SCR3, R_CAGE, SCR0, 1, 8);
        publish(a, self.list, false, Some(8), miss);
    }
}
