//! @ref LLP 0032.003#2.2 — fixed width rows with a multiplier
//! formed by integer arithmetic on the current destination element.
use super::*;

pub(super) struct Window {
    pub(super) holder: SlotRead,
    inputs: Vec<(ValId, SlotRead)>,
    ops: Vec<(ValId, IntBinOp, ValId, ValId)>,
    input: ValId,
    factor: ValId,
    roots: [ValId; 4],
}

fn field(h: &HirFunction, id: ValId) -> Option<SlotRead> {
    let (obj, slot) = match h.inst(id).op {
        LoadObjSlot { obj, slot }
        | LoadObjSlotI32 {
            obj,
            slot,
            overflow: false,
            ..
        } => (obj, slot),
        _ => return None,
    };
    read(h, obj, slot)
}

pub(super) fn select(h: &HirFunction, l: &LirFunction, bi: usize) -> Option<Plan> {
    let header = &h.blocks[bi];
    let &[index] = header.params.as_slice() else {
        return None;
    };
    if bi == 0
        || h.entry_bc_pc != 0
        || h.has_exc_handlers
        || h.val_ty(index).repr != Repr::F64
        || !l
            .methods
            .iter()
            .any(|m| m.product.is_some_and(|p| !p.single))
    {
        return None;
    }
    let test = live(h, header).last()?;
    let (body, _) = branch(h, header, test)?;
    let body = &h.blocks[body];
    let F64Cmp {
        op: CmpOp::Lt,
        a,
        b,
    } = test.op
    else {
        return None;
    };
    if a != index {
        return None;
    }
    let count = slot(h, b)?;
    let holder = field(h, count.owner)?;
    let Jump {
        target,
        args,
        is_backedge: false,
    } = &body.term
    else {
        return None;
    };
    let &[end] = args.as_slice() else { return None };
    let check = &h.blocks[target.0 as usize];
    let &[key] = check.params.as_slice() else {
        return None;
    };
    let Branch {
        cond,
        else_bb,
        else_args,
        else_backedge: false,
        ..
    } = &check.term
    else {
        return None;
    };
    let back = &h.blocks[else_bb.0 as usize];
    if !else_args.is_empty() || !back.params.is_empty() {
        return None;
    }
    let Jump {
        target,
        args,
        is_backedge: true,
    } = &back.term
    else {
        return None;
    };
    let &[next] = args.as_slice() else {
        return None;
    };
    if *target != header.id || offset(h, next, 1.)? != index {
        return None;
    }
    let mut latch = live(h, back);
    if latch.next()?.val != next
        || !matches!(latch.next()?.op,FuelCheck{target_pc,..} if target_pc==header.bc_pc)
        || latch.next().is_some()
    {
        return None;
    }
    let F64Cmp {
        op: CmpOp::Ge,
        a,
        b: threshold,
    } = h.inst(*cond).op
    else {
        return None;
    };
    let limit = slot(h, threshold)?;
    let GuardNum { val: after, .. } = h.inst(a).op else {
        return None;
    };
    let GetByVal {
        obj: dst,
        key: boxed,
        ..
    } = h.inst(after).op
    else {
        return None;
    };
    if unbox(h, boxed)? != key || !matches!(h.inst(limit.owner).op, LoadGlobal) {
        return None;
    }
    let put = live(h, body).last()?;
    let PutByVal {
        obj,
        key: original,
        val,
        ..
    } = put.op
    else {
        return None;
    };
    if obj != dst || unbox(h, original)? != end {
        return None;
    }
    let TaggedAdd {
        a: old, b: result, ..
    } = h.inst(val).op
    else {
        return None;
    };
    if !matches!(h.inst(old).op,GetByVal{obj,key,..} if obj==dst && key==original) {
        return None;
    }
    let Call {
        callee,
        this_val,
        args,
        ..
    } = &h.inst(result).op
    else {
        return None;
    };
    let method = *l
        .methods
        .iter()
        .find(|m| m.result == result && m.product.is_some())?;
    let p = method.product?;
    let arg = |i: u8| args[i as usize];
    if p.single
        || p.src.arg.is_some()
        || method.shape == 0
        || !number(h, unbox(h, arg(p.i))?, 0.)
        || !number(h, unbox(h, arg(p.carry))?, 0.)
        || unbox(h, arg(p.j))? != index
        || !matches!(h.inst(*callee).op, GetById{obj,..} if obj==*this_val)
    {
        return None;
    }
    let output = arg(p.dst.arg?);
    let len = arg(p.count);
    let I32ToF64(factor) = h.inst(unbox(h, arg(p.factor))?).op else {
        return None;
    };
    let (i, length) = binary(h, end, NumBinOp::Add)?;
    let receiver = |v| {
        field(h, v).is_some_and(|s| {
            s.owner == holder.owner && s.shape == holder.shape && s.slot == holder.slot
        }) && matches!(h.inst(v).op, LoadObjSlot { .. })
    };
    let size = |s: SlotRead| receiver(s.owner) && s.shape == count.shape && s.slot == count.slot;
    if i != index || !receiver(*this_val) || !size(field(h, len)?) || !size(slot(h, length)?) {
        return None;
    }

    // Preserve all root assignments across the successful prefix,
    // including the actual receiver and closure read from the prototype.
    let roots = [old, *this_val, *callee, len];
    let loc = |v: ValId| l.val_loc[v.0 as usize];
    if ![dst, output, holder.owner, limit.owner]
        .into_iter()
        .all(|v| matches!(loc(v), Loc::RootSlot(_)) && l.block_live_in[bi].contains(&v))
        || !roots.iter().all(|&v| matches!(loc(v), Loc::RootSlot(_)))
        || !matches!(loc(index), Loc::FpReg(_) | Loc::FpStack(_))
        || !matches!(loc(key), Loc::FpReg(_) | Loc::FpStack(_))
    {
        return None;
    }
    let ins = || {
        live(h, header)
            .chain(live(h, body))
            .chain(live(h, check))
            .chain(live(h, back))
    };
    for v in roots {
        if ins().filter(|i| loc(i.val) == loc(v)).last()?.val != v {
            return None;
        }
    }
    let here = |v| ins().any(|i| i.val == v);
    if ![
        count.owner,
        b,
        length,
        *this_val,
        len,
        threshold,
        after,
        old,
        *callee,
        result,
    ]
    .into_iter()
    .all(here)
    {
        return None;
    }
    // A row reads its current leading word before writing the n slots.
    // Accept only integer expressions built here, from that word,
    // small integer fields checked once and constant shift distances.
    let mut inputs = vec![];
    let mut ops = vec![];
    let mut input = None;
    let mut get = live(h, body).filter(|i| {
        matches!(
            i.op,
            GetByVal { .. } | GetById { .. } | Call { .. } | TaggedAdd { .. } | PutByVal { .. }
        )
    });
    for v in [old, *callee, result, val, put.val] {
        if get.next()?.val != v {
            return None;
        }
    }
    if get.next().is_some() || !check.insts.contains(&h.inst(after).id) {
        return None;
    }
    let field_guard = |obj: ValId| here(obj) && matches!(h.inst(obj).op, GuardObjShape { .. });
    for inst in ins() {
        let v = inst.val;
        if l.block_live_in[bi].contains(&v)
            || (matches!(loc(v), Loc::RootSlot(_)) && !roots.contains(&v))
        {
            return None;
        }
        match inst.op {
            BoxF64(_) | F64Bin { .. } | F64Cmp { .. } | TaggedIsNullish(_) | I32ToF64(_) => {}
            GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } if [&holder, &limit]
                .iter()
                .any(|s| val == s.owner && s.shape == shape_id && s.cap >= min_inline_cap)
                || (receiver(val)
                    && here(val)
                    && shape_id == count.shape
                    && min_inline_cap <= count.cap) => {}
            LoadObjSlot { obj, .. } if field_guard(obj) && (receiver(v) || v == len) => {}
            LoadObjSlotF64 { obj, .. }
                if field_guard(obj) && [b, length, threshold].contains(&v) => {}
            LoadObjSlotI32 { obj, .. } if field_guard(obj) => {
                let f = field(h, v)?;
                if f.owner != holder.owner && f.owner != limit.owner {
                    return None;
                }
                inputs.push((v, f));
            }
            GuardNumericStorage {
                arr,
                writable: false,
                ..
            } if arr == dst => {}
            GuardNum { val, .. }
                if val == after || matches!(h.inst(val).op,BoxF64(i) if i==index) => {}
            GuardIndex { val, .. }
                if here(val)
                    && matches!(h.inst(val).op,GuardNum{val:x,..} if unbox(h,x)==Some(index)) => {}
            LoadNumericElem { arr, idx, .. }
                if here(arr)
                    && here(idx)
                    && matches!(h.inst(arr).op, GuardNumericStorage { .. })
                    && matches!(h.inst(idx).op, GuardIndex { .. })
                    && h.val_ty(v).repr == Repr::I32
                    && input.is_none() =>
            {
                input = Some(v);
            }
            GuardBounds { idx, len, .. }
                if matches!(h.inst(idx).op,TaggedIsNullish(x) if x==dst)
                    && matches!(h.inst(len).op, ConstI32(1)) => {}
            I32Bin { op, a, b }
                if matches!(op, Add | Sub | Mul | BitAnd | BitOr | BitXor)
                    || (matches!(op, Shl | Shr | UShr) && matches!(h.inst(b).op, ConstI32(_))) =>
            {
                if ![a, b].into_iter().all(|x| {
                    Some(x) == input
                        || matches!(h.inst(x).op, ConstI32(_))
                        || inputs.iter().any(|&(v, _)| v == x)
                        || ops.iter().any(|&(v, _, _, _)| v == x)
                }) {
                    return None;
                }
                ops.push((v, op, a, b));
            }
            GetByVal { .. } if v == after || v == old => {}
            Call { .. } if v == result => {}
            GetById { .. } if v == *callee => {}
            TaggedAdd { .. } if v == val => {}
            PutByVal { .. } if inst.id == put.id => {}
            FuelCheck { .. } if back.insts.contains(&inst.id) => {}
            _ => return None,
        }
        if inputs.len() + ops.len() > 32 {
            return None;
        }
    }
    if !ops.iter().any(|&(v, _, _, _)| v == factor) {
        return None;
    }
    // The sole numeric load must precede the product call.
    if !live(h, body)
        .take_while(|i| i.val != result)
        .any(|i| Some(i.val) == input)
    {
        return None;
    }
    let w = Window {
        holder,
        inputs,
        ops,
        input: input?,
        factor,
        roots,
    };
    Some(Plan {
        method,
        product: p,
        index,
        count,
        limit,
        output,
        dst,
        kind: Rows::Sliding(w),
    })
}

impl Window {
    fn split(&self, h: &HirFunction, scratch: Scratch) -> Option<columns::Split> {
        let (sum, mask) = pair(h, self.factor, BitAnd)?;
        let (lo, shifted) = pair(h, sum, Add)?;
        let (mid, shift) = immediate(h, shifted, Shl)?;
        if !(14..28).contains(&shift) {
            return None;
        }
        let (cross, middle) = pair(h, mid, BitAnd)?;
        let (left, right) = pair(h, cross, Add)?;
        let (part, low) = pair(h, lo, Mul)?;
        if immediate(h, part, BitAnd)? != (self.input, (1 << shift) - 1) {
            return None;
        }
        let high = times(h, left, part)?;
        let (upper, again) = pair(h, right, Mul)?;
        if immediate(h, upper, Shr)? != (self.input, shift) {
            return None;
        }
        let field = |v| {
            self.inputs
                .iter()
                .position(|&(id, _)| id == v)
                .map(|pos| VALUES + scratch.pad + 4 * pos as i32)
        };
        Some(columns::Split {
            low: field(low)?,
            high: field(high)?,
            again: field(again)?,
            middle: field(middle)?,
            mask: field(mask)?,
            shift: shift as u8,
        })
    }

    pub(super) fn fields(&self, e: &mut X64Emitter<'_>, miss: Label, scratch: Scratch) {
        for (i, (v, f)) in self.inputs.iter().enumerate() {
            e.matrix_field(f, miss);
            let mut a = X64Asm::new(&mut e.buf);
            guard_nonnegative_smi(&mut a, Rax, miss);
            a.shr32_imm(Rax, 3);
            // @ref LLP 0032.003#2.2 — a narrowed multiplication can
            // lose low bits to double rounding outside its proven range.
            let ty = e.hir.val_ty(*v);
            if ty.i32_max < ibex_value::SMI_MAX {
                a.cmp32_ri(Rax, ty.i32_max);
                a.jcc(Cc::G, miss);
            }
            if ty.i32_min > 0 {
                a.cmp32_ri(Rax, ty.i32_min);
                a.jcc(Cc::L, miss);
            }
            a.mov_mr32(Rsp, VALUES + scratch.pad + 4 * i as i32, Rax);
        }
    }

    // Give each field or intermediate one private word. The operands
    // are in definition order and the plan caps the total at 32 words.
    fn emit_factor(&self, h: &HirFunction, a: &mut X64Asm<'_>, scratch: Scratch) {
        let load = |a: &mut X64Asm<'_>, reg: Gpr, v| {
            if v == self.input {
                a.mov_rm32(reg, Rsi, 0);
            } else if let ConstI32(n) = h.inst(v).op {
                a.mov_ri32(reg, n);
            } else {
                let pos = self
                    .inputs
                    .iter()
                    .map(|x| x.0)
                    .chain(self.ops.iter().map(|x| x.0))
                    .position(|x| x == v)
                    .unwrap();
                a.mov_rm32(reg, Rsp, VALUES + scratch.pad + 4 * pos as i32);
            }
        };
        for (i, &(_, op, x, y)) in self.ops.iter().enumerate() {
            load(a, Rax, x);
            if matches!(op, Shl | Shr | UShr) {
                let ConstI32(n) = h.inst(y).op else {
                    unreachable!()
                };
                match op {
                    Shl => a.shl32_imm(Rax, (n & 31) as u8),
                    Shr => a.sar32_imm(Rax, (n & 31) as u8),
                    _ => a.shr32_imm(Rax, (n & 31) as u8),
                }
            } else {
                load(a, Rdx, y);
                match op {
                    Add => a.add32_rr(Rax, Rdx),
                    Sub => a.sub32_rr(Rax, Rdx),
                    Mul => a.imul32_rr(Rax, Rdx),
                    BitAnd => a.and32_rr(Rax, Rdx),
                    BitOr => a.or32_rr(Rax, Rdx),
                    BitXor => a.xor32_rr(Rax, Rdx),
                    _ => unreachable!(),
                }
            }
            a.mov_mr32(
                Rsp,
                VALUES + scratch.pad + 4 * (self.inputs.len() + i) as i32,
                Rax,
            );
        }
        load(a, R9, self.factor);
    }

    pub(super) fn rows(
        &self,
        e: &mut X64Emitter<'_>,
        p: ProductCall,
        miss: Label,
        scratch: Scratch,
    ) {
        let mut a = X64Asm::new(&mut e.buf);
        let row = a.buf.new_label();
        let done = a.buf.new_label();
        if scratch.columns != columns::Backend::Scalar
            && p.bound >= ibex_value::SMI_MAX
            && let Some(split) = self.split(e.hir, scratch)
        {
            columns::sliding(&mut a, p, split, done, scratch);
        }
        a.mov_rr(Rbx, Rsp);
        a.lea(Rsi, Rsp, scratch.acc);
        a.mov32_rr(R10, Rdi);
        a.buf.bind(row);
        self.emit_factor(e.hir, &mut a, scratch);
        a.cmp32_ri(R9, p.bound);
        a.jcc(Cc::A, miss);
        if p.masked {
            a.and32_ri(R9, (1 << p.bits) - 1)
        }
        a.xor32_rr(R8, R8);
        a.xor32_rr(Rcx, Rcx);
        suffix(&mut a, p, miss);
        a.add_ri32(Rsi, 4);
        a.sub_ri32(R10, 1);
        a.jcc(Cc::Ne, row);
        a.buf.bind(done);

        let [old, owner, callee, len] = self.roots;
        a.cvtsi2sd_r32(F_SCR0, Rdx);
        e.store_fp(old, F_SCR0);
        X64Asm::new(&mut e.buf).cvtsi2sd_r32(F_SCR0, Rdi);
        e.store_fp(len, F_SCR0);
        X64Asm::new(&mut e.buf).mov_rm64(Rax, Rsp, RECEIVER + scratch.pad);
        e.store_gp(owner, Rax);
        X64Asm::new(&mut e.buf).mov_rm64(Rax, Rsp, CLOSURE + scratch.pad);
        e.store_gp(callee, Rax);
    }
}
