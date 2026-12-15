//! @ref LLP 0032.002#2.4 — continue a successful visit through its sibling list and both wrappers.
use super::*;

pub(in super::super) struct Prefix {
    list: List,
    pub(in super::super) method: Method,
    parent: i32,
    pub(in super::super) source: ValId,
    pub(super) ctor: i32,
    pub(super) head: i32,
    pub(super) param: i32,
    pub(in super::super) result: ValId,
    pub(super) first: ValId,
}

pub(in super::super) fn select(e: &X64Emitter<'_>, p: Method, plan: &Plan) -> Option<Prefix> {
    let list = plan.list?;
    let h = e.hir;
    if h.fn_id != plan.id
        || std::env::var_os("IBEX_JIT_NO_COPY_PREFIX").is_some()
        || std::env::var_os("IBEX_JIT_NO_WRAP_PAIR").is_some()
    {
        return None;
    }
    let b = h
        .blocks
        .iter()
        .find(|b| b.insts.contains(&h.inst(p.result).id))?;
    let path: Vec<_> = live(h, b).skip_while(|i| i.val != p.result).collect();
    let [first, global, g, get, guard, read, undef, call, inner] = path[..] else {
        return None;
    };
    let GuardObjShape {
        val: parent,
        shape_id,
        min_inline_cap,
        ..
    } = guard.op
    else {
        return None;
    };
    let Construct {
        callee, ref args, ..
    } = inner.op
    else {
        return None;
    };
    let (join, arg) = jump(h, b)?;
    let &[param] = join.params.as_slice() else {
        return None;
    };
    let outer = live(h, join).next()?;
    let Construct {
        callee: other,
        args: ref wrapped,
        ..
    } = outer.op
    else {
        return None;
    };
    let &[head, tail] = wrapped.as_slice() else {
        return None;
    };
    let method = *e
        .lir
        .methods
        .iter()
        .find(|m| m.result == call.val && m.id == list.id && m.shape == 0)?;
    let root = |v: ValId| match e.lir.val_loc[v.0 as usize] {
        Loc::RootSlot(r) => Some(i32::from(r) * 8),
        _ => None,
    };
    // Only the inner pair flows across this single-parameter edge. Even
    // values used solely by a later recovery map must have a valid home.
    if join.id.0 != b.id.0 + 1
        || inner.val != arg
        || args != &[first.val, call.val]
        || other != callee
        || tail != param
        || head == param
        || callee == param
        || [head, callee, parent]
            .iter()
            .any(|&v| path.iter().any(|i| i.val == v))
        || e.lir.block_live_in[join.id.0 as usize]
            .iter()
            .any(|&v| path.iter().any(|i| i.val == v))
        || !matches!(global.op, LoadGlobal)
        || !matches!(g.op,GuardObjShape {val,shape_id,..} if val == global.val && shape_id == plan.global.shape)
        || !matches!(get.op,LoadObjOverflowSlot{obj,ov_slot,..} if obj==g.val && ov_slot==list.recur_slot)
        || shape_id != plan.shape
        || min_inline_cap > list.cap
        || min_inline_cap <= plan.tail
        || !matches!(read.op,LoadObjSlot{obj,slot} if obj==guard.val && slot==plan.tail)
        || !matches!(undef.op, ConstTagged(VAL_ETAG_UNDEFINED))
        || !matches!(&call.op,Call{callee,this_val,args,..} if *callee==get.val && *this_val==undef.val && args==&[read.val])
        || [inner, outer].iter().any(|i| {
            !e.lir
                .pairs
                .iter()
                .any(|site| site.direct_pair(i.val) == Some((plan.ctor, plan.regs)))
        })
    {
        return None;
    }
    Some(Prefix {
        first: first.val,
        list,
        method,
        parent: root(parent)?,
        source: parent,
        ctor: root(callee)?,
        head: root(head)?,
        param: root(param)?,
        result: outer.val,
    })
}

// Only a unary call is active. The first object has already been published.
// A miss charges its visitor as usual and resumes before reading the tail.
const FIRST: i32 = OFF_TMP_OUT - 16;
const SECOND: i32 = OFF_TMP_OUT - 24;

pub(in super::super) fn emit(e: &mut X64Emitter<'_>, p: Method, plan: &Plan) {
    if e.wrap_pair.is_some() { return; }
    let Some(t) = select(e, p, plan) else { return };
    #[cfg(test)]
    EMITTED_COPY_PREFIX.set(true);
    let miss = e.buf.new_label();
    let done = e.buf.new_label();
    e.wrap_pair = Some((t.result, done));
    let mut a = X64Asm::new(&mut e.buf);
    a.mov_mr64(Gpr::Rbp, FIRST, SCR0);
    a.mov_rm64(SCR0, R_ROOTS, t.parent);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    plan.record(&mut a, t.list.cap, miss);
    child(&mut a, plan.tail, miss);
    plan.record(&mut a, t.list.cap, miss);
    a.mov_mr64(Gpr::Rbp, SECOND, SCR2);
    child(&mut a, plan.head, miss);
    plan.record(&mut a, plan.cap, miss);
    a.mov_rr(SCR1, SCR3);
    a.sar_imm(SCR1, 32);
    a.cmp_rm_sib(false, SCR1, R_CAGE, SCR2, OBJ_OFF_PROTO as i32);
    a.jcc(Cc::Ne, miss);
    plan.payload(&mut a, miss);
    a.mov_rm32(SCR2, Gpr::Rbp, SECOND);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(plan.tail));
    plan.second(&mut a, t.list.cap, miss);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(Gpr::Rbp, SECOND, SCR0);
    plan.payload(&mut a, miss);
    // F_SCR1 retains the overflow vector and staged first increment.
    // The pre-evaluated wrapper constructor must still be the same closure.
    a.movq_gpr_xmm(SCR2, F_SCR1);
    a.mov32_rr(SCR2, SCR2);
    a.cmp32_mi_sib(
        R_CAGE,
        SCR2,
        SVA_OFF_LEN as i32,
        i32::from(t.list.visit_slot.max(t.list.recur_slot)),
    );
    a.jcc(Cc::Be, miss);
    a.mov_rm64(SCR0, R_ROOTS, t.ctor);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, slot(plan.global.slot));
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.cmp_rm_sib(false, SCR0, R_CAGE, SCR2, slot(t.list.visit_slot));
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(t.list.recur_slot));
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    t.method.closure(&mut a, miss);
    t.method.check_entry(&mut a, miss, 2);
    a.lea(SCR0, R_FP, 3 * SIZE_CALL_FRAME as i32);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
    a.jcc(Cc::Ae, miss);
    a.movzx_rm16(SCR1, R_FP, FP_OFF_NUM_REGS as i32);
    a.mov_rm64(SCR0, R_FP, FP_OFF_REGS as i32);
    a.lea_sib(
        SCR0,
        SCR0,
        SCR1,
        8,
        8 * (i32::from(t.method.regs) + i32::from(p.regs) + i32::from(plan.regs)),
    );
    a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
    a.jcc(Cc::A, miss);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
    a.lea(SCR0, SCR0, 16 * i32::from(plan.roots));
    a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
    a.jcc(Cc::A, miss);
    // One visitor, eight calls in the helper, two final constructors.
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 11);
    a.jcc(Cc::Be, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR0, SCR0, 224);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    a.mov_rm64(SCR0, R_ROOTS, t.head);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.movq_gpr_xmm(SCR0, F_SCR1);
    a.sar_imm(SCR0, 32);
    a.mov_ri32(SCR1, 16);
    a.add32_rr(SCR0, SCR1);
    a.jcc(Cc::O, miss);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, slot(t.list.count), SCR0);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov_ri64(SCR1, u64::from(SV_EMPTY_BITS) * 0x100000001);
    for off in (0..192).step_by(32) {
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off, Gpr::Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 8, SCR3);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 24, SCR1);
    }
    a.mov_rm64(SCR0, Gpr::Rbp, SECOND);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 16, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 48, SCR0);
    a.lea(SCR1, SCR2, 32);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 80, SCR1);
    a.mov_ri32(SCR1, SmallValue::NULL.0 as i32);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 84, SCR1);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 112, SCR2);
    a.mov_rm32(SCR1, Gpr::Rbp, FIRST);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 144, SCR1);
    a.mov_rm32(SCR1, R_ROOTS, t.head);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 176, SCR1);
    for off in [96, 128, 160] {
        a.lea(SCR1, SCR2, off - 32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, off + 20, SCR1);
    }
    a.lea(SCR0, SCR2, 192);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, 11);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.lea(SCR0, SCR2, 128);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_mr64(R_ROOTS, t.param, SCR0);
    a.lea(SCR0, SCR0, 32);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    a.jmp(done);
    a.buf.bind(miss);
    a.mov_rm64(SCR0, Gpr::Rbp, FIRST);
}
