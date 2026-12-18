//! Indexed reads passed to a method that appends to a captured string.
//! @ref LLP 0004#captured-string-appends — only commit whole calls and backedges.
use crate::PreparedModule;
use crate::analyze::{DecodedOp::*, FuncAnalysis, Inst, RegSet};
use std::fmt::Write;

// The caller proves argument zero is a string. An optional null test therefore falls through.
fn capture(fa: &FuncAnalysis) -> Option<u8> {
    if fa.meta.num_params != 1
        || !fa.handlers.is_empty()
        || fa.meta.flags
            & !(ibex_bc::FUNC_FLAG_HAS_SPEC_LENGTH
                | ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR
                | ibex_bc::FUNC_FLAG_NO_PROTOTYPE)
            != 0
    {
        return None;
    }
    let (first, rest) = fa.insts.split_first()?;
    let GetUpval { dst: cell, idx } = first.op else {
        return None;
    };
    if cell == 0 || u16::from(idx) >= fa.meta.num_upvalues {
        return None;
    }
    let rest = match rest {
        [
            Inst {
                op: LoadNull(null), ..
            },
            Inst {
                op: JStrictEq { a: 0, b, .. },
                ..
            },
            body @ ..,
        ] if null == b && *null != 0 && *null != cell => body,
        body => body,
    };
    let [load, add, store, tail @ ..] = rest else {
        return None;
    };
    let LoadCell {
        dst: acc,
        cell: source,
    } = load.op
    else {
        return None;
    };
    let Add { dst: sum, a, b: 0 } = add.op else {
        return None;
    };
    if acc == 0
        || acc == cell
        || source != cell
        || a != acc
        || sum == cell
        || store.op != (StoreCell { cell, val: sum })
    {
        return None;
    }
    match tail {
        [Inst { op: RetUndef, .. }] => Some(idx),
        [lit, Inst { op: Ret(r), .. }] if matches!(lit.op, LoadTrue(d) | LoadFalse(d) | LoadUndef(d) if d == *r) => {
            Some(idx)
        }
        _ => None,
    }
}

pub(crate) fn emit(
    out: &mut String,
    helpers: &mut String,
    module: &PreparedModule<'_>,
    fa: &FuncAnalysis,
    top: usize,
    prefix: &str,
) {
    let insts = &fa.insts[top..];
    let GetLength {
        dst: len,
        obj: array,
    } = insts[0].op
    else {
        return;
    };
    let (skip, body) = match &insts[1..] {
        [
            Inst {
                op: AddI8N { dst, src, imm: -1 },
                ..
            },
            rest @ ..,
        ] if *dst == len && *src == len => (1, rest),
        rest => (0, rest),
    };
    let [test, exit, get, element, call, step, back, ..] = body else {
        return;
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
    }) = test.op
    else {
        return;
    };
    let GetById {
        dst: method,
        obj: recv,
        ic,
        ..
    } = get.op
    else {
        return;
    };
    let GetByVal { dst: arg, obj, key } = element.op else {
        return;
    };
    let CallThis1 {
        dst: result,
        callee,
        this_r,
        a0,
    } = call.op
    else {
        return;
    };
    let mut regs = RegSet::EMPTY;
    for r in [index, array, recv, len, method, arg, result] {
        if regs.contains(r) {
            return;
        }
        regs.insert(r);
    }
    if b != len
        || target != get.pc
        || !matches!(exit.op, Jmp { .. } | Jmp32 { .. })
        || obj != array
        || key != index
        || callee != method
        || this_r != recv
        || a0 != arg
        || !(matches!(step.op,IncDec{dst,old,delta:1} if dst == index && old == index)
            || matches!(step.op,AddI8N{dst,src,imm:1} if dst == index && src == index))
        || !matches!(back.op,Jmp{target}|Jmp32{target} if target == insts[0].pc)
        || [len, method, arg, result]
            .into_iter()
            .any(|r| fa.live_in[top].contains(r))
        || !crate::emit::loop_fast::distinct_sites(fa)
    {
        return;
    }
    // The name is immaterial. Runtime checks the actual closure and its current native entry.
    let mut sinks = module
        .analyses
        .iter()
        .flatten()
        .filter_map(|f| capture(f).map(|uv| (f.fn_id, uv)));
    let Some((id, uv)) = sinks.next() else { return };
    if sinks.next().is_some() {
        return;
    }
    if !helpers.contains("#define IBEX_AOT_APPEND_LOOP") {
        helpers.push_str(include_str!("append_loop.c"));
    }
    let _ = writeln!(
        out,
        "    {{ uint32_t n = ibex_aot_append_loop(vm, fp, cage, r{recv}, &ics[{ic}u], r{array}, r{index}, {skip}u, budget, {id}u, {uv}u, {prefix}_fn_{id});"
    );
    let _ = writeln!(
        out,
        "      if (n) {{ budget -= 2u * n; r{index} = f64_to_u64(u64_to_f64(r{index}) + n); }} }}"
    );
}
