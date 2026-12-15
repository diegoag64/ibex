//! @ref LLP 0032.002#2.4 — finish a terminal record copy at a verified direct call.
mod entry;
pub(in crate::arch) use entry::Visit;
#[cfg(test)]
pub(in crate::arch) use entry::{EMITTED as EMITTED_VISITOR_ENTRY, COPIED as EMITTED_VISIT_COPY};
pub(super) mod list;
mod replay;
mod traversal;
mod tail;
use super::*;
use crate::{
    arch::{x86_64::F_SCR1, x86_64_baseline::access::pairs::Site, x86_64_slots::global},
    hir::NumBinOp,
};
use ibex_value::SmallValue;

// Only the last sibling can enter the bounded copy before its prologue.
#[derive(Clone, Copy)]
pub(in crate::arch) struct Entries {
    public: Label,
    child: Label,
    last: Label,
    replay: Option<u16>,
    traversal: Option<Label>,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub(super) module: u32,
    pub(super) bytes: std::sync::Weak<[u8]>,
    pub(in crate::arch) id: u32,
    roots: u16,
    global: Global,
    count: Option<u16>,
    instance: InstanceSite,
    shape: u32,
    cap: u16,
    head: u16,
    tail: u16,
    index: u16,
    site: Site,
    ctor: u32,
    regs: u16,
    list: Option<list::List>,
}

impl Plan {
    pub(crate) fn for_caller(
        vm: &Vm,
        module: u32,
        h: &HirFunction,
        lir: &LirFunction,
    ) -> Option<Box<Self>> {
        let eligible = |id| {
            lir.methods.iter().any(|m| {
                m.shape == 0
                    && m.id == id
                    && matches!(&h.inst(m.result).op, Call { args, .. } if args.len() == 1)
            })
        };
        if lir.methods.is_empty() || std::env::var_os("IBEX_JIT_NO_LEAF_COPY").is_some() {
            return None;
        }
        if !lir.instances.is_empty()
            && !lir.pairs.is_empty()
            && eligible(h.fn_id)
            && let Some(mut plan) = Self::select(vm, module, h, lir)
        {
            plan.list = list::select(vm, h, lir, &plan);
            return Some(Box::new(plan));
        }
        let plan = vm
            .jit_engine_state
            .as_ref()?
            .downcast_ref::<JitEngine>()?
            .paired
            .leaf_copy
            .as_ref()?;
        (module == plan.module
            && h.fn_id != plan.id
            && eligible(plan.id)
            && std::sync::Arc::ptr_eq(
                &plan.bytes.upgrade()?,
                &vm.modules.get(module as usize)?.bytes,
            ))
        .then(|| plan.clone())
    }

    fn select(vm: &Vm, module: u32, h: &HirFunction, lir: &LirFunction) -> Option<Self> {
        if h.has_exc_handlers || h.entry_bc_pc != 0 {
            return None;
        }
        let entry = h.blocks.first()?;
        let first = Branch::select(entry)?;
        let instance = *lir.instances.iter().find(|i| i.result == first.cond)?;
        let mut start = live(h, entry);
        let arg = start.next()?;
        let inst = start.next_back()?;
        let read = start.next_back()?;
        let guard = start.next_back()?;
        let (mut global, lhs) = test(h, [start.next_back()?, guard, read, inst], first.cond)?;
        let other = &h.blocks[first.no];
        if !matches!(arg.op, EntryReg(0))
            || lhs != arg.val
            || !global.overflow
            || live(h, other).next().is_some()
            || !matches!(other.term, Terminator::Return(v) if v == lhs)
        {
            return None;
        }
        let count = counter(start, global)?;
        let body = &h.blocks[first.yes];
        let split = Branch::select(body)?;
        let mut it = live(h, body);
        let (base, g, ctor) = (it.next()?, it.next()?, it.next()?);
        let (receiver, key, link) = (it.next()?, it.next()?, it.next()?);
        let (nil, cmp) = (it.next()?, it.next()?);
        let GuardObjShape {
            val,
            shape_id: shape,
            min_inline_cap: cap,
            ..
        } = receiver.op
        else {
            return None;
        };
        let slot = |i: &HirInst| match i.op {
            LoadObjSlot { obj, slot } if obj == receiver.val && slot < cap => Some(slot),
            _ => None,
        };
        let (head, tail) = (slot(key)?, slot(link)?);
        if it.next().is_some()
            || val != lhs
            || h.overflow_caps.contains_key(&shape)
            || !matches!(base.op, LoadGlobal)
            || !matches!(g.op, GuardObjShape { val, shape_id, .. } if val == base.val && shape_id == global.shape)
            || !matches!(ctor.op, LoadObjOverflowSlot { obj, ov_slot, .. } if obj == g.val && ov_slot == global.slot)
            || !matches!(nil.op, ConstTagged(VAL_ETAG_NULL))
            || !matches!(cmp.op, TaggedStrictNeq { a, b } if a == link.val && b == nil.val)
            || cmp.val != split.cond
        {
            return None;
        }
        let (join, empty) = jump(h, &h.blocks[split.no])?;
        let mut path = live(h, &h.blocks[split.no]);
        let null = path.next()?;
        if path.next().is_some()
            || null.val != empty
            || !matches!(null.op, ConstTagged(VAL_ETAG_NULL))
        {
            return None;
        }
        let &[second] = join.params.as_slice() else {
            return None;
        };
        let mut after = live(h, join);
        let alloc = after.next()?;
        if !matches!(&alloc.op, Construct { callee, args, .. } if *callee == ctor.val && args == &[key.val, second])
        {
            return None;
        }
        let (site, id, regs) = lir.pairs.iter().find_map(|s| {
            let (id, regs) = s.direct_pair(alloc.val)?;
            Some((*s, id, regs))
        })?;
        let (again, array) = (after.next()?, after.next()?);
        if !matches!(again.op, GuardObjShape { val, shape_id, min_inline_cap, .. }
            if val == lhs && shape_id == shape && min_inline_cap <= cap && head < min_inline_cap)
            || !matches!(array.op, LoadObjSlot { obj, slot } if obj == again.val && slot == head)
        {
            return None;
        }
        let index = finish(h, join, after, array.val, alloc.val)?;
        // A read cache reused by a write cannot establish that the
        // counter is writable. Require independent sites for this proof.
        let view = vm.modules.get(module as usize)?.view();
        let code = view.function_code(&view.function_meta(h.fn_id)?)?;
        let ops = ibex_bc::decode::decode_all(code).ok()?;
        if !ibex_bc::decode::distinct_inline_caches(code, &ops) {
            return None;
        }
        global.cap = u16::try_from(*h.overflow_caps.get(&global.shape)?).ok()?;
        Some(Self {
            module,
            bytes: std::sync::Arc::downgrade(&vm.modules.get(module as usize)?.bytes),
            id: h.fn_id,
            roots: lir.num_root_slots,
            global,
            count,
            instance,
            shape,
            cap,
            head,
            tail,
            index,
            site,
            ctor: id,
            list: None,
            regs,
        })
    }
}

fn jump<'a>(h: &'a HirFunction, block: &HirBlock) -> Option<(&'a HirBlock, ValId)> {
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &block.term
    else {
        return None;
    };
    let &[v] = args.as_slice() else { return None };
    Some((&h.blocks[target.0 as usize], v))
}

// Only an optional ++ of a different own data slot may precede the test.
fn counter<'a>(mut it: impl Iterator<Item = &'a HirInst>, global: Global) -> Option<Option<u16>> {
    let Some(base) = it.next() else {
        return Some(None);
    };
    let (guard, read, one) = (it.next()?, it.next()?, it.next()?);
    let (num, add, boxed, store) = (it.next()?, it.next()?, it.next()?, it.next()?);
    let LoadObjOverflowSlot { obj, ov_slot, .. } = read.op else {
        return None;
    };
    (it.next().is_none() && matches!(base.op, LoadGlobal)
        && matches!(guard.op, GuardObjShape { val, shape_id, .. } if val == base.val && shape_id == global.shape)
        && obj == guard.val && ov_slot != global.slot
        && matches!(one.op, ConstF64(n) if n == 1.0f64.to_bits())
        && matches!(num.op, GuardNum { val, .. } if val == read.val)
        && matches!(add.op, F64Bin { op: NumBinOp::Add, a, b } if a == num.val && b == one.val)
        && matches!(boxed.op, BoxF64(v) if v == add.val)
        && matches!(store.op, StoreObjOverflowSlot { obj: o, ov_slot: k, val, .. } if o == obj && k == ov_slot && val == boxed.val))
        .then_some(Some(ov_slot))
}

// Follow the zero-iteration edge only. The fresh constructor cannot change
// the input, so the second checked field read can use the first packed value.
fn finish<'a>(
    h: &HirFunction,
    join: &HirBlock,
    mut it: impl Iterator<Item = &'a HirInst>,
    array: ValId,
    result: ValId,
) -> Option<u16> {
    // A previous increment can supply the index constant through CSE.
    let key = match it.next()? {
        HirInst {
            op: ConstF64(_), ..
        } => it.next()?,
        key => key,
    };
    let BoxF64(raw) = key.op else { return None };
    let ConstF64(bits) = h.inst(raw).op else {
        return None;
    };
    let n = f64::from_bits(bits);
    let index = n as u16;
    let read = it.next()?;
    if n != f64::from(index)
        || !matches!(read.op, GetByVal { obj, key: k, .. } if obj == array && k == key.val)
        || !it.all(|i| matches!(i.op, ConstTagged(_) | ConstF64(_) | LoadGlobal))
    {
        return None;
    }
    let (header, input) = jump(h, join)?;
    let &[cursor] = header.params.as_slice() else {
        return None;
    };
    let branch = Branch::forward(header)?;
    let mut ops = live(h, header);
    let cmp = ops.next()?;
    let ret = &h.blocks[branch.no];
    (input == read.val && ops.next().is_none() && cmp.val == branch.cond
        && matches!(cmp.op, TaggedStrictNeq { a, b } if a == cursor && matches!(h.inst(b).op, ConstTagged(VAL_ETAG_NULL)))
        && live(h, ret).next().is_none() && matches!(ret.term, Terminator::Return(v) if v == result))
        .then_some(index)
}

pub(super) fn emit(e: &mut X64Emitter<'_>, p: Method, input: ValId, hit: Label) {
    let Some(plan) = e.lir.leaf_copy.as_deref() else {
        return;
    };
    if plan.id != p.id {
        if let Some(list) = plan.list.filter(|l| l.id == p.id && plan.id == e.hir.fn_id) {
            list.emit(e, plan, p, input, hit);
        }
        return;
    };
    let retry = e.buf.new_label();
    let restore = e.buf.new_label();
    let ready = e.buf.new_label();
    let primitive = e.buf.new_label();
    e.load_gp(SCR0, input);
    let mut a = X64Asm::new(&mut e.buf);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, ready);
    plan.fields(&mut a, retry);
    a.buf.bind(ready);
    p.prepare(&mut a, retry, None);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
    a.lea(SCR0, SCR0, i32::from(plan.roots) * 8);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
    a.jcc(Cc::A, retry);
    a.lea(SCR0, SCR2, SIZE_CALL_FRAME as i32);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
    a.jcc(Cc::Ae, retry);
    a.lea(SCR0, SCR3, (i32::from(p.regs) + i32::from(plan.regs)) * 8);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
    a.jcc(Cc::A, retry);
    plan.globals(&mut a, restore);
    e.load_gp(SCR0, input);
    let mut a = X64Asm::new(&mut e.buf);
    let miss = InstanceSite::emit(
        &[plan.instance],
        &mut a,
        plan.instance.result,
        primitive,
        restore,
    )
    .unwrap();
    if e.visitor_copy.as_ref().is_some_and(|v| v.call == p.result)
        && let Some(visit) = e.visitor_copy.take()
    {
        visit.emit(e, plan, p, [restore, primitive, hit]);
    }
    plan.construct(&mut X64Asm::new(&mut e.buf), restore);
    list::prefix::emit(e, p, plan);
    tail::emit(e, p, plan);
    let mut a = X64Asm::new(&mut e.buf);
    a.buf.bind(primitive);
    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
    if let Some(k) = plan.count {
        a.movq_gpr_xmm(SCR1, F_SCR1);
        a.mov32_rr(SCR2, SCR1);
        a.sar_imm(SCR1, 32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, slot(k), SCR1);
    }
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.xor32_rr(SCR0, SCR0);
    a.jmp(hit);
    a.buf.bind(miss);
    a.buf.bind(restore);
    a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
    a.buf.bind(retry);
}

fn field(n: u16) -> i32 {
    OBJ_OFF_SLOTS as i32 + 4 * i32::from(n)
}

fn child(a: &mut X64Asm<'_>, k: u16, miss: Label) {
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(k));
    a.test32_ri(SCR2, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
}

impl Plan {
    // The second list node must end the chain and hold a direct
    // instance of the same constructor. SCR3 carries its prototype.
    fn second(&self, a: &mut X64Asm<'_>, cap: u16, miss: Label) {
        a.test32_ri(SCR2, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        self.record(a, cap, miss);
        a.cmp32_mi_sib(R_CAGE, SCR2, field(self.tail), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        child(a, self.head, miss);
        self.record(a, self.cap, miss);
        a.mov_rr(SCR1, SCR3);
        a.sar_imm(SCR1, 32);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR2, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, miss);
    }

    // Reject a nonterminal input before probing the call's resource bounds.
    // The array index must be an own value, never a hole or descriptor.
    fn fields(&self, a: &mut X64Asm<'_>, retry: Label) {
        a.mov32_rr(SCR2, SCR0);
        self.record(a, self.cap, retry);
        self.payload(a, retry);
    }

    fn record(&self, a: &mut X64Asm<'_>, cap: u16, retry: Label) {
        if !global::compact(a, [R_CAGE, SCR2, SCR1], self.shape, cap, retry, retry) {
            a.cmp8_mi_sib(R_CAGE, SCR2, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, retry);
            a.cmp32_mi_sib(R_CAGE, SCR2, 4, self.shape as i32);
            a.jcc(Cc::Ne, retry);
            a.cmp32_mi_sib(R_CAGE, SCR2, 0, i32::from(cap) << 16);
            a.jcc(Cc::B, retry);
        }
    }

    fn payload(&self, a: &mut X64Asm<'_>, retry: Label) {
        self.payload_or(a, retry, retry);
    }

    fn payload_or(&self, a: &mut X64Asm<'_>, retry: Label, nonempty: Label) {
        a.cmp32_mi_sib(R_CAGE, SCR2, field(self.tail), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, nonempty);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, field(self.head));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, retry);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, retry);
        self.array_storage(a, retry);
        a.cmp32_mi_sib(R_CAGE, SCR2, slot(self.index), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, retry);
        a.mov_ri64(SCR1, u64::from(SmallValue::NULL.0) << 32);
        a.or_rr(SCR0, SCR1);
        a.movq_xmm_gpr(F_SCR0, SCR0);
    }

    fn array_storage(&self, a: &mut X64Asm<'_>, retry: Label) {
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.and32_ri(SCR1, 0xffff00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        a.cmp32_ri(
            SCR1,
            i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
        );
        let packed = a.buf.new_label();
        a.jcc(Cc::E, packed);
        a.cmp32_ri(
            SCR1,
            i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::HoleyValues as i32) << 16),
        );
        a.jcc(Cc::Ne, retry);
        a.buf.bind(packed);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, i32::from(self.index));
        a.jcc(Cc::Be, retry);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, retry);
        a.cmp32_mi_sib(R_CAGE, SCR2, SVA_OFF_LEN as i32, i32::from(self.index));
        a.jcc(Cc::Be, retry);
    }

    // Stage both the increment and its destination until all guards have passed.
    fn globals(&self, a: &mut X64Asm<'_>, restore: Label) {
        let max_slot = self.global.slot.max(self.count.unwrap_or(0));
        global_slots(a, self.global.shape, self.global.cap, max_slot, restore);
        self.checked_globals(a, restore);
    }

    fn checked_globals(&self, a: &mut X64Asm<'_>, restore: Label) {
        if let Some(k) = self.count {
            const {
                assert!(SV_TAG_MASK == 7);
            }
            a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(k));
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, restore);
            a.mov_ri32(SCR1, 8);
            a.add32_rr(SCR0, SCR1);
            a.jcc(Cc::O, restore);
            a.shl_imm(SCR0, 32);
            a.or_rr(SCR0, Gpr::Rdi);
            a.movq_xmm_gpr(F_SCR1, SCR0);
        }
        a.mov_rm32_sib(SCR2, R_CAGE, Gpr::Rdi, 1, slot(self.global.slot));
        a.test32_ri(SCR2, SV_TAG_MASK);
        a.jcc(Cc::Ne, restore);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, restore);
    }

    fn guard_constructor(&self, a: &mut X64Asm<'_>, restore: Label) {
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, restore);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, restore);
        a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 1);
        a.jcc(Cc::Ae, restore);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 2);
        a.jcc(Cc::Be, restore);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
        a.mov_rm64(SCR0, SCR1, self.ctor as i32 * 8);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, restore);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(self.global.slot));
        self.site.guard_pair(a, restore);
    }

    fn construct(&self, a: &mut X64Asm<'_>, restore: Label) {
        self.guard_constructor(a, restore);
        const {
            assert!(ibex_heap::object_size(4) == 32 && SV_TAG_OBJECT == 0 && OBJ_OFF_SLOTS == 16);
        }
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR2, 64);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, restore);
        // No further guards, calls or GC. Publish a fresh, initialized pair.
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 0, Gpr::Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 8, SCR3);
        a.movq_gpr_xmm(SCR1, F_SCR0);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 16, SCR1);
        a.mov_ri64(SCR1, u64::from(SV_EMPTY_BITS) * 0x100000001);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 24, SCR1);
        a.lea(SCR0, SCR2, 32);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR2);
    }
}
