//! @ref LLP 0032.003#2.2 — after a completed leaf, only the last
//! cursor store in a run of simple link advances can be observed.
//! The distinct nursery owner cannot alias a link or either global input.
//! Every failure publishes the last completed step before leaving.
use super::*;
use Gpr::{R9, R10, Rbp, Rbx, Rdi};

pub(super) struct Branch<'a> {
    pub(super) left: &'a Test,
    pub(super) right: &'a Test,
    pub(super) and: bool,
    pub(super) dispatch: Label,
    pub(super) copy: (Dispatch, Label),
    pub(super) ready: Label,
    pub(super) normal: Label,
}

impl Resume {
    // @ref LLP 0032.003#2.2 — only the checked copy can reach the
    // reserved lookup. The nested chain updates both fuel copies.
    pub(super) fn carries_fuel(self) -> bool {
        self.private
            && self.preflight
            && self.links()
            && std::env::var_os("IBEX_JIT_NO_LINK_FUEL").is_none()
    }

    pub(super) fn load_fuel(self, a: &mut X64Asm<'_>) {
        if self.carries_fuel() {
            a.mov32_rr(R9, Rbx);
        } else {
            a.mov_rm32(R9, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        }
    }

    // @ref LLP 0032.003#2.2 — in this case advance overwrites both
    // scratch registers and reloads the owner only at publication.
    pub(super) fn links(self) -> bool {
        self.header
            && self.cursor_root.is_some()
            && std::env::var_os("IBEX_JIT_NO_LINK_RUN").is_none()
    }
}

fn check_integer(a: &mut X64Asm<'_>, value: Gpr, tmp: Gpr, miss: Label) {
    a.mov32_rr(tmp, value);
    a.and32_ri(tmp, SV_TAG_MASK);
    a.cmp32_ri(tmp, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
}

impl Branch<'_> {
    // The leaf's charges are already subtracted in R9. R10 holds the
    // checked result offset and SCR0 its packed test field. The initial
    // predicate, before any child returns, still uses the normal walk.
    pub(super) fn advance(
        &self,
        e: &mut X64Emitter<'_>,
        w: Walk,
        receiver: ValId,
        base: ValId,
        slot: u16,
        (off, header): (i32, i32),
    ) {
        #[cfg(test)]
        RUN_EMITTED.set(true);
        let field = |n: u16| OBJ_OFF_SLOTS as i32 + i32::from(n) * 4;
        let mut a = X64Asm::new(&mut e.buf);
        let yes = a.buf.new_label();
        let publish = a.buf.new_label();
        let slow = a.buf.new_label();
        let again = a.buf.new_label();
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32(SCR3, Rbp, off - 8);
        a.mov_rm32(SCR0, Rbp, off - 4);
        for (reg, t) in [(SCR3, self.left), (SCR0, self.right)] {
            if t.masked {
                a.and32_ri(reg, !SV_TAG_MASK);
            }
        }
        // Every incoming edge has room for the backedge, predicate and
        // a spare tick. The globals stay live and only SCR2 changes.
        a.buf.bind(again);
        a.sub_ri32(R9, 2);
        let first = self.left.packed_flags(&mut a, SCR3, self.and);
        a.jcc(first, if self.and { publish } else { yes });
        let reject = self.right.packed_flags(&mut a, SCR0, true);
        a.jcc(reject, publish);
        a.buf.bind(yes);
        a.mov_rm32_sib(SCR1, R_CAGE, R10, 1, field(w.source));
        a.test32_ri(SCR1, SV_TAG_MASK);
        a.jcc(Cc::Ne, slow);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, slow);
        a.mov_rm64_sib(Rdi, R_CAGE, SCR1, 1, 0);
        a.cmp_rm64(Rdi, Rbp, header);
        a.jcc(Cc::Ne, slow);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR1, 1, field(slot));
        check_integer(&mut a, SCR2, Rdi, slow);
        a.cmp32_ri(R9, 2);
        a.jcc(Cc::Be, slow);
        a.mov32_rr(R10, SCR1);
        a.jmp(again);
        // On a miss the true arm still owes its link read and store.
        // On success the wrapper copy consumes the current SCR2.
        for (lbl, target) in [(publish, self.dispatch), (slow, e.bb_labels[w.yes])] {
            e.buf.bind(lbl);
            e.load_gp(SCR3, base);
            let mut a = X64Asm::new(&mut e.buf);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, R9);
            a.mov32_rr(SCR1, SCR3);
            a.mov_mr32_sib(R_CAGE, SCR1, 1, field(w.dest), R10);
            let copy = lbl == publish && std::env::var_os("IBEX_JIT_NO_LINK_COPY").is_none();
            #[cfg(test)]
            if copy {
                COPY_EMITTED.set(true);
            }
            let reuse = copy
                && std::env::var_os("IBEX_JIT_NO_LINK_OFFSETS").is_none()
                && [w.owner, receiver].into_iter().all(|v| {
                    !matches!(e.lir.val_loc[v.0 as usize], crate::lir::Loc::GpReg(r)
                        if crate::arch::x86_64::ALLOC_GP[r as usize] == R10)
                });
            let (plan, entry) = self.copy;
            let root = plan
                .preflight()
                .filter(|r| r.private && reuse)
                .and_then(|r| r.cursor_root);
            let retry = e.bb_labels[w.no];
            if let Some(root) = root {
                // A failed integer check still owes both guard results.
                // Keep the original tagged owner in SCR3 for this exit.
                let restore = a.buf.new_label();
                e.dispatch_copy(plan, entry, Inputs::Private(root), restore);
                e.buf.bind(restore);
            }
            let mut a = X64Asm::new(&mut e.buf);
            a.mov_ri64(Rdi, VAL_PTAG_OBJECT);
            a.or_rr(Rdi, R10);
            e.store_gp(w.owner, SCR3);
            e.store_gp(w.cursor, Rdi);
            e.store_gp(receiver, Rdi);
            let mut a = X64Asm::new(&mut e.buf);
            if root.is_some() {
                a.jmp(retry);
            } else if copy {
                let inputs = if reuse {
                    Inputs::Offsets
                } else {
                    a.mov32_rr(Rdi, Rdi);
                    a.mov32_rr(SCR3, SCR3);
                    Inputs::Tagged
                };
                e.dispatch_copy(plan, entry, inputs, retry);
            } else {
                a.jmp(target);
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Inputs {
    Tagged,
    Offsets,
    Private(i32),
}

impl X64Emitter<'_> {
    pub(super) fn emit_dispatch(&mut self, d: Dispatch, w: Walk, entry: Label, receiver: ValId) {
        let slow = self.bb_labels[w.no];
        // The ordinary-object check makes the guarded receiver and
        // cursor interchangeable until the reservation ends.
        self.load_gp(SCR0, receiver);
        self.load_gp(SCR3, w.owner);
        let mut a = X64Asm::new(&mut self.buf);
        // The guard can have returned a function's property storage.
        // Require an actual ordinary object before using its payload.
        a.mov32_rr(Rdi, SCR0);
        if !d.reserved() {
            a.cmp8_mi_sib(R_CAGE, Rdi, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, slow);
        }
        if d.cursor_root().is_none() {
            a.mov_mr64(Rbp, OFF_TMP_OUT - 8, SCR0);
        }
        a.mov32_rr(SCR3, SCR3);
        if !d.reserved() {
            a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, 0);
            a.test32_ri(
                SCR0,
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
            );
            a.jcc(Cc::Ne, slow);
        }
        self.dispatch_copy(d, entry, Inputs::Tagged, slow);
    }

    // @ref LLP 0032.003#2.2 — SCR2 holds the test. Where the
    // guards have other uses, both tagged values are already published.
    fn dispatch_copy(&mut self, d: Dispatch, entry: Label, inputs: Inputs, slow: Label) {
        use Gpr::{R8, Rcx};
        let overflow = d.saved(self.spill_base_off).unwrap_or(OVERFLOW);
        let field = |n: u16| OBJ_OFF_SLOTS as i32 + i32::from(n) * 4;
        let mut a = X64Asm::new(&mut self.buf);
        let reuse = !matches!(inputs, Inputs::Tagged);
        #[cfg(test)]
        if reuse {
            OFFSETS_EMITTED.set(true);
        }
        let (cursor, owner, temp) = match inputs {
            Inputs::Tagged => (Rdi, SCR3, SCR1),
            Inputs::Offsets => (R10, SCR1, SCR3),
            Inputs::Private(_) => (R10, SCR1, Rdi),
        };
        a.mov_rm32_sib(SCR0, R_CAGE, cursor, 1, field(d.source));
        check_integer(&mut a, SCR0, temp, slow);
        // The source is private to the copy and its pre-store exit.
        // A later lookup miss must resume after this completed store.
        a.mov_mr32_sib(R_CAGE, owner, 1, field(d.dest), SCR0);
        if let Inputs::Private(root) = inputs {
            #[cfg(test)]
            LIVE_EMITTED.set(true);
            // The reservation started with an ordinary object. Only
            // checked objects have occupied this root since then.
            a.mov_mr32(crate::arch::x86_64::R_ROOTS, root, R10);
        }
        let jump = d.preflight().is_some_and(|r| r.jump);
        if jump {
            // With a late frame SCR2 is free through the child lookup.
            // Keep the copied integer as a hint for choosing a row.
            a.mov32_rr(R8, SCR2);
            a.mov32_rr(SCR2, SCR0);
        }
        a.mov32_rr(SCR0, cursor);
        if !reuse {
            a.mov32_rr(R10, cursor);
        }
        if !jump {
            a.mov32_rr(R8, SCR2);
        }
        if d.carries_fuel() {
            if matches!(inputs, Inputs::Private(_)) {
                a.mov32_rr(Rbx, R9);
            } else {
                a.mov_rm32(Rbx, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            }
        }
        a.mov_rm32(R9, Rbp, overflow);
        a.mov_rm32_sib(Rcx, R_CAGE, cursor, 1, field(d.target));
        a.jmp(entry);
    }
}
