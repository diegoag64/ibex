//! @ref LLP 0032.002#2.4 — advance a caller's cursor across repeated rejections.
use super::*;
pub(super) mod row;

pub(super) struct Scan {
    pub(super) reset: (u16, u16),
    global: (u32, u16),
    walk_binding: bool,
    projected: bool,
    zero_checked: bool,
    forward: bool,
    cursor: i32,
    pub(super) left: i32,
    advance: Field,
    path: Vec<Field>,
    retry: Label,
    pub(super) end: Option<Label>,
    success: Option<Label>,
}

impl Scan {
    pub(super) fn completion(&self) -> Option<Label> {
        self.success.filter(|_| self.projected)
    }
}

pub(super) fn select(e: &X64Emitter<'_>, result: ValId, left: ValId, right: ValId) -> Option<Scan> {
    let h = e.hir;
    let lir = e.lir;
    let body = h
        .blocks
        .iter()
        .find(|b| b.insts.contains(&h.inst(result).id))?;
    let branch = Branch::select(body)?;
    let advance = &h.blocks[branch.yes];
    let Terminator::Jump {
        target,
        args,
        is_backedge: true,
    } = &advance.term
    else {
        return None;
    };
    let head = &h.blocks[target.0 as usize];
    let [cursor] = head.params[..] else {
        return None;
    };
    let Loc::RootSlot(cursor_home) = lir.val_loc[cursor.0 as usize] else {
        return None;
    };
    let Loc::RootSlot(left_home) = lir.val_loc[left.0 as usize] else {
        return None;
    };
    if h.has_exc_handlers
        || !advance.params.is_empty()
        || cursor_home == left_home
        || !lir.block_live_in[target.0 as usize].contains(&left)
    {
        return None;
    }
    let mut step = live(h, advance);
    let next = Field::select(h, lir, cursor, step.next()?, step.next()?)?;
    if next.cap > 4
        || args.as_slice() != [next.value]
        || !matches!(step.next()?.op, FuelCheck { target_pc, .. } if target_pc == head.bc_pc)
        || step.next().is_some()
    {
        return None;
    }
    let TaggedStrictNeq { a, b } = live(h, head).next()?.op else {
        return None;
    };
    if a != cursor
        || !matches!(h.inst(b).op, ConstTagged(VAL_ETAG_NULL))
        || nonnull(h, head, cursor, b)? != body.id.0 as usize
    {
        return None;
    }
    // Only private reads and a null store may precede the tested call.
    // After a binding the old head is observable until these reads finish.
    let mut reads = live(h, body);
    let mut path = Vec::new();
    let mut val = cursor;
    while val != right && path.len() < 4 {
        let f = Field::select(h, lir, val, reads.next()?, reads.next()?)?;
        if f.cap > 4 {
            return None;
        }
        val = f.value;
        path.push(f);
    }
    let guard = reads.next()?;
    let GuardObjShape {
        val: global,
        shape_id,
        min_inline_cap,
        ..
    } = guard.op
    else {
        return None;
    };
    let StoreObjOverflowSlot {
        obj,
        val: zero,
        ov_slot: to,
        ..
    } = reads.next()?.op
    else {
        return None;
    };
    let read = reads.next()?;
    let LoadObjOverflowSlot {
        obj: source,
        ov_slot: from,
        ..
    } = read.op
    else {
        return None;
    };
    let call = reads.next()?;
    let Call { callee, .. } = call.op else {
        return None;
    };
    let compare = reads.next()?;
    if val != right
        || path.is_empty()
        || !matches!(h.inst(global).op, LoadGlobal)
        || !matches!(h.inst(zero).op, ConstTagged(VAL_ETAG_NULL))
        || obj != guard.val
        || source != obj
        || to == from
        || read.val != callee
        || call.val != result
        || compare.val != branch.cond
        || !matches!(compare.op, TaggedStrictEq { a, b } if a == result && matches!(h.inst(b).op, ConstTagged(VAL_ETAG_FALSE)))
        || reads.next().is_some()
    {
        return None;
    }
    // A later rejection can still take the original advance edge.
    // None of the omitted definitions may survive to its recovery maps.
    let dead = |edge: usize| {
        !lir.block_live_in[edge]
            .iter()
            .any(|&v| live(h, body).chain(live(h, head)).any(|i| i.val == v))
    };
    if !dead(branch.yes) {
        return None;
    }
    // The header has just the strict null test. Its false successor
    // must not need the skipped comparison, even for deoptimization.
    let end = Branch::forward(head)
        .filter(|b| !lir.block_live_in[b.no].contains(&b.cond))
        .filter(|_| std::env::var_os("IBEX_JIT_NO_PAIR_RESUME").is_none())
        .filter(|_| std::env::var_os("IBEX_JIT_NO_SCAN_END").is_none())
        .map(|b| e.bb_labels[b.no]);
    // @ref LLP 0032.002#2.4 — a true result takes the other edge of
    // the strict false test. Its recovery state must also be complete.
    let success = (dead(branch.no)
        && std::env::var_os("IBEX_JIT_NO_SCAN_SUCCESS").is_none()
        && std::env::var_os("IBEX_JIT_NO_BIND_LONG").is_none())
    .then_some(e.bb_labels[branch.no]);
    Some(Scan {
        success,
        end,
        reset: (to, from),
        global: (shape_id, min_inline_cap),
        walk_binding: false,
        projected: false,
        zero_checked: false,
        forward: false,
        cursor: i32::from(cursor_home) * 8,
        left: i32::from(left_home) * 8,
        path,
        advance: next,
        retry: e.bb_labels[target.0 as usize],
    })
}

// Only while there is no intervening call or collection. The third
// argument slot is already occupied by the charge after two bindings.
const LINK: i32 = OFF_TMP_OUT - 16;
const KEY: i32 = OFF_TMP_OUT - 24;
const BACKING: i32 = OFF_TMP_OUT - 40;

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.4 — before reading the cursor chain, prove
    // the same left key, constructor and resource bounds as a rejection.
    pub(in crate::arch) fn enter_scan(&mut self, bi: usize) -> Option<ValId> {
        let projected = self.projected_entry(bi, None);
        // Only a proved rejection can keep a private recording. Poison
        // it before any fallback, including a declined projected scan.
        if self.buf.replay_scan == Some(bi) {
            X64Asm::new(&mut self.buf).forget_replay();
        }
        projected
    }

    pub(super) fn projected_entry(
        &mut self,
        bi: usize,
        traversal: Option<(Label, Label, bool)>,
    ) -> Option<ValId> {
        let plan = self.lir.predicate.as_deref()?;
        // A projected scan replaces the ordinary first binding probe.
        // Keep that probe when a primitive key cannot enter this scan.
        plan.after_one?;
        if std::env::var_os("IBEX_JIT_NO_BIND_SCAN").is_some() {
            return None;
        }
        let body = &self.hir.blocks[bi];
        let call = live(self.hir, body).rev().nth(1)?;
        let Call {
            ref args, this_val, ..
        } = call.op
        else {
            return None;
        };
        let &[left, right] = args.as_slice() else {
            return None;
        };
        let method = self
            .lir
            .methods
            .iter()
            .find(|m| m.result == call.val && m.id == plan.id && m.shape == 0)?;
        let edge = self.false_edge(call.val)?;
        let mut scan = select(self, call.val, left, right)?;
        let global = plan.global;
        if !matches!(self.hir.inst(this_val).op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !plan.primitive_false
            || !global.overflow
            || scan.global.0 != global.shape
            || scan.global.1 > global.cap
            || self.hir.overflow_caps.get(&global.shape) != Some(&u32::from(global.cap))
            || scan.advance.shape != scan.path[0].shape
            || scan.reset.1 == global.slot
            || scan.reset.1 != plan.child.callee.1
            || scan.reset.0 == global.slot
            || scan.reset.0 != plan.binding.as_ref()?.list
            || !plan.binding.as_ref()?.independent_reset
            || plan.fields.iter().any(|f| f.cap > 4)
            || body.preds.len() != 1
            || self.lir.block_live_in[bi]
                .contains(&Branch::forward(&self.hir.blocks[body.preds[0].0 as usize])?.cond)
            || [
                "IBEX_JIT_NO_SHARED_KEYS",
                "IBEX_JIT_NO_REPEAT_KEYS",
                "IBEX_JIT_NO_SCAN_ENTRY",
            ]
            .iter()
            .any(|s| std::env::var_os(s).is_some())
        {
            return None;
        }
        let mut a = X64Asm::new(&mut self.buf);
        // Any advance already paid and stored a non-null cursor. Retry
        // the original body without reentering this speculative prefix.
        let miss = traversal.map_or_else(|| a.buf.new_label(), |v| v.0);
        let edge = if let Some((miss, done, reuse)) = traversal {
            // A private traversal has its own continuation and roots.
            scan.success = None;
            scan.walk_binding = reuse;
            scan.left = 0;
            scan.cursor = 8;
            scan.end = Some(done);
            miss
        } else {
            edge
        };
        scan.retry = miss;
        #[cfg(test)]
        EMITTED_SCAN_ENTRY.set(true);
        scan.projected = true;
        scan.forward = std::env::var_os("IBEX_JIT_NO_PROJECTED_LINK").is_none();
        // The left key stays in private call scratch even across a
        // binding that needs both floating-point scratch registers.
        // The private walk just built both records. A primitive left
        // string stays distinct from every packed right object key.
        if traversal.is_some() && std::env::var_os("IBEX_JIT_NO_WALK_ROW").is_none() {
            a.mov_rm32(SCR0, R_ROOTS, 0);
            a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32 - 32);
            let ready = a.buf.new_label();
            a.test32_ri(SCR1, SV_TAG_MASK);
            a.jcc(Cc::Ne, ready);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, OBJ_OFF_SLOTS as i32);
            a.buf.bind(ready);
        } else {
            a.mov_rm64(SCR0, R_ROOTS, scan.left);
            check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.mov32_rr(SCR1, SCR0);
            global::small_record(&mut a, SCR1, SCR0, plan.fields[0].shape, miss);
            a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, OBJ_OFF_PROTO as i32);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR1,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(plan.fields[0].slot),
            );
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            let primitive = a.buf.new_label();
            let checked = a.buf.new_label();
            let published = self
                .published_scan
                .take_if(|(value, _, body)| *value == left && *body == self.bb_labels[bi])
                .map(|(_, entry, _)| entry);
            #[cfg(test)]
            if published.is_some() {
                EMITTED_PUBLISHED_SCAN.set(true);
            }
            plan.child.child_key(
                &mut a,
                0,
                &plan.fields[0],
                SCR1,
                miss,
                Some(CallerProbe {
                    zero_checked: false,
                    published,
                    temp: SCR0,
                    primitive,
                }),
            );
            a.jmp(checked);
            a.buf.bind(primitive);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::A, miss);
            a.buf.bind(checked);
        }
        a.mov_mr32(Gpr::Rbp, KEY, SCR1);
        // Every private left operand is a fresh record from the same
        // checked constructor and prototype. After a full scan setup the
        // global slots and these capacity checks hold for this traversal.
        // Each candidate still needs its own reads and charge.
        let cached = traversal.map(|_| {
            let yes = a.buf.new_label();
            a.cmp32_mi(R_ROOTS, 64, 1);
            a.jcc(Cc::E, yes);
            yes
        });
        row::probe(&mut a, &scan, *method, plan, miss);
        let bindings = row::bindings(&mut a, &scan, plan);
        // The caller clears the same list that the predicate consults.
        // Leave the previous head intact until a rejection commits.
        global_slots(
            &mut a,
            global.shape,
            global.cap,
            global.slot.max(scan.reset.0),
            miss,
        );
        a.mov_mr32(Gpr::Rbp, BACKING, Gpr::Rdi);
        for k in [scan.reset.1, global.slot] {
            a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(k));
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            if k == scan.reset.1 {
                method.closure(&mut a, miss);
            }
        }
        plan.instance.guard_common(&mut a, miss);
        if let Some(done) = bindings {
            row::publish_bindings(&mut a, done);
        }
        capacity(&mut a, *method, plan, miss);
        if let Some(done) = cached {
            a.mov_ri32(SCR0, 1);
            a.mov_mr32(R_ROOTS, 64, SCR0);
            a.buf.bind(done);
            a.mov_rm32(SCR0, R_ROOTS, 28);
            a.mov_mr32(Gpr::Rbp, BACKING, SCR0);
        }
        // @ref LLP 0032.002#2.4 — no call or write to the reserved word
        // intervenes on either backedge. Each intermediate object still
        // needs a header check before reading its fields.
        scan.zero_checked =
            scan.path.len() >= 2 && std::env::var_os("IBEX_JIT_NO_SCAN_NULLS").is_none();
        if scan.zero_checked {
            const { assert!(SV_TAG_OBJECT == 0 && CELL_OBJECT != 0) }
            a.cmp32_mi(R_CAGE, 0, 0);
            a.jcc(Cc::Ne, miss);
        }
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
        a.jcc(Cc::Be, miss);
        a.mov_rm64(SCR0, R_ROOTS, scan.cursor);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR3, SCR0);
        let start = a.buf.new_label();
        a.jmp(start);
        emit(&mut a, &scan, plan, edge, Some(start));
        if traversal.is_none() {
            a.buf.bind(miss);
        }
        Some(call.val)
    }
}

fn capacity(a: &mut X64Asm<'_>, method: Method, plan: &Predicate, miss: Label) {
    method.check_entry(a, miss, 1);
    terminal::frame_space(a, method, 1, method.regs, miss);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
    a.lea(SCR0, SCR0, i32::from(plan.roots) * 16);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
    a.jcc(Cc::A, miss);
}

fn project(a: &mut X64Asm<'_>, e: &Scan, plan: &Predicate) {
    let off = |k: u16| OBJ_OFF_SLOTS as i32 + 4 * i32::from(k);
    let miss = e.retry;
    // A chain with a single ordinary shape can compare the complete
    // four-slot header at every hop. SCR2 is dead until the prototype
    // load below. Other capacities and flag bytes take the normal miss.
    let shape = plan.fields[1].shape;
    let shared = e.projected
        && a.buf.private_cursor.is_some()
        && e.path.len() >= 2
        && e.path.iter().all(|f| f.shape == shape)
        && std::env::var_os("IBEX_JIT_NO_WALK_BINDINGS").is_none();
    if shared {
        a.mov_ri64(
            SCR2,
            (u64::from(shape) << 32) | (4 << 16) | u64::from(CELL_OBJECT),
        );
    }
    let guard = |a: &mut X64Asm<'_>, s| {
        if shared {
            a.cmp_rm_sib(true, SCR2, R_CAGE, SCR3, 0);
            a.jcc(Cc::Ne, miss);
        } else {
            global::small_record(a, SCR3, SCR1, s, miss);
        }
    };
    for (n, f) in e.path.iter().enumerate() {
        guard(a, f.shape);
        // This ordinary record also covers the advance field. No helper
        // or inline write can change the link before the next advance.
        if n == 0 && e.projected {
            a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, off(e.advance.slot));
            a.mov_mr32(Gpr::Rbp, LINK, SCR0);
            if e.forward {
                a.mov32_rr(Gpr::Rdi, SCR0);
            }
        }
        a.mov_rm32_sib(SCR3, R_CAGE, SCR3, 1, off(f.slot));
        a.test32_ri(SCR3, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        if !e.zero_checked {
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::E, miss);
        }
    }
    guard(a, shape);
}

fn advance(a: &mut X64Asm<'_>, e: &Scan, plan: &Predicate, edge: Label, start: Option<Label>) {
    let off = |k: u16| OBJ_OFF_SLOTS as i32 + 4 * i32::from(k);
    // Only the simple mismatch reaches this backedge with its
    // two-tick debit still in SCR0. Bindings use the independent edge.
    if e.forward && start.is_some() {
        a.cmp32_ri(SCR0, 3);
    } else {
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 3);
    }
    a.jcc(Cc::Be, edge);
    if e.forward && start.is_some() {
        a.mov32_rr(SCR3, SCR1);
    } else if e.projected {
        a.mov_rm32(SCR3, Gpr::Rbp, LINK);
    } else {
        a.mov_rm64(SCR0, R_ROOTS, e.cursor);
        check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, edge);
        a.mov32_rr(SCR0, SCR0);
        global::small_record(a, SCR0, SCR1, e.advance.shape, edge);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, off(e.advance.slot));
    }
    a.test32_ri(SCR3, SV_TAG_MASK);
    if let Some(end) = e.end {
        // @ref LLP 0032.002#2.4 — a packed null completes the same
        // single-move backedge. All other primitives take the old edge.
        let object = a.buf.new_label();
        a.jcc(Cc::E, object);
        a.cmp32_ri(SCR3, ibex_value::SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, edge);
        a.mov_ri64(SCR1, VAL_ETAG_NULL);
        a.mov_mr64(R_ROOTS, e.cursor, SCR1);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.jmp(end);
        a.buf.bind(object);
    } else {
        a.jcc(Cc::Ne, edge);
    }
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, edge);

    // Completing this backedge needs one move into the sole header
    // parameter. On a miss, resume with the new cursor. Only the first
    // entry from the body can skip this backedge and its charge.
    let miss = e.retry;
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR1, SCR3);
    a.mov_mr64(R_ROOTS, e.cursor, SCR1);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    if let Some(start) = start {
        a.buf.bind(start);
    }
    project(a, e, plan);
    // Neither the invariant left object nor its immediate prototype
    // can change. All new right-hand records must pass their own guards.
    let [l, r] = plan.fields;
    a.mov_rm32(SCR1, R_ROOTS, e.left);
    if e.forward && l.slot == 0 && r.slot == 0 {
        const { assert!(OBJ_OFF_PROTO + 4 == OBJ_OFF_SLOTS) }
        // Both records already cover slot zero. Compare that key and
        // the adjacent prototype, keeping the prototype in SCR2's low word.
        a.mov_rm64_sib(SCR2, R_CAGE, SCR1, 1, OBJ_OFF_PROTO as i32);
        a.cmp_rm_sib(true, SCR2, R_CAGE, SCR3, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
    } else {
        a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, OBJ_OFF_PROTO as i32);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR3, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, off(l.slot));
        a.cmp_rm_sib(false, SCR0, R_CAGE, SCR3, off(r.slot));
        a.jcc(Cc::Ne, miss);
    }
    if e.forward {
        // The child probe needs the parent in RDI. Carry the link
        // through it in SCR1, using the spill only after a binding.
        a.mov32_rr(SCR1, Gpr::Rdi);
    }
}

pub(super) fn emit(
    a: &mut X64Asm<'_>,
    e: &Scan,
    plan: &Predicate,
    edge: Label,
    start: Option<Label>,
) -> Option<Label> {
    #[cfg(test)]
    EMITTED_REPEAT.set(true);
    if start.is_none() {
        a.cmp32_ri(Gpr::Rdi, 2);
        a.jcc(Cc::Ne, edge);
    }
    let again = a.buf.new_label();
    a.buf.bind(again);
    advance(a, e, plan, edge, start);
    let miss = e.retry;
    let r = plan.fields[1];
    let after = plan.after_two.zip(plan.binding.as_ref());
    let scanned = plan.binding.as_ref().filter(|binding| {
        e.reset == (binding.list, plan.child.callee.1)
            && std::env::var_os("IBEX_JIT_NO_BIND_SCAN").is_none()
    });
    let literal = scanned.and(plan.after_one).map(|r| (r, a.buf.new_label()));
    if after.is_some() || literal.is_some() {
        // The previous entry charge is dead. Keep the new right parent
        // until its first child key has been compared with the saved key.
        a.mov32_rr(Gpr::Rdi, SCR3);
    }
    plan.child.child_key(
        a,
        1,
        &r,
        SCR3,
        miss,
        Some(CallerProbe {
            zero_checked: e.zero_checked,
            published: None,
            temp: SCR0,
            primitive: literal.map_or(miss, |(_, label)| label),
        }),
    );
    let equal = after.map_or(miss, |_| a.buf.new_label());
    if e.projected {
        compare_key(a, e);
    } else {
        a.movq_gpr_xmm(SCR1, crate::arch::x86_64::F_SCR1);
        a.cmp32_rr(SCR1, SCR3);
    }
    a.jcc(Cc::E, equal);
    let mismatch = a.buf.new_label();
    row::remember(a, e, plan, mismatch);
    a.buf.bind(mismatch);
    if e.projected {
        // A binding publishes its own new head. Only a simple rejection
        // commits the caller's null store here.
        a.mov_rm32(SCR0, Gpr::Rbp, BACKING);
        a.mov_ri32(SCR3, ibex_value::SmallValue::NULL.0 as i32);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(e.reset.0), SCR3);
    }
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, 2);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.jmp(again);
    let bound = scanned.map(|_| a.buf.new_label());
    let resume =
        bound.filter(|_| after.is_some() && std::env::var_os("IBEX_JIT_NO_BIND_NEXT").is_none());
    if let Some((proof, binding)) = after {
        // Equality to a packed object rules out all primitive left tags.
        // On failure the new cursor and its backedge are already committed.
        a.buf.bind(equal);
        proof.emit(
            a,
            plan,
            binding,
            e,
            start.is_some() || resume.is_some(),
            miss,
        );
        if let Some(bound) = resume {
            // The two-binding commit used both FP scratch registers for
            // payloads. Restore the live storage expected by the scan.
            if e.projected {
                a.mov_rm32(SCR0, Gpr::Rbp, BACKING);
            } else {
                a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            }
            a.movq_xmm_gpr(crate::arch::x86_64::F_SCR1, SCR0);
            a.jmp(bound);
        } else {
            a.jmp(edge);
        }
    }

    let bound = bound?;
    let equal = resume.map_or(miss, |_| equal);
    let exits = Exits {
        edge,
        mismatch,
        bound,
        equal,
    };
    after_binding(a, e, plan, scanned?, exits, literal);
    Some(bound)
}

fn compare_key(a: &mut X64Asm<'_>, e: &Scan) {
    if e.forward {
        a.cmp_rm32(SCR3, Gpr::Rbp, KEY);
    } else {
        a.mov_rm32(SCR1, Gpr::Rbp, KEY);
        a.cmp32_rr(SCR1, SCR3);
    }
}

struct Exits {
    edge: Label,
    mismatch: Label,
    bound: Label,
    equal: Label,
}

// @ref LLP 0032.002#2.4 — continue only after the caller proved the
// identical reset slot and recursive target. F_SCR1 holds the checked
// global storage until either another binding or a simple rejection.
fn after_binding(
    a: &mut X64Asm<'_>,
    e: &Scan,
    plan: &Predicate,
    binding: &terminal::Plan,
    Exits {
        edge,
        mismatch,
        bound,
        equal,
    }: Exits,
    literal: Option<(reject::Reject, Label)>,
) {
    let r = plan.fields[1];
    let miss = e.retry;
    #[cfg(test)]
    EMITTED_BIND_SCAN.set(true);
    a.buf.bind(bound);
    advance(a, e, plan, edge, None);
    let bind = a.buf.new_label();
    a.mov32_rr(Gpr::Rdi, SCR3);
    plan.child.child_key(
        a,
        1,
        &r,
        SCR3,
        miss,
        Some(CallerProbe {
            zero_checked: e.zero_checked,
            published: None,
            temp: SCR0,
            primitive: bind,
        }),
    );
    if e.projected {
        compare_key(a, e);
        a.jcc(Cc::E, equal);
        a.jmp(mismatch);
    } else {
        a.mov_rm32(SCR1, R_ROOTS, e.left);
        let primitive = a.buf.new_label();
        let ready = a.buf.new_label();
        plan.child.child_key(
            a,
            0,
            &plan.fields[0],
            SCR1,
            miss,
            Some(CallerProbe {
                zero_checked: false,
                published: None,
                temp: SCR0,
                primitive,
            }),
        );
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::E, equal);
        a.jmp(ready);
        a.buf.bind(primitive);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::A, miss);
        a.buf.bind(ready);
        // No intervening guest operation could have observed this reset.
        // Restore the invariant key for the ordinary two-entry rejection.
        a.movq_gpr_xmm(SCR0, crate::arch::x86_64::F_SCR1);
        a.mov_ri32(SCR3, ibex_value::SmallValue::NULL.0 as i32);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(binding.list), SCR3);
        a.movq_xmm_gpr(crate::arch::x86_64::F_SCR1, SCR1);
        a.jmp(mismatch);
    }
    a.buf.bind(bind);
    a.mov_rm32(SCR0, R_ROOTS, e.left);
    let second = literal.map(|_| a.buf.new_label());
    binding.repeat_binding(a, plan, miss, second.unwrap_or(miss), e.walk_binding);
    a.jmp(bound);
    if let Some(((r, start), primitive)) = literal.zip(second) {
        a.buf.bind(start);
        a.mov_rm32(SCR0, R_ROOTS, e.left);
        binding.bind_after_rejection(a, plan, r, primitive, miss, e.walk_binding);
        a.jmp(bound);
    }
}

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static EMITTED_LOOKUP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn finish_visitor_edges(&mut self) {
        if let Some(visit) = self.visitor_copy.take() {
            visit.fallback(&mut self.buf);
        }
        // Keep a declined or merged scan on its original edge.
        if let Some((_, entry, normal)) = self.published_scan {
            self.buf.bind(entry);
            X64Asm::new(&mut self.buf).jmp(normal);
        }
    }

    pub(in crate::arch) fn join_wrap_pair(&mut self, dst: ValId) -> bool {
        let Some((_, done)) = self.wrap_pair.take_if(|(result, _)| *result == dst) else {
            return false;
        };
        let wrapped = self.lir.predicate.is_some()
            && self
                .lir
                .pairs
                .iter()
                .any(|site| site.direct_pair(dst).is_some())
            && std::env::var_os("IBEX_JIT_NO_SCAN_BINDINGS").is_none();
        if wrapped {
            // CompactConstruct and the ordinary single-record path
            // have no proof of an adjacent record.
            X64Asm::new(&mut self.buf).xor32_rr(Gpr::Rdi, Gpr::Rdi);
        }
        self.buf.bind(done);
        wrapped
    }

    // @ref LLP 0032.002#2.4 — read the initial cursor after the constructor
    // has returned. A miss continues right here with the result already rooted.
    pub(in crate::arch) fn scan_lookup(&mut self, result: ValId, wrapped: bool) -> Option<()> {
        if std::env::var_os("IBEX_JIT_NO_SCAN_LOOKUP").is_some() {
            return None;
        }
        let h = self.hir;
        let block = h
            .blocks
            .iter()
            .find(|b| b.insts.contains(&h.inst(result).id))?;
        let Terminator::Jump {
            target,
            args,
            is_backedge: false,
        } = &block.term
        else {
            return None;
        };
        let head = &h.blocks[target.0 as usize];
        let [cursor] = head.params[..] else {
            return None;
        };
        let Loc::RootSlot(cur) = self.lir.val_loc[cursor.0 as usize] else {
            return None;
        };
        if !matches!(self.lir.val_loc[result.0 as usize],Loc::RootSlot(slot) if slot!=cur) {
            return None;
        }
        let mut ops = live(h, block).skip_while(|i| i.val != result).skip(1);
        let (guard, load, key, get) = (ops.next()?, ops.next()?, ops.next()?, ops.next()?);
        let GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } = guard.op
        else {
            return None;
        };
        let LoadObjSlot { obj, slot: field } = load.op else {
            return None;
        };
        let BoxF64(index) = key.op else { return None };
        let ConstF64(bits) = h.inst(index).op else {
            return None;
        };
        let n = f64::from_bits(bits);
        if obj != guard.val
            || field >= min_inline_cap
            || min_inline_cap > 4
            || h.overflow_caps.contains_key(&shape_id)
            || n != f64::from(n as u16)
            || !matches!(get.op, GetByVal{obj,key:k,can_speculate:true,..} if obj==load.val&&k==key.val)
            || args != &[get.val]
            || !matches!(self.lir.val_loc[val.0 as usize], Loc::RootSlot(_))
        {
            return None;
        }
        let k = n as u16;
        let mut head_ops = live(h, head);
        let cmp = head_ops.next()?;
        let TaggedStrictNeq { a: v, b: null } = cmp.op else {
            return None;
        };
        let branch = Branch::forward(head)?;
        if v != cursor
            || branch.cond != cmp.val
            || head_ops.next().is_some()
            || !matches!(h.inst(null).op, ConstTagged(VAL_ETAG_NULL))
            || !self.lir.block_live_in[branch.no]
                .iter()
                .all(|u| *u == result)
            || !matches!(h.blocks[branch.no].term,Terminator::Return(v) if v==result)
        {
            return None;
        }
        // The constructor result and cursor are the only carried values.
        // Rebuild every other input in source order, including recovery uses.
        let mut extra = Vec::new();
        for x in ops {
            if !matches!(x.op, LoadGlobal | ConstTagged(_)) {
                return None;
            }
            extra.push(x);
        }
        if !self.lir.block_live_in[branch.yes]
            .iter()
            .all(|&u| u == cursor || u == result || extra.iter().any(|i| i.val == u))
        {
            return None;
        }
        #[cfg(test)]
        EMITTED_LOOKUP.set(true);
        let miss = self.buf.new_label();
        self.load_gp(SCR0, val);
        let a = &mut X64Asm::new(&mut self.buf);
        check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, SCR0);
        global::small_record(a, SCR0, SCR1, shape_id, miss);
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(field),
        );
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.and32_ri(SCR1, 0xffff00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        // Match the constant-index guards of leaf::Plan::payload. Holes, own
        // indexed descriptors and other representations use GetByVal.
        let packed = a.buf.new_label();
        a.cmp32_ri(
            SCR1,
            i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
        );
        a.jcc(Cc::E, packed);
        a.cmp32_ri(
            SCR1,
            i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::HoleyValues as i32) << 16),
        );
        a.jcc(Cc::Ne, miss);
        a.buf.bind(packed);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, i32::from(k));
        a.jcc(Cc::Be, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        a.cmp32_mi_sib(R_CAGE, SCR2, SVA_OFF_LEN as i32, i32::from(k));
        a.jcc(Cc::Be, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(k));

        a.cmp32_ri(SCR0, ibex_value::SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, self.bb_labels[branch.no]);

        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.mov_rr(SCR2, SCR0);
        for x in extra {
            let a = &mut X64Asm::new(&mut self.buf);
            match x.op {
                LoadGlobal => {
                    a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                    a.or_rr(SCR0, SCR1);
                }
                ConstTagged(bits) => a.mov_ri64(SCR0, bits),
                _ => unreachable!(),
            }
            self.store_gp(x.val, SCR0);
        }
        // As in the original jump, perform the header parameter move last.
        X64Asm::new(&mut self.buf).mov_mr64(R_ROOTS, 8 * i32::from(cur), SCR2);
        let full = self.bb_labels[branch.yes];
        if wrapped
            && self.published_scan.is_none()
            && let Some(plan) = self.lir.predicate.as_deref()
            && plan.fields[0].slot == 0
            && plan.child.next[0] == 1
            && plan.child.cursor[0] == (plan.fields[0].shape, 0)
        {
            // @ref LLP 0032.002#2.4 — a direct pair wrapped in the same
            // constructor leaves its common header in RDI and its prototype
            // in SCR3. The lookup preserves both and OFF_TMP_OUT. Both pairs have
            // exactly four slots, with the inner one immediately before
            // the result. The ordinary constructor cleared RDI at the join.
            const {
                assert!(ibex_heap::object_size(4) == 32 && OBJ_OFF_SLOTS == 16);
            }
            let a = &mut X64Asm::new(&mut self.buf);
            let header =
                (u64::from(plan.fields[0].shape) << 32) | (4 << 16) | u64::from(CELL_OBJECT);
            a.mov_ri64(SCR1, header);
            a.cmp_rr(SCR1, Gpr::Rdi);
            a.jcc(Cc::Ne, full);
            a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32);
            a.test32_ri(SCR1, SV_TAG_MASK);
            a.jcc(Cc::Ne, full);
            a.mov_rr(SCR2, SCR3);
            a.sar_imm(SCR2, 32);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, OBJ_OFF_SLOTS as i32 - 32);
            let entry = a.buf.new_label();
            self.published_scan = Some((result, entry, full));
            a.jmp(entry);
        } else {
            X64Asm::new(&mut self.buf).jmp(full);
        }
        self.buf.bind(miss);
        Some(())
    }
}
