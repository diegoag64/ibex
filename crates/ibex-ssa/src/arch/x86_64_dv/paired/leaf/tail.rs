//! @ref LLP 0032.002#2.4 — continue a successful copy through a second terminal element.
use super::*;

pub(super) struct Tail {
    pub(super) frame: Option<list::frame::Slots>,
    list: i32,
    pub(super) cap: u16,
    method: Method,
    pub(super) binding: u16,
    pub(super) visitor: u16,
    count: u16,
}

pub(super) fn select(
    h: &HirFunction,
    l: &LirFunction,
    p: Method,
    plan: &Plan,
    first_call: Option<ValId>,
) -> Option<Tail> {
    if h.has_exc_handlers
        || h.entry_bc_pc != 0
        || h.fn_id == p.id
        || l.num_root_slots > plan.roots
        || std::env::var_os("IBEX_JIT_NO_COPY_TAIL").is_some()
    {
        return None;
    }
    let count = plan.count?;
    let entry = h.blocks.first()?;
    let enter = Branch::select(entry)?;
    let start = live(h, entry).collect::<Vec<_>>();
    let [arg, zero, test] = &start[..] else {
        return None;
    };
    let nil = |i: &HirInst| matches!(i.op, ConstTagged(VAL_ETAG_NULL));
    let nonnull = |test: &HirInst, val, zero, cond| {
        test.val == cond && matches!(test.op,TaggedStrictNeq{a,b} if a==val && b==zero)
    };
    let Loc::RootSlot(list) = l.val_loc[arg.val.0 as usize] else {
        return None;
    };
    if !matches!(arg.op, EntryReg(0)) || !nil(zero) || !nonnull(test, arg.val, zero.val, enter.cond)
    {
        return None;
    }
    let empty = &h.blocks[enter.no];
    let (end, null) = jump(h, empty)?;
    let empty_path = live(h, empty).collect::<Vec<_>>();
    let [value] = &empty_path[..] else {
        return None;
    };
    let &[result] = end.params.as_slice() else {
        return None;
    };
    if value.val != null
        || !nil(value)
        || live(h, end).next().is_some()
        || !matches!(end.term,Terminator::Return(v) if v==result)
    {
        return None;
    }

    let block = &h.blocks[enter.yes];
    let split = Branch::select(block)?;
    // The constructor and visitor are loaded before the first call. The
    // counter write may not replace either binding.
    let head = live(h, block).collect::<Vec<_>>();
    let [
        base,
        g,
        ctor,
        callee,
        guard,
        item,
        u,
        first,
        again,
        link,
        null,
        cmp,
    ] = &head[..]
    else {
        return None;
    };
    let global = |base: &HirInst, g: &HirInst| {
        matches!(base.op, LoadGlobal)
            && matches!(g.op,GuardObjShape{val,shape_id,..} if val==base.val && shape_id==plan.global.shape)
    };
    let load = |g: &HirInst, i: &HirInst| match i.op {
        LoadObjOverflowSlot { obj, ov_slot, .. } if obj == g.val => Some(ov_slot),
        _ => None,
    };
    let field = |input, g: &HirInst, i: &HirInst, slot: u16| {
        let GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } = g.op
        else {
            return None;
        };
        (input == val
            && shape_id == plan.shape
            && slot < min_inline_cap
            && matches!(i.op,LoadObjSlot{obj,slot:k} if obj==g.val && slot==k))
        .then_some(min_inline_cap)
    };
    let call = |c: &HirInst, u: &HirInst, item: &HirInst, i: &HirInst| {
        matches!(u.op, ConstTagged(VAL_ETAG_UNDEFINED))
            && matches!(&i.op,Call{callee,this_val,args,..} if *callee==c.val && *this_val==u.val && args==&[item.val])
    };
    let binding = load(g, callee)?;
    if first_call.is_some_and(|v| v != first.val)
        || !global(base, g)
        || h.overflow_caps.get(&plan.global.shape).copied() != Some(u32::from(plan.global.cap))
        || load(g, ctor)? != plan.global.slot
        || binding == count
        || !call(callee, u, item, first)
        || !nil(null)
        || !nonnull(cmp, link.val, null.val, split.cond)
        || h.overflow_caps.contains_key(&plan.shape)
    {
        return None;
    }
    let cap = field(arg.val, guard, item, plan.head)?.max(field(arg.val, again, link, plan.tail)?);

    // The taken edge reads the same two bindings again, visits the next
    // element, then applies this function to the remaining list.
    let more = &h.blocks[split.yes];
    let body = live(h, more).collect::<Vec<_>>();
    let [
        base2,
        global2,
        inner,
        visitor,
        read,
        element,
        undef,
        second,
        base3,
        global3,
        recur,
        read_tail,
        rest,
        receiver,
        last,
        node,
    ] = &body[..]
    else {
        return None;
    };
    let next = load(global3, recur)?;
    let cap = cap
        .max(field(link.val, read, element, plan.head)?)
        .max(field(link.val, read_tail, rest, plan.tail)?);
    let alloc = |i: &HirInst, ctor: &HirInst, a, base2| matches!(&i.op,Construct{callee,args,..} if *callee==ctor.val && args==&[a,base2]);
    if !global(base2, global2)
        || load(global2, inner)? != plan.global.slot
        || load(global2, visitor)? != binding
        || !call(visitor, undef, element, second)
        || !global(base3, global3)
        || next == count
        || !call(recur, receiver, rest, last)
        || !alloc(node, inner, second.val, last.val)
    {
        return None;
    }
    // The first call reserved enough room for both later calls, which
    // execute in sequence. Check the null call against that reservation.
    let method = *l
        .methods
        .iter()
        .find(|m| m.result == last.val && m.id == h.fn_id && m.shape == 0 && m.regs <= p.regs)?;
    // Both constructors have the same proven target as the leaf. The
    // only continuation after building the list is its return.
    let (join, child) = jump(h, more)?;
    let &[tail] = join.params.as_slice() else {
        return None;
    };
    let finish = live(h, join).collect::<Vec<_>>();
    let [outer] = &finish[..] else { return None };
    let (ret, output) = jump(h, join)?;
    if child != node.val
        || !alloc(outer, ctor, first.val, tail)
        || ret.id != end.id
        || output != outer.val
    {
        return None;
    }
    if first_call.is_none() {
        // A whole-list copy also admits the path that ends after one visit.
        let empty = &h.blocks[split.no];
        let (target, value) = jump(h, empty)?;
        let mut path = live(h, empty);
        let null = path.next()?;
        if target.id != join.id || null.val != value || !nil(null) || path.next().is_some() {
            return None;
        }
    }
    let frame = if first_call.is_none() {
        list::frame::Slots::select(h, [arg, ctor, first, link, inner, second])
    } else {
        None
    };
    Some(Tail {
        frame,
        list: i32::from(list) * 8,
        cap,
        method,
        binding: next,
        visitor: binding,
        count,
    })
}

// Only entered after the first leaf has constructed its result. On any
// miss finish that call normally and let the caller evaluate the tail.
pub(super) fn emit(e: &mut X64Emitter<'_>, p: Method, plan: &Plan) {
    let Some(t) = select(e.hir, e.lir, p, plan, Some(p.result)) else {
        return;
    };
    #[cfg(test)]
    EMITTED_COPY_TAIL.set(true);
    let mut a = X64Asm::new(&mut e.buf);
    let miss = a.buf.new_label();
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    // The list remains rooted for the caller's original tail read.
    a.mov_rm64(SCR0, R_ROOTS, t.list);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    plan.record(&mut a, t.cap, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(plan.tail));
    plan.second(&mut a, t.cap, miss);
    plan.payload(&mut a, miss);
    // The same closure and two-field constructor were read from the same
    // globals. The only other binding is the recursive null call.
    a.movq_gpr_xmm(SCR2, F_SCR1);
    a.mov32_rr(SCR2, SCR2);
    a.cmp32_mi_sib(R_CAGE, SCR2, SVA_OFF_LEN as i32, i32::from(t.binding));
    a.jcc(Cc::Be, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(t.binding));
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    t.method.closure(&mut a, miss);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
    a.mov_rm64(SCR0, SCR1, t.method.id as i32 * 8);
    a.test_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    // The first constructor has spent its tick. Both copies, the second
    // leaf construction, a null call and two list constructors remain.
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 6);
    a.jcc(Cc::Be, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR1, 128);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::A, miss);
    a.movq_gpr_xmm(SCR0, F_SCR1);
    a.sar_imm(SCR0, 32);
    a.mov_ri32(SCR1, 8);
    a.add32_rr(SCR0, SCR1);
    a.jcc(Cc::O, miss);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, slot(t.count), SCR0);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    for off in [0, 32, 64] {
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off, Gpr::Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 8, SCR3);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 24, SCR0);
    }
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64_sib(R_CAGE, SCR2, 1, 16, SCR0);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 48, SCR2);
    a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 52, SCR0);
    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 80, SCR0);
    a.lea(SCR0, SCR2, 32);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 84, SCR0);
    a.lea(SCR0, SCR2, 96);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR0, 6);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.lea(SCR0, SCR2, 64);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_rm64(SCR1, Gpr::Rbp, crate::arch::x86_64::OFF_OUT_RET);
    a.mov_mr64(SCR1, 0, SCR0);
    a.xor32_rr(SCR0, SCR0);
    e.emit_epilogue_return_eax();
    let mut a = X64Asm::new(&mut e.buf);
    a.buf.bind(miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
}
