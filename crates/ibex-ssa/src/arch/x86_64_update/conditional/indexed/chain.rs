//! @ref LLP 0032.003#2.1 — the nonempty branch can forward a field
//! through a method which links a new last element and returns the head.
use super::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Chain {
    pub(super) regs: u16,
    pub(super) link: u16,
    pub(super) pair: bool,
    pub(super) method: Method,
}

pub(super) fn select(
    vm: &Vm,
    p: &Plan,
    shape: u32,
    stores: &[(Field, Write)],
    regs: u16,
) -> Option<Chain> {
    use crate::arch::forward::indexed::{Nonempty, chain};
    let edge = Nonempty {
        module: p.module,
        wrapper: p.wrapper,
        input: p.input,
        peer: p.peer,
        shape: p.shape,
        test: p.test,
        epoch: p.update.epoch,
    };
    let c = chain(vm, edge, shape, regs, |link| {
        stores.iter().any(|&(f, w)| {
            f == Field(ARG, link) && matches!(w, Write::Literal(n) if n == SmallValue::NULL.0)
        })
    })?;
    Some(Chain {
        regs: c.regs,
        link: c.link,
        pair: c.pair,
        method: Method(c.fn_id, p.module, c.holder_slot, c.holder_is_overflow),
    })
}

impl Chain {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        q: &Prefix,
        miss: Label,
        guards: &mut leaf::Guards,
        known: TransferFacts,
        shape: u32,
    ) {
        // SCR0 is the head. The conditional receiver stores the same
        // reference it read, so no reference change is required there.
        if guards.may_be_global(shape) {
            a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::E, miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        let ready = a.buf.new_label();
        a.mov_ri32(SCR3, 0);
        let node = a.buf.new_label();
        a.buf.bind(node);
        compact_object(a, miss);
        a.cmp32_rr(SCR0, ARG);
        a.jcc(Cc::E, miss);
        walk_header(a, SCR1, q.arg_shape, self.link + 1, miss);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(self.link));
        a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, ready);
        a.cmp32_ri(SCR0, SV_UNDEFINED_BITS as i32);
        if self.pair {
            a.jcc(Cc::E, ready);
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 4);
            a.jcc(Cc::Be, miss);
            a.mov_ri32(SCR3, 1);
            a.jmp(node);
        } else {
            a.jcc(Cc::Ne, miss);
        }
        a.buf.bind(ready);
        if known.append != Some(self.method) {
            guards.check(a, self.method, ARG, miss);
        }
        if guards.may_be_global(q.arg_shape) {
            a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.cmp32_rr(SCR1, SCR2);
            a.jcc(Cc::E, miss);
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, ARG);
        barrier(a, miss);
        q.validate(a, miss, known, guards);
        q.peer.load(a);
        compact_object(a, miss);
        a.mov_ri64(Gpr::Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdi, SCR0);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, slot(self.link), ARG);
        if self.pair {
            // @ref LLP 0032.003#2.2 — this optional backedge is paid
            // before the shared return subtracts the fixed entry count.
            let fuel = if guards.carries_fuel {
                Gpr::Rbx
            } else {
                a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
                SCR0
            };
            a.sub32_rr(fuel, SCR3);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, fuel);
        }
    }
}
