//! @ref LLP 0004#inline-direct-instanceof-probe-2026-12-14 — specialize
//! only a side-effect-free prefix, retaining the normal control flow on a miss.
use crate::analyze::DecodedOp::*;
use crate::emit::EmitCtx;
use std::fmt::Write;

// Two consecutive positive instanceof branches on the same global can
// share the constructor lookup. Ordinary objects with the same immediate
// prototype follow the same chain, even for an inherited match.
pub(super) fn shared_instance(out: &mut String, ctx: &EmitCtx<'_>) -> Option<()> {
    let f = ctx.fa;
    if f.meta.flags != 0 || !f.handlers.is_empty() || ctx.frame_backed {
        return None;
    }
    let test = |i: usize| {
        let GetGlobalById {
            dst: ctor,
            atom,
            ic,
        } = f.insts.get(i)?.op
        else {
            return None;
        };
        let InstanceOf { dst, lhs, rhs } = f.insts.get(i + 1)?.op else {
            return None;
        };
        let JTrue { cond, target } = f.insts.get(i + 2)?.op else {
            return None;
        };
        (rhs == ctor && dst == cond && target > f.insts[i + 2].pc)
            .then_some((ctor, atom, ic, dst, lhs, target))
    };
    let (ctor, atom, ic, dst, x, mid) = test(0)?;
    let (ctor2, atom2, _, dst2, y, end) = test(*f.pc_to_idx.get(&mid)?)?;
    if atom != atom2
        || ctor != ctor2
        || dst != dst2
        || ctor == dst
        || x == y
        || [x, y]
            .iter()
            .any(|&r| r == ctor || r == dst || r as u16 >= f.meta.num_params)
    {
        return None;
    }
    let prefix = ctx.prefix;
    let miss = *f.pc_to_idx.get(&mid)? + 3;
    let primitive_reject = x == 1
        && y == 0
        && matches!((f.insts.get(miss).map(|p|p.op),f.insts.get(miss+1).map(|p|p.op)),(Some(LoadFalse(d)),Some(Ret(r))) if d==r);
    let region = record_region(ctx, x, y, end, primitive_reject)?;
    // Mega lookup returns 2 for a getter closure. Only 1 supplies the value.
    writeln!(out,"    do {{ /* shared instanceof guards */
        if ((r{x}&PTAG_MASK)!=PTAG_OBJECT || (r{y}&PTAG_MASK)!=PTAG_OBJECT) break;
        const uint8_t *a=cage+(uint32_t)r{x}, *b=cage+(uint32_t)r{y};
        if (*b!=CELL_OBJECT || *a!=CELL_OBJECT || rd_u32(a+OFF_OBJ_PROTO)!=rd_u32(b+OFF_OBJ_PROTO)) break;
        const uint8_t *g=cage+vm->global_obj;
        uint64_t cv; uint32_t ok;
        if (!rd_u32(g+4)) break;
        if (!inline_pic_get_own_props(cage,vm->global_obj,&ics[{ic}],&cv) &&
            {prefix}_try_mega_get(vm,cage,g,rd_u32(g+4),rd_u32(g)>>16,{atom}u,&cv)!=1) break;
        if (!aot_instanceof_direct(vm,cage,r{x},cv,&ok) || !ok) break;
{region}        r{ctor}=cv; r{dst}=ETAG_TRUE; goto L_pc_{end};
    }} while (0);").ok()
}

// Version the read-only region reached after the two instance tests. Only
// forward edges participate. A call or effect is a continuation, never a
// speculative operation. This matters for recursive visitors whose children
// can have a different representation or run arbitrary code.
fn record_region(
    ctx: &EmitCtx<'_>,
    x: u8,
    y: u8,
    start: usize,
    primitive_reject: bool,
) -> Option<String> {
    use crate::analyze::{RegSet, op_use_def};
    use std::collections::BTreeSet;

    let f = ctx.fa;
    let first = *f.pc_to_idx.get(&start)?;
    if f.meta.num_regs > 32 || !f.live_in[first].iter().all(|r| r == x || r == y) {
        return None;
    }
    let mut reachable = BTreeSet::from([first]);
    let mut body = String::new();
    let mut fields = BTreeSet::new();
    let mut joins = BTreeSet::new();
    let mut loads = 0;
    let mut returns = 0;
    let mut nulls = RegSet::EMPTY;
    for _ in 0..32 {
        let Some(i) = reachable.pop_first() else {
            break;
        };
        let inst = f.insts.get(i)?;
        let pc = inst.pc;
        if joins.contains(&pc) {
            writeln!(body, "record_{pc}: ;").ok()?;
            nulls = RegSet::EMPTY;
        }
        match inst.op {
            GetById { dst, obj, atom, ic } if obj == x || obj == y => {
                let base = if obj == x { "a" } else { "b" };
                // Only reads on the fallthrough spine before its first
                // join can share a lazily validated slot.
                if joins.first().is_some_and(|&target| target <= pc) {
                    return None;
                }
                if fields.insert(atom) {
                    writeln!(
                        body,
                        "            const PicEntry *e{atom}=ics[{ic}].entries;
            if (e{atom}->shape_id!=sh || (e{atom}->kind_epoch&255u)!=PIC_OWN_INLINE ||
                e{atom}->slot>=width) break;"
                    )
                    .ok()?;
                }
                loads += 1;
                writeln!(
                    body,
                    "            v[{dst}]=rd_u32({base}+OFF_OBJ_SLOTS+4u*e{atom}->slot);
            if (v[{dst}]==SV_EMPTY) break;"
                )
                .ok()?;
            }
            LoadNull(dst) => writeln!(body, "            v[{dst}]=SV_NULL;").ok()?,
            LoadTrue(dst) => writeln!(body, "            v[{dst}]=SV_TRUE;").ok()?,
            LoadFalse(dst) => writeln!(body, "            v[{dst}]=SV_FALSE;").ok()?,
            Mov { dst, src } => writeln!(body, "            v[{dst}]=v[{src}];").ok()?,
            StrictEq { a, b, .. }
            | StrictNeq { a, b, .. }
            | JStrictEq { a, b, .. }
            | JStrictNeq { a, b, .. } => {
                // Raw identity works for pairs of object references.
                // A comparison with null needs no other type proof.
                if !nulls.contains(a) && !nulls.contains(b) {
                    writeln!(body, "            if ((v[{a}]|v[{b}])&STAG_MASK) break;").ok()?;
                }
                let op = if matches!(inst.op, StrictEq { .. } | JStrictEq { .. }) {
                    "=="
                } else {
                    "!="
                };
                match inst.op {
                    StrictEq { dst, .. } | StrictNeq { dst, .. } => writeln!(
                        body,
                        "            v[{dst}]=v[{a}]{op}v[{b}] ? SV_TRUE : SV_FALSE;"
                    )
                    .ok()?,
                    JStrictEq { target, .. } | JStrictNeq { target, .. } if target > pc => {
                        joins.insert(target);
                        reachable.insert(*f.pc_to_idx.get(&target)?);
                        writeln!(
                            body,
                            "            if (v[{a}]{op}v[{b}]) goto record_{target};"
                        )
                        .ok()?;
                    }
                    _ => return None,
                }
            }
            Ret(r) => {
                writeln!(body, "            SAVE_BUDGET(); *out_ret=unpack_sv(cage,v[{r}]); return DISPATCH_OK;").ok()?;
                returns += 1;
                continue;
            }
            _ if f.label_pcs.contains(&pc) && pc != start => {
                if let Some(code) = reject_child(ctx, first, i, primitive_reject) {
                    body.push_str(&code);
                }
                for r in f.live_in[i].iter() {
                    writeln!(body, "            r{r}=unpack_sv(cage,v[{r}]);").ok()?;
                }
                writeln!(body, "            goto L_pc_{pc};").ok()?;
                continue;
            }
            _ => return None,
        }
        let written = op_use_def(inst.op, f.meta.num_regs).1;
        if written.contains(x) || written.contains(y) {
            return None;
        }
        nulls = nulls.difference(written);
        if let LoadNull(dst) = inst.op {
            nulls.insert(dst);
        }
        reachable.insert(i + 1);
    }
    if !reachable.is_empty() || loads < 2 || returns == 0 || fields.is_empty() || fields.len() > 4 {
        return None;
    }
    let n = f.meta.num_regs;
    let width = fields.len();
    let mut code = format!(
        "        do {{ /* versioned record traversal */
            uint32_t sh=rd_u32(a+4),v[{n}];
            const uint32_t width={width}u;
            if (!sh || sh!=rd_u32(b+4) || (rd_u32(a)>>16)<width || (rd_u32(b)>>16)<width) break;
            v[{x}]=(uint32_t)r{x}; v[{y}]=(uint32_t)r{y};\n"
    );
    writeln!(code, "{body}        }} while(0);").ok()?;
    Some(code)
}

// Carry the entry shape and prototype into a recursive predicate. Only
// reject when the child and its caller both immediately return false.
// The ordinary continuation remains responsible for every other child.
fn reject_child(
    ctx: &EmitCtx<'_>,
    first: usize,
    i: usize,
    primitive_reject: bool,
) -> Option<String> {
    let f = ctx.fa;
    if f.meta.num_params != 2 {
        return None;
    }
    let op = |n: usize| f.insts.get(n).map(|ins| ins.op);
    let returns_false = |j| matches!((op(j), op(j + 1)), (Some(LoadFalse(d)),Some(Ret(r))) if d==r);
    let GetById {
        obj: p,
        dst: a,
        atom: key,
        ..
    } = op(first)?
    else {
        return None;
    };
    let GetById {
        obj: q,
        dst: b,
        atom: key2,
        ..
    } = op(first + 1)?
    else {
        return None;
    };
    let JStrictNeq {
        a: left,
        b: right,
        target,
    } = op(first + 2)?
    else {
        return None;
    };
    if target <= f.insts[first + 2].pc
        || !matches!((p, q), (0, 1) | (1, 0))
        || key != key2
        || a == b
        || (a, b) != (left, right)
        || !returns_false(*f.pc_to_idx.get(&target)?)
    {
        return None;
    }
    let GetGlobalById { dst: fun, atom, ic } = op(i)? else {
        return None;
    };
    let GetById {
        obj: x,
        dst: h,
        atom: k,
        ..
    } = op(i + 1)?
    else {
        return None;
    };
    let GetById {
        obj: y,
        dst: t,
        atom: l,
        ..
    } = op(i + 2)?
    else {
        return None;
    };
    let Call2 {
        dst,
        callee,
        a0,
        a1,
    } = op(i + 3)?
    else {
        return None;
    };
    if !f.live_in[i].contains(x)
        || !f.live_in[i].contains(y)
        || key != k
        || key != l
        || fun == x
        || fun == y
        || h == y
        || h == t
        || fun == h
        || fun == t
        || (callee, a0, a1) != (fun, h, t)
    {
        return None;
    }
    match (op(i + 4)?, op(i + 5)?) {
        (Ret(result), _) if result == dst => {}
        (LoadFalse(z), JStrictEq { a, b, target })
            if target > f.insts[i + 5].pc
                && z != dst
                && (a, b) == (dst, z)
                && returns_false(*f.pc_to_idx.get(&target)?) => {}
        _ => return None,
    }
    let prefix = ctx.prefix;
    let n = f.meta.num_regs.max(24);
    // A primitive may skip the second test only when the first argument
    // tested is an ordinary instance and the second miss returns false.
    let primitive_miss = if primitive_reject {
        "if ((cx & STAG_MASK) != STAG_SMI) break;"
    } else {
        "break;"
    };
    Some(format!("            do {{ /* shared recursive predicate */
                if (((v[{x}]|v[{y}])&STAG_MASK) || budget<=1u || vm->fuel_remaining_u64!=UINT64_MAX ||
                    vm->gc_stress || vm->aot_depth>=IBEX_AOT_MAX_DEPTH || fp+1>=vm->frames_end ||
                    vm->reg_stack_end-(fp->regs+fp->num_regs)<{n}) break;
                const uint8_t *u=cage+v[{x}], *w=cage+v[{y}];
                if (*u!=CELL_OBJECT || *w!=CELL_OBJECT || rd_u32(u+4)!=sh || rd_u32(w+4)!=sh ||
                    (rd_u32(u)>>16)<width || (rd_u32(w)>>16)<width) break;
                uint32_t off=OFF_OBJ_SLOTS+4u*e{key}->slot, cx=rd_u32(u+off), cy=rd_u32(w+off);
                if(cy&STAG_MASK) break;
                w=cage+cy;
                if(*w!=CELL_OBJECT || rd_u32(w+4)!=sh || (rd_u32(w)>>16)<width ||
                    rd_u32(w+OFF_OBJ_PROTO)!=rd_u32(a+OFF_OBJ_PROTO)) break;
                if(!(cx&STAG_MASK)) {{
                    u=cage+cx;
                    if(*u!=CELL_OBJECT || rd_u32(u+4)!=sh || (rd_u32(u)>>16)<width ||
                        rd_u32(u+OFF_OBJ_PROTO)!=rd_u32(a+OFF_OBJ_PROTO)) break;
                    uint32_t h1=rd_u32(u+off), h2=rd_u32(w+off);
                    if(((h1|h2)&STAG_MASK) || h1==h2) break;
                }} else {primitive_miss}
                uint64_t self;
                if(!inline_pic_get_own_props(cage,vm->global_obj,&ics[{ic}],&self) &&
                   {prefix}_try_mega_get(vm,cage,g,rd_u32(g+4),rd_u32(g)>>16,{atom}u,&self)!=1) break;
                if(self!=fp->closure || (self&PTAG_MASK)!=PTAG_OBJECT) break;
                --budget; SAVE_BUDGET(); *out_ret=ETAG_FALSE; return DISPATCH_OK;
            }} while(0);\n"))
}
