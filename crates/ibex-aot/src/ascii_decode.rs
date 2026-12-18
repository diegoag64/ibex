//! Compress the byte-at-a-time arm of a loop that appends ASCII values to an array.
use crate::{
    analyze::{DecodedOp::*, RegSet},
    emit::EmitCtx,
};
use std::fmt::Write;

/// @ref LLP 0004#ascii-prefix-loops — resume at the ordinary latch before exhausting fuel.
pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, top: usize) {
    let fa = ctx.fa;
    let Some(head) = fa.insts[top..].first_chunk::<7>() else {
        return;
    };
    let [
        IncDec {
            dst: old,
            old: index,
            delta: 0,
        },
        IncDec {
            dst: next,
            old: prev,
            delta: 1,
        },
        GetByVal {
            dst: byte,
            obj: bytes,
            key,
        },
        BitAndU16N {
            dst: masked,
            src,
            imm: 128,
        },
        JStrictNeqI8 {
            a: tested, imm: 0, ..
        },
        CallProp1 {
            dst: result,
            obj: units,
            atom,
            ic,
            a0,
        },
        Jmp { target: flush } | Jmp32 { target: flush },
    ] = head.each_ref().map(|inst| inst.op)
    else {
        return;
    };
    if (next, prev, key, src, tested, a0) != (index, old, old, byte, masked, byte)
        || !ctx
            .view
            .string_entry(atom.into())
            .is_some_and(|s| !s.is_two_byte && s.raw == b"push")
    {
        return;
    }
    let Some(&flush_idx) = fa.pc_to_idx.get(&flush) else {
        return;
    };
    let Some(check) = fa.insts[flush_idx..].first_chunk::<3>() else {
        return;
    };
    let [
        GetLength { dst: length, obj },
        Ge {
            dst: flag,
            a,
            b: threshold,
        },
        JFalse {
            cond,
            target: latch,
        },
    ] = check.each_ref().map(|inst| inst.op)
    else {
        return;
    };
    let Some(&latch_idx) = fa.pc_to_idx.get(&latch) else {
        return;
    };
    let (JLess {
        a: at,
        b: end,
        target,
    }
    | JLessN {
        a: at,
        b: end,
        target,
    }) = fa.insts[latch_idx].op
    else {
        return;
    };
    if (obj, a, cond, at, target) != (units, length, flag, index, head[0].pc)
        || flush_idx <= top + 6
        || latch_idx <= flush_idx + 2
    {
        return;
    }
    let mut fixed = RegSet::EMPTY;
    for reg in [index, end, units, bytes, threshold] {
        fixed.insert(reg);
    }
    if fixed.len() != 5
        || [old, byte, masked, result, length, flag]
            .iter()
            .any(|&r| fixed.contains(r) || fa.live_in[latch_idx].contains(r))
    {
        return;
    }
    // A masked value that overwrites the byte would also replace the argument to push.
    if masked == byte {
        return;
    }
    helpers.push_str(
        &include_str!("ascii_decode.c")
            .replace("RESOLVE_BYTES", &format!("{}_ta_hoist_resolve", ctx.prefix)),
    );
    let _ = writeln!(
        out,
        "    {{ uint32_t n = ibex_aot_append_ascii(vm, cage, r{bytes}, r{units}, r{index}, r{end}, r{threshold}, {atom}u, &ics[{ic}u], budget);"
    );
    let _ = writeln!(
        out,
        "      if (n) {{ r{index} = f64_to_u64(u64_to_f64(r{index}) + n); budget -= n - 1u; goto L_pc_{latch}; }} }}"
    );
}
