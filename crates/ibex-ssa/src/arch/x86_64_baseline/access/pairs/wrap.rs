//! @ref LLP 0032.002#2.4 — wrap one direct record in another after a forward join.
use super::*;
use crate::{hir::Terminator, lir::Loc};

struct Outer {
    param: ValId,
    value: ValId,
    callee: ValId,
    result: ValId,
}

// The inner construction must be the last operation before a single
// parameter transfer. The join can also have an empty or unrelated arm.
fn select(e: &X64Emitter<'_>, site: Site) -> Option<Outer> {
    let h = e.hir;
    let live = |id: &crate::hir::InstId| !h.insts[id.0 as usize].dead;
    let (i, block) = h.blocks.iter().enumerate().find(|(_, b)| {
        b.insts
            .iter()
            .rev()
            .copied()
            .find(live)
            .is_some_and(|id| h.insts[id.0 as usize].val == site.result)
    })?;
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &block.term
    else {
        return None;
    };
    if target.0 as usize != i + 1 || args != &[site.result] {
        return None;
    }
    let join = &h.blocks[i + 1];
    let &[param] = join.params.as_slice() else {
        return None;
    };
    let id = join.insts.iter().copied().find(live)?;
    let outer = &h.insts[id.0 as usize];
    let HirOp::Construct { callee, args, .. } = &outer.op else {
        return None;
    };
    let &[value, tail] = args.as_slice() else {
        return None;
    };
    if tail != param
        || [value, *callee].iter().any(|&v| {
            v == param
                || v == site.result
                || matches!(e.lir.val_loc[v.0 as usize], Loc::None | Loc::RematUpval(_))
        })
    {
        return None;
    }
    let other = e.lir.pairs.iter().find(|p| p.result == outer.val)?;
    if other.direct_pair(outer.val)? != (site.layout.id, site.regs) || other.module != site.module {
        return None;
    }
    Some(Outer {
        param,
        value,
        callee: *callee,
        result: outer.val,
    })
}

// The inner record is initialized but unpublished. Its header, prototype
// and offset are still in RDI, SCR3 and SCR2. On any miss publish just the
// inner record and execute the ordinary jump and outer call.
pub(super) fn emit(e: &mut X64Emitter<'_>, site: Site, callee: ValId) {
    if e.lir.pairs.len() < 2
        || matches!(e.lir.val_loc[callee.0 as usize], Loc::RematUpval(_))
    {
        return;
    }
    let Some(outer) = select(e, site) else { return };
    if std::env::var_os("IBEX_JIT_NO_WRAP_PAIR").is_some() {
        return;
    }
    #[cfg(test)]
    EMITTED_WRAP.set(true);
    let miss = e.buf.new_label();
    let done = match e.wrap_pair {
        Some((result, done)) if result == outer.result => done,
        Some(_) => return,
        None => e.buf.new_label(),
    };
    e.wrap_pair = Some((outer.result, done));
    if outer.callee != callee {
        e.load_gp(SCR0, callee);
        e.load_gp(SCR1, outer.callee);
        let mut a = X64Asm::new(&mut e.buf);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, miss);
    }
    let mut a = X64Asm::new(&mut e.buf);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
    a.jcc(Cc::Be, miss);
    // Each call needs 64 bytes at entry and consumes only 32.
    a.lea(SCR1, SCR2, 96);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::A, miss);
    e.load_gp(SCR0, outer.value);
    let mut a = X64Asm::new(&mut e.buf);
    pack(&mut a, miss);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 32, Rdi);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 40, SCR3);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 48, SCR0);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 52, SCR2);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 56, SCR0);
    a.lea(SCR0, SCR2, 64);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, 2);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR2);
    e.store_gp(site.result, SCR0);
    e.store_gp(outer.param, SCR0);
    let mut a = X64Asm::new(&mut e.buf);
    a.lea(SCR0, SCR0, 32);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    a.jmp(done);
    a.buf.bind(miss);
}
