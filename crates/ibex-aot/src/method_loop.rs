//! Hoist read-only collection accessors in an indexed method loop. The
//! callback can update ordinary fields, but never a property used to find
//! the backing array. Shape and target misses leave the current iteration
//! to the original code.
//! @ref LLP 0004#settled-decisions-post-blind-panel — no safepoints or partially committed iterations

use super::{Action, Chunk, Context, FuncAnalysis, distinct_sites, eligible};
use crate::analyze::DecodedOp::*;
use std::fmt::Write;

#[derive(Clone, Copy)]
struct Access {
    method: u16,
    ic: u8,
    id: u32,
    field: u16,
    field_ic: u8,
}

fn access(
    fa: &FuncAnalysis,
    method: u16,
    ic: u8,
    indexed: bool,
) -> Option<(Access, Option<(u16, u8)>)> {
    if !eligible(fa)
        || !distinct_sites(fa)
        || fa.meta.num_params != u16::from(indexed)
        || fa.meta.num_regs > 12
        || fa.insts.len() != 4
    {
        return None;
    }
    let LoadThis(this) = fa.insts[0].op else {
        return None;
    };
    let GetById {
        dst: array,
        obj,
        atom: field,
        ic: field_ic,
    } = fa.insts[1].op
    else {
        return None;
    };
    let Ret(result) = fa.insts[3].op else {
        return None;
    };
    if obj != this || (indexed && (this == 0 || array == 0)) {
        return None;
    }
    let next = match fa.insts[2].op {
        GetLength { dst, obj } if !indexed && dst == result && obj == array => None,
        GetByVal { dst, obj, key: 0 } if indexed && dst == result && obj == array => None,
        CallProp0 { dst, obj, atom, ic } if !indexed && dst == result && obj == array => {
            Some((atom, ic))
        }
        CallProp1 {
            dst,
            obj,
            a0: 0,
            atom,
            ic,
        } if indexed && dst == result && obj == array => Some((atom, ic)),
        _ => return None,
    };
    Some((
        Access {
            method,
            ic,
            id: fa.fn_id,
            field,
            field_ic,
        },
        next,
    ))
}

fn candidates<'a>(ctx: &'a Context<'_>, atom: u16) -> &'a [u32] {
    let ids = ctx.module.method_targets.candidates(atom);
    if !ids.is_empty() {
        return ids;
    }
    let Some(name) = ctx
        .view
        .string_entry(atom.into())
        .filter(|n| !n.is_two_byte)
    else {
        return &[];
    };
    ctx.module
        .unique_fn_by_name
        .get(name.raw)
        .map_or(&[], std::slice::from_ref)
}

pub(super) fn guard_closure(out: &mut String, cv: &str, prefix: &str, id: u32) {
    let _ = writeln!(
        out,
        "        if (({cv} & PTAG_MASK) != PTAG_OBJECT ||
            cage[(uint32_t){cv}] != CELL_CLOSURE ||
            rd_u32(cage + (uint32_t){cv} + OFF_HDR_EXTRA) != {id}u ||
            rd_u32(cage + (uint32_t){cv} + OFF_CL_MOD_ID) != vm->cur_module_id ||
            !vm->funcs[{id}].code || vm->funcs[{id}].aot_fn != {prefix}_fn_{id}) break;"
    );
}

fn paths(ctx: &Context<'_>, atom: u16, ic: u8, indexed: bool, depth: u8) -> Vec<Vec<Access>> {
    let mut result = Vec::new();
    let ids = candidates(ctx, atom);
    if ids.len() > 6 {
        return result;
    }
    for &id in ids {
        let Some(fa) = &ctx.module.analyses[id as usize] else {
            continue;
        };
        let Some((step, next)) = access(fa, atom, ic, indexed) else {
            continue;
        };
        if let Some((inner, site)) = next {
            if depth == 0 {
                continue;
            }
            for mut path in paths(ctx, inner, site, indexed, depth - 1) {
                path.insert(0, step);
                result.push(path);
            }
        } else {
            result.push(vec![step]);
        }
    }
    result
}

fn emit_path(out: &mut String, ctx: &Context<'_>, path: &[Access], receiver: u8, array: &str) {
    let _ = writeln!(
        out,
        "        uint64_t {array} = r{receiver}; {{ Pic4 *_sites = ics; uint64_t _cv;"
    );
    for step in path {
        let Access {
            method,
            ic,
            id,
            field,
            field_ic,
        } = *step;
        let _ = writeln!(
            out,
            "        if (!aot_get_callee(vm, cage, {array}, {method}u, &_sites[{ic}u], &_cv)) break;"
        );
        guard_closure(out, "_cv", ctx.prefix, id);
        let _ = writeln!(out, "        _sites = vm->funcs[{id}u].ics;
        if (!ibex_aot_get_callee(vm, cage, {array}, {field}u, &_sites[{field_ic}u], &{array}) || ({array} & PTAG_MASK) != PTAG_OBJECT) break;");
    }
    out.push_str("        }\n");
}

// Fast leaves can also allocate and call builtins. Keep a positive list here
// so a new leaf operation cannot silently invalidate an active view.
fn preserves_view(fa: &FuncAnalysis) -> bool {
    fa.insts.iter().all(|i| {
        matches!(
            i.op,
            Ret(_)
                | RetUndef
                | Mov { .. }
                | LoadThis(_)
                | LoadUndef(_)
                | LoadZero(_)
                | LoadI8 { .. }
                | LoadI32 { .. }
                | LoadConstF64 { .. }
                | GetById { .. }
                | GetGlobalById { .. }
                | PutById { .. }
                | Add { .. }
                | AddN { .. }
                | AddI8N { .. }
                | Sub { .. }
                | SubN { .. }
                | Mul { .. }
                | MulN { .. }
                | Div { .. }
                | DivN { .. }
                | Eq { .. }
                | StrictEq { .. }
                | Jmp { .. }
                | Jmp32 { .. }
                | JTrue { .. }
                | JFalse { .. }
                | JStrictNeq { .. }
                | JStrictEq { .. }
        )
    })
}

pub(super) fn emit(ctx: &Context<'_>, top: usize) -> Option<Chunk> {
    let code = &ctx.fa.insts[top..];
    if code.len() < 7 {
        return None;
    }
    let CallProp0 {
        dst: limit,
        obj: recv,
        atom: size,
        ic: size_ic,
    } = code[0].op
    else {
        return None;
    };
    let (JLess {
        a: index,
        b,
        target,
    }
    | JLessN {
        a: index,
        b,
        target,
    }) = code[1].op
    else {
        return None;
    };
    let (Jmp { target: exit } | Jmp32 { target: exit }) = code[2].op else {
        return None;
    };
    let CallProp1 {
        dst: elem,
        obj: source,
        a0,
        atom: at,
        ic: at_ic,
    } = code[3].op
    else {
        return None;
    };
    let CallProp0 {
        dst,
        obj,
        atom: action,
        ic,
    } = code[4].op
    else {
        return None;
    };
    let (AddI8N {
        dst: inc,
        src,
        imm: 1,
    }
    | IncDec {
        dst: inc,
        old: src,
        delta: 1,
    }) = code[5].op
    else {
        return None;
    };
    let (Jmp { target: back } | Jmp32 { target: back }) = code[6].op else {
        return None;
    };
    let live = ctx.fa.live_in[top];
    if !live.contains(recv)
        || !live.contains(index)
        || recv == index
        || recv != source
        || limit != b
        || target != code[3].pc
        || exit <= code[6].pc
        || index != a0
        || index != inc
        || index != src
        || elem != obj
        || code[0].pc != back
        || [limit, elem, dst]
            .iter()
            .any(|&r| live.contains(r) || r == index || r == recv)
    {
        return None;
    }
    let lengths = paths(ctx, size, size_ic, false, 1);
    let elements = paths(ctx, at, at_ic, true, 1);
    let (len, get) = lengths.iter().find_map(|len| {
        elements
            .iter()
            .find(|get| get.iter().map(|s| s.field).eq(len.iter().map(|s| s.field)))
            .map(|get| (len, get))
    })?;
    // Different property names cannot denote the same ordinary slot,
    // even if an element refers back to the collection or its prototype.
    let distinct = |atom: u16| {
        let name = |a: u16| {
            ctx.view
                .string_entry(u32::from(a))
                .filter(|s| !s.is_two_byte)
                .map(|s| s.raw)
        };
        name(atom).is_some_and(|key| {
            name(action).is_some_and(|v| v != key)
                && len.iter().chain(get).all(|s| {
                    [s.method, s.field]
                        .iter()
                        .all(|&a| name(a).is_some_and(|v| v != key))
                })
        })
    };
    let mut calls = String::new();
    let prefix = ctx.prefix;
    let cost = len.len() + get.len() + 1;
    let mut copy = None;
    let mut targets = Vec::new();
    for &id in candidates(ctx, action) {
        let Some(fa) = &ctx.module.analyses[id as usize] else {
            continue;
        };
        if !eligible(fa)
            || !distinct_sites(fa)
            || fa.meta.num_params != 0
            || fa
                .insts
                .iter()
                .any(|i| matches!(i.op, PutById {atom,..} if !distinct(atom)))
        {
            continue;
        }
        if copy.is_none()
            && let Some(body) = super::method_copy::emit(ctx, fa, ic, cost)
        {
            copy = Some(body);
            targets.push(id);
            continue;
        }
        if !ctx.module.dispatch_leaf_set.contains(&id) || !preserves_view(fa) {
            continue;
        }
        targets.push(id);
        if targets.len() > 6 {
            return None;
        }
        calls.push_str("        if (!_wrapped) do {\n");
        guard_closure(&mut calls, "_cp_cv", prefix, id);
        let _ = writeln!(calls, "          uint64_t _unused;
          _wrapped = {prefix}_fast_leaf_{id}(vm, cage, (uint32_t)_cp_cv, vm->funcs[{id}u].ics, _cp_ov, ETAG_UNDEFINED, ETAG_UNDEFINED, ETAG_UNDEFINED, &_unused);
        }} while (0);");
    }
    if targets.is_empty() {
        return None;
    }
    let copy = copy.unwrap_or_default();
    let mut out = String::new();
    let _ = writeln!(
        out,
        "    do {{ /* indexed collection methods */
        if (vm->gc_stress || budget <= {cost}u + 1u || r{index} >= FIRST_TAG_BITS || vm->aot_depth + 1u >= IBEX_AOT_MAX_DEPTH ||
            vm->frames_end - fp < 3 || vm->reg_stack_end - (fp->regs + fp->num_regs) < 36) break;
        double _start = u64_to_f64(r{index});
        if (!(_start >= 0.0 && _start <= 2147483647.0 && trunc(_start) == _start)) break;"
    );
    emit_path(&mut out, ctx, len, recv, "_length_array");
    emit_path(&mut out, ctx, get, recv, "_array");
    let _=writeln!(out, "        if (_length_array != _array) break;
        const uint8_t *_arr = cage + (uint32_t)_array;
        uint32_t _m = rd_u32(_arr), _len = rd_u32(_arr + OFF_HDR_EXTRA);
        uint32_t _st = rd_u32(_arr + OFF_ARR_STORAGE), _props = rd_u32(_arr + OFF_ARR_PROPS);
        if ((_m & (255u | FLAG_ARRAY_HAS_INDEX_PROPS)) != CELL_ARRAY || (_m >> 16) != 1u || _props || !_st) break;
        if (_len > rd_u32(cage + _st + OFF_SVA_LEN)) break;
        uint32_t _i = (uint32_t)_start;
        for (; _i < _len && budget > {cost}u + 1u; ++_i) {{
{copy}            uint32_t _sv = rd_u32(cage + _st + OFF_SVA_SLOTS + (size_t)_i * 4u);
            if (!_sv || (_sv & STAG_MASK) != STAG_OBJECT) break;
            uint64_t _cp_ov = PTAG_OBJECT | (uint64_t)_sv, _cp_cv;
            if (!aot_get_callee(vm, cage, _cp_ov, {action}u, &ics[{ic}u], &_cp_cv)) break;
            int _wrapped = 0;
{calls}            if (!_wrapped) break;
            budget -= {cost}u + 1u;
        }}
        if (_i != _start) r{index} = f64_to_u64((double)_i);
    }} while (0);");
    Some(Chunk {
        pc: code[0].pc,
        kind: "collection_methods",
        code: out,
        misses: Vec::new(),
        action: Some(Action {
            pc: code[4].pc,
            targets,
        }),
    })
}
