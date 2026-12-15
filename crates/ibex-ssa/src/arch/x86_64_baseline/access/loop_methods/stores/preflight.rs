//! @ref LLP 0032.003#2.1 — preflight a non-appending filter before an inlined update.
use super::*;
use crate::arch::x86_64::R_ROOTS;

const CHARGE: i32 = OFF_TMP_OUT - 16;

#[derive(Clone, Debug)]
pub(in super::super::super) struct Preflight {
    update: Site,
    pub(in super::super::super) method: Method,
    pub(in super::super::super) predicted: i32,
    offset: i32,
}

impl Update {
    // Reusing the selected output also needs its comparison to survive
    // every possible write, including a successful conditional copy.
    pub(in super::super) fn scan_target(&self, arm: Arm) -> Option<(u32, [u16; 3])> {
        let p = &self.stores;
        let dest = p.result.field;
        if !stable(p.selectors, p.result) || p.selectors[1] != selection(arm)? {
            return None;
        }
        Some((
            dest.shape,
            [
                dest.slot,
                p.copy.field.slot,
                p.tail_copy.map_or(dest.slot, |t| t.to),
            ],
        ))
    }
}

impl Early<'_> {
    pub(in super::super::super) fn preflight(&self, root: u16) -> Option<Preflight> {
        let f = self.follow?;
        let scan = f.method.excluded?;
        let shape = scan.omitted.shape;
        if !self.test.prechecked || f.method.shape == shape || !scan.disjoint(shape) {
            return None;
        }
        // Filter receiver, wrapper and predicate layouts cannot alias
        // the destination. Its own omitted and list slots must survive
        // every allowed update, including the conditional tail copy.
        let safe = |s| s != scan.omitted.slot && s != scan.list.slot;
        for update in &self.update.updates {
            let s = &update.stores;
            if !matches!(s.result.base, Input::Second)
                || !matches!(s.copy.base, Input::Second)
                || !safe(s.result.field.slot)
                || !safe(s.copy.field.slot)
                || s.tail_copy.is_some_and(|p| !safe(p.to))
            {
                return None;
            }
        }
        for arm in &self.update.arms {
            let Leaf::Transfer(t) = arm.leaf else {
                return None;
            };
            if !safe(t.target.slot) || !safe(t.flag) {
                return None;
            }
        }
        Some(Preflight {
            update: self.update.clone(),
            method: f.method,
            predicted: i32::from(root) * 8,
            offset: self.test.offset,
        })
    }
}

impl Preflight {
    pub(in super::super::super) fn check(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        last: Option<u16>,
        reset: Option<(super::super::reset::Reset, i32)>,
    ) {
        let scan = self.method.excluded.unwrap();
        a.mov_rm64(SCR0, R_ROOTS, self.predicted);
        forward::untag_object(a, miss);
        ObjectSlot {
            slot: scan.omitted.slot.max(scan.list.slot).max(last.unwrap_or(0)),
            ..scan.list
        }
        .guard(a, miss);
        let done = a.buf.new_label();
        scan.test(
            a,
            miss,
            done,
            miss,
            None,
            reset.map(|(r, old)| excluded::Proof::Reset(r, old)),
        );
        a.buf.bind(done);
        a.mov_mr32(Gpr::Rbp, CHARGE, SCR2);
    }

    pub(in super::super::super) fn commit(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        joined: bool,
        parent: Option<(u32, Option<u32>)>,
        repeated: bool,
    ) {
        let test = Test {
            joined,
            parent: parent.is_some(),
            repeated,
            prechecked: true,
            value: F_SCR1,
            predicted: Some(self.predicted),
            offset: self.offset,
        };
        let done = a.buf.new_label();
        for update in &self.update.updates {
            if parent.is_none_or(|(s, _)| s == update.stores.selectors[0].first.shape) {
                let appended = parent.and_then(|(_, shape)| shape).is_some_and(|shape| {
                    let [Some(receiver), first, second] = update.stores.guards else {
                        return false;
                    };
                    receiver.slot < 12
                        && [first, second]
                            .into_iter()
                            .flatten()
                            .all(|s| s.shape == shape && s.slot < 12)
                });
                update.emit(
                    a,
                    miss,
                    done,
                    Some(test),
                    Checked {
                        appended,
                        ..Checked::default()
                    },
                );
            }
        }
        for &arm in &self.update.arms {
            if parent.is_some_and(|(s, _)| s != arm.first.shape) {
                continue;
            }
            let next = a.buf.new_label();
            a.cmp32_mi_sib(R_CAGE, SCR0, 4, arm.first.shape as i32);
            a.jcc(Cc::Ne, next);
            arm.emit(a, miss, false, Some(test));
            a.jmp(done);
            a.buf.bind(next);
        }
        a.jmp(miss);
        a.buf.bind(done);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_rm32(SCR2, Gpr::Rbp, CHARGE);
        a.sub32_rr(SCR0, SCR2);
        // Update arms paid for the comparison, selector and callback.
        // Add method entry, five ticks through the first pop, one
        // selector and the final failed size check, plus the filter.
        a.sub_ri32(SCR0, 8);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    }
}
impl Test {
    pub(in super::super::super) fn emit(self, a: &mut X64Asm<'_>, target: Gpr, miss: Label) {
        if let Some(root) = self.predicted {
            a.cmp_rm32(target, crate::arch::x86_64::R_ROOTS, root);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm32_sib(SCR2, R_CAGE, target, 1, self.offset);
        tagged_int(a, SCR2, miss);
        if self.joined {
            a.cmp_rm32(SCR2, Gpr::Rbp, pairs::direct::PACKED);
            a.jcc(Cc::E, miss);
            return;
        }
        a.sar32_imm(SCR2, 3);
        a.cvtsi2sd_r32(F_SCR0, SCR2);
        a.ucomisd(F_SCR0, self.value);
        a.jcc(Cc::E, miss);
    }
}

// The setter has already proved that none of its writes can alter
// either selector. The new write must target the same record shape.
// A conditional arithmetic update can require equality itself.
impl Preflight {
    pub(in super::super) fn both(&self, shape: u32) -> bool {
        self.update.updates.iter().all(|u| {
            u.stores.selectors[0].first.shape != shape
                || !u.stores.tail_copy.is_some_and(|t| t.coefficients.is_some())
        })
    }

    pub(in super::super) fn matching(&self, input: &Site, output: &Site) -> bool {
        let shape = self.method.excluded.unwrap().omitted.shape;
        if self.update.epoch != input.epoch || input.write.is_none_or(|w| w.shape != shape) {
            return false;
        }
        self.update.updates.iter().all(|u| {
            let [l, r] = u.stores.selectors;
            let same = |site: &Site, t: Select| {
                let mut matching = site.arms.iter().filter(|a| a.first.shape == l.first.shape);
                let arm = matching.next().copied().and_then(selection);
                matching.next().is_none()
                    && arm.is_some_and(|s| s.first == t.first && s.compare == t.compare)
            };
            l.compare.is_some() && same(input, l) && same(output, r)
        })
    }
}

impl Test {
    // All nonzero inputs were saved after both selectors and are still
    // valid on this path. Keep both data-layout guards, including any
    // wider capacity needed by the update. A callback clears the input.
    pub(super) fn reuse(self, a: &mut X64Asm<'_>) -> Option<Label> {
        if !self.joined {
            return None;
        }
        let ready = a.buf.new_label();
        let normal = a.buf.new_label();
        a.mov_rm32(R8, Gpr::Rbp, pairs::direct::INPUT);
        a.test32_rr(R8, R8);
        a.jcc(Cc::E, normal);
        a.mov_rm32(R9, R_ROOTS, self.predicted.unwrap());
        a.jmp(ready);
        a.buf.bind(normal);
        Some(ready)
    }
}

impl Update {
    // @ref LLP 0032.003#2.1 — strengthen one monomorphic predicate check
    // to cover the full update. Both selectors must consume that same field.
    pub(in super::super) fn check_scan(&self, checked: &mut Checked, fields: &[ObjectSlot]) {
        if checked.selector.is_some()
            && fields == [self.stores.selectors[0].first]
            && filter_facts()
        {
            checked.scan = self.stores.guards[Input::Receiver as usize];
        }
    }

    pub(in super::super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        commit: Label,
        test: Option<Test>,
        checked: Checked,
    ) {
        let next = a.buf.new_label();
        if checked.scan.is_none() && !checked.appended {
            a.cmp32_mi_sib(R_CAGE, SCR0, 4, self.stores.selectors[0].first.shape as i32);
            a.jcc(Cc::Ne, next);
        }
        // The enclosing site checked the epoch and room for all three frames.
        a.mov32_rr(Rdi, SCR0);
        self.stores.emit(a, miss, true, test, checked);
        if checked.scan.is_none() && !checked.appended {
            a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        }
        a.jmp(commit);
        a.buf.bind(next);
    }

    // All writes in the scan are confined to the output shape and
    // packed elements. No guest call or safepoint separates iterations.
    pub(in super::super) fn scan_choice(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        scratch: Option<i32>,
    ) -> Checked {
        let choice = a.buf.chain_lookups && self.stores.stable_choice();
        if choice {
            self.stores.check_choice(a, miss, false, None);
        }
        let selector = scratch
            .filter(|_| std::env::var_os("IBEX_JIT_NO_LIST_WALK").is_none())
            .and_then(|slot| {
                let s = &self.stores;
                let [l, r] = s.selectors;
                let (g, rhs, _) = l.compare?;
                let (h, other, _) = r.compare?;
                if !stable(s.selectors, s.result) || (l.first, g, rhs) != (r.first, h, other) {
                    return None;
                }
                save_operand(a, g, rhs, slot, miss);
                Some(slot)
            });
        let repeat = selector
            .filter(|_| choice)
            .and_then(|_| repeat::Repeat::select(&self.stores));
        if repeat.is_some() {
            repeat::clear(a);
        }
        Checked {
            repeat,
            choice,
            selector,
            scan: None,
            appended: false,
        }
    }
}

impl Stores {
    fn stable_choice(&self) -> bool {
        let global = match self.owner {
            Global::Inline(field) => field.shape,
            Global::Overflow { shape, .. } => shape,
        };
        self.choice.props
            && ![self.selectors[0].first.shape, self.result.field.shape].contains(&global)
    }

    pub(super) fn check_choice(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        early_owner: bool,
        test: Option<Test>,
    ) {
        let p = self.choice;
        let share = std::env::var_os("IBEX_JIT_NO_SHARED_OWNER").is_none();
        let checked = a.buf.new_label();
        if p.props && test.is_some_and(|t| t.parent) {
            crate::arch::x86_64_parent::if_paid(a, checked);
        }
        // @ref LLP 0032.003#2.1 — the backedge requires resetting
        // a distinct record of the same shape. Thus this exact update
        // already resolved both methods without an intervening call.
        if self.stable_choice() && test.is_some_and(|t| t.repeated) {
            a.cmp32_mi(Gpr::Rbp, pairs::direct::PROTOTYPE, 1);
            a.jcc(Cc::A, checked);
        }
        if !early_owner {
            self.owner.load(a, R_VM, R_CAGE, Rcx, SCR1, miss);
        }
        if p.props {
            a.cmp8_mi_sib(R_CAGE, Rcx, 0, CELL_CLOSURE);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(
                Rcx,
                R_CAGE,
                Rcx,
                1,
                core::mem::offset_of!(ibex_heap::ClosureCell, props) as i32,
            );
            a.test32_rr(Rcx, Rcx);
            a.jcc(Cc::E, miss);
        }
        a.mov32_rr(SCR0, Rcx);
        self.method.load_from(a, R_CAGE, SCR0, SCR1, miss);
        if share && self.method.covers(p.method) {
            #[cfg(test)]
            EMITTED_SHARED.set(true);
            // The first lookup also checked the child slot's capacity.
            // Both compact values must still be live closures of this module.
            a.mov_rm32_sib(Rcx, R_CAGE, Rcx, 1, offset_of(p.method.slot));
            object(a, Rcx, miss);
            a.mov_rm32(SCR2, R_VM, VM_OFF_CUR_MODULE_ID as i32);
            for (reg, id) in [(SCR0, p.id), (Rcx, p.child)] {
                a.cmp8_mi_sib(R_CAGE, reg, 0, CELL_CLOSURE);
                a.jcc(Cc::Ne, miss);
                a.cmp32_mi_sib(R_CAGE, reg, 4, id as i32);
                a.jcc(Cc::Ne, miss);
                a.cmp_rm_sib(false, SCR2, R_CAGE, reg, CL_OFF_MOD_ID as i32);
                a.jcc(Cc::Ne, miss);
            }
        } else {
            crate::arch::x86_64_call::guard_known_closure(a, p.id, miss);
            a.mov32_rr(SCR0, Rcx);
            p.method.read(a, miss);
            crate::arch::x86_64_call::guard_known_closure(a, p.child, miss);
        }
        a.buf.bind(checked);
    }
}

// Keep a packed comparison value only through a span that cannot write
// either of its owners. Call scratch is free until an ordinary lookup.
pub(in super::super) fn save_operand(
    a: &mut X64Asm<'_>,
    g: Global,
    rhs: ObjectSlot,
    slot: i32,
    miss: Label,
) {
    g.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
    rhs.guard(a, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(rhs.slot));
    tagged_int(a, SCR0, miss);
    a.mov_mr32(Gpr::Rbp, slot, SCR0);
}
