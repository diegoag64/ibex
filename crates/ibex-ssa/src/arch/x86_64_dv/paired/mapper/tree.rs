//! @ref LLP 0032.002#2.2 — verify both arms of a recursive map before walking it privately.
use super::*;
use crate::arch::x86_64_baseline::access::pairs::Site;
pub(super) mod walk;

#[derive(Clone, Debug)]
pub(super) struct Tree {
    visit: Method,
    visit_slot: u16,
    list: Method,
    list_slot: u16,
    pair: Site,
    ctor: u32,
    regs: u16,
    roots: u16,
}

fn edge<'a>(h: &'a HirFunction, from: &HirBlock, v: ValId) -> Option<(&'a HirBlock, ValId)> {
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &from.term
    else {
        return None;
    };
    let to = &h.blocks[target.0 as usize];
    let [param] = to.params.as_slice() else {
        return None;
    };
    (args == &[v]).then_some((to, *param))
}

impl Plan {
    fn global_guard(&self, g: &HirInst, check: &HirInst) -> bool {
        matches!(g.op, LoadGlobal)
            && matches!(check.op,GuardObjShape{val,shape_id,min_inline_cap,..} if val==g.val && shape_id==self.global.shape && min_inline_cap<=self.global.cap)
    }

    fn field(&self, val: ValId, guard: &HirInst, read: &HirInst, k: u16) -> bool {
        matches!(guard.op,GuardObjShape{val:v,shape_id,min_inline_cap,..} if v==val && shape_id==self.shape && min_inline_cap>k && min_inline_cap<=4)
            && matches!(read.op,LoadObjSlot{obj,slot} if obj==guard.val && slot==k)
    }

    // Both arms end with the same two operations. Map the first element
    // of a nonempty suffix and call the list function on the rest.
    fn suffix(
        &self,
        h: &HirFunction,
        branch: Branch,
        inputs: [ValId; 5],
    ) -> Option<(u16, u16, ValId, ValId, ValId, ValId)> {
        let [map, parent, head, tail, ctor] = inputs;
        let empty = &h.blocks[branch.no];
        let full = &h.blocks[branch.yes];
        let ops = live(h, full).collect::<Vec<_>>();
        let ops = if parent == ctor {
            &ops[..]
        } else {
            ops.get(3..)?
        };
        let [
            f,
            guard,
            left,
            u,
            visit,
            g,
            c,
            s,
            again,
            right,
            v,
            list,
            inner,
        ] = ops
        else {
            return None;
        };
        let call = |op: &HirInst, fun: &HirInst, undef: &HirInst, arg: &HirInst| {
            matches!(undef.op, ConstTagged(VAL_ETAG_UNDEFINED))
                && matches!(&op.op,Call{callee,this_val,args,..} if *callee==fun.val && *this_val==undef.val && args==&[map,arg.val])
        };
        let (join, param) = edge(h, full, inner.val)?;
        let e = live(h, empty).collect::<Vec<_>>();
        let [nil] = e.as_slice() else { return None };
        let (other, _) = edge(h, empty, nil.val)?;
        let out = live(h, join).collect::<Vec<_>>();
        let [outer] = out.as_slice() else { return None };
        if !matches!(nil.op, ConstTagged(VAL_ETAG_NULL))
            || other.id != join.id
            || !self.field(tail, guard, left, 0)
            || !call(visit, f, u, left)
            || !self.global_guard(g, c)
            || !self.field(tail, again, right, 1)
            || !call(list, s, v, right)
            || !construct(inner, ctor, visit.val, list.val)
            || !construct(outer, parent, head, param)
            || !returns(h, join, outer.val)
        {
            return None;
        }
        let LoadObjOverflowSlot { obj, .. } = h.inst(ctor).op else {
            return None;
        };
        Some((
            slot_of(f, obj)?,
            slot_of(s, c.val)?,
            visit.val,
            list.val,
            inner.val,
            outer.val,
        ))
    }
}

fn slot_of(read: &HirInst, base: ValId) -> Option<u16> {
    match read.op {
        LoadObjOverflowSlot { obj, ov_slot, .. } if obj == base => Some(ov_slot),
        _ => None,
    }
}

fn construct(op: &HirInst, f: ValId, a: ValId, b: ValId) -> bool {
    matches!(&op.op,Construct{callee,args,..} if *callee==f && args==&[a,b])
}

fn split(b: &HirBlock, tail: ValId, nil: &HirInst, cmp: &HirInst) -> Option<Branch> {
    let s = Branch::select(b)?;
    (matches!(nil.op, ConstTagged(VAL_ETAG_NULL))
        && matches!(cmp.op,TaggedStrictNeq{a,b} if a==tail && b==nil.val)
        && s.cond == cmp.val)
        .then_some(s)
}

pub(super) fn select(vm: &Vm, h: &HirFunction, l: &LirFunction, p: &Plan) -> Option<Tree> {
    if std::env::var_os("IBEX_JIT_NO_MAP_TREE").is_some() || l.pairs.len() < 2 {
        return None;
    }
    let entry = &h.blocks[0];
    let mut it = live(h, entry);
    let (map, input) = (it.next()?.val, it.next()?.val);
    let body = &h.blocks[Branch::select(entry)?.yes];
    let ops = live(h, body).collect::<Vec<_>>();
    let [g, check, f, record, head, tail, nil, cmp] = ops.as_slice() else {
        return None;
    };
    if !p.global_guard(g, check)
        || slot_of(f, check.val)? != p.global.slot
        || !p.field(input, record, head, 0)
        || !p.field(input, record, tail, 1)
    {
        return None;
    }
    let (visit_slot, list_slot, v, s, first, last) = p.suffix(
        h,
        split(body, tail.val, nil, cmp)?,
        [map, f.val, head.val, tail.val, f.val],
    )?;
    let method = |val| {
        l.methods
            .iter()
            .copied()
            .find(|m| m.result == val && m.module == p.module && m.shape == 0)
    };
    let visit = method(v)?;
    let list = method(s)?;
    if visit.id != p.id || list.id == visit.id {
        return None;
    }
    let pair = *l.pairs.iter().find(|s| s.direct_pair(first).is_some())?;
    let (ctor, regs) = pair.direct_pair(first)?;
    if !l
        .pairs
        .iter()
        .any(|s| s.direct_pair(last) == Some((ctor, regs)))
    {
        return None;
    }
    let image = vm.modules.get(p.module as usize)?;
    let view = image.view();
    let meta = view.function_meta(list.id)?;
    if meta.num_params != 2
        || meta.exc_count != 0
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.code_len > 192
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let ops = ibex_bc::decode::decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &ops) {
        return None;
    }
    let snap = leaf::list::feedback(vm, p.module, list.id, p.global, p.shape, &ops)?;
    let mut cfg = crate::CompileConfig::default();
    cfg.build.skip_profitability = true;
    cfg.build.despec_pcs = image.jit_despec_pcs.get(list.id as usize)?.clone();
    let (helper, layout) = crate::build_and_opt_lir(&view, list.id, &snap, &cfg).ok()?;
    let tree = Tree {
        visit,
        visit_slot,
        list,
        list_slot,
        pair,
        ctor,
        regs,
        roots: layout.num_root_slots.max(p.roots),
    };
    tree.helper(p, &helper)?;
    Some(tree)
}

impl Tree {
    fn helper(&self, p: &Plan, h: &HirFunction) -> Option<()> {
        if h.has_exc_handlers
            || h.entry_bc_pc != 0
            || h.overflow_caps.contains_key(&p.shape)
            || h.overflow_caps.get(&p.global.shape).copied() != Some(u32::from(p.global.cap))
        {
            return None;
        }
        let entry = &h.blocks[0];
        let start = live(h, entry).collect::<Vec<_>>();
        let [map, input, nil, cmp] = start.as_slice() else {
            return None;
        };
        let branch = split(entry, input.val, nil, cmp)?;
        let end = &h.blocks[branch.no];
        let ops = live(h, end).collect::<Vec<_>>();
        let [null] = ops.as_slice() else { return None };
        if !matches!(map.op, EntryReg(0))
            || !matches!(input.op, EntryReg(1))
            || !matches!(null.op, ConstTagged(VAL_ETAG_NULL))
            || !returns(h, end, null.val)
        {
            return None;
        }
        let b = &h.blocks[branch.yes];
        let ops = live(h, b).collect::<Vec<_>>();
        let [g, c, first, f, guard, left, u, call, again, tail, nil, cmp] = ops.as_slice() else {
            return None;
        };
        if !p.global_guard(g, c)
            || slot_of(first, c.val)? != p.global.slot
            || slot_of(f, c.val)? != self.visit_slot
            || !p.field(input.val, guard, left, 0)
            || !matches!(u.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !matches!(&call.op,Call{callee,this_val,args,..} if *callee==f.val && *this_val==u.val && args==&[map.val,left.val])
            || !p.field(input.val, again, tail, 1)
        {
            return None;
        }
        let split = split(b, tail.val, nil, cmp)?;
        let body = &h.blocks[split.yes];
        let mut it = live(h, body);
        let (g, c, ctor) = (it.next()?, it.next()?, it.next()?);
        if !p.global_guard(g, c) || slot_of(ctor, c.val)? != p.global.slot {
            return None;
        }
        let (v, s, ..) = p.suffix(h, split, [map.val, first.val, call.val, tail.val, ctor.val])?;
        (v == self.visit_slot && s == self.list_slot).then_some(())
    }
}
