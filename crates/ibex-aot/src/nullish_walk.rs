//! Skip a sequence of no-effect iterations in a guarded indexed loop.
use crate::{
    analyze::{DecodedOp, FuncAnalysis, RegSet},
    emit::EmitCtx,
};
use std::fmt::Write;

fn ops<const N: usize>(fa: &FuncAnalysis, start: usize) -> Option<[DecodedOp; N]> {
    Some(
        fa.insts
            .get(start..)?
            .first_chunk::<N>()?
            .each_ref()
            .map(|i| i.op),
    )
}

/// @ref LLP 0004#indexed-array-loops — prove the nullish path reaches only a unit increment and a backedge.
pub(crate) fn emit(out: &mut String, helpers: &mut String, ctx: &EmitCtx<'_>, top: usize) {
    use DecodedOp::*;
    let fa = ctx.fa;
    let Some(
        [
            GetLength {
                dst: len,
                obj: bound,
            },
            JLess {
                a: index,
                b: limit,
                target: body,
            }
            | JLessN {
                a: index,
                b: limit,
                target: body,
            },
        ],
    ) = ops(fa, top)
    else {
        return;
    };
    let Some(&body) = fa.pc_to_idx.get(&body) else {
        return;
    };
    let Some(
        [
            GetByVal {
                dst: state,
                obj: states,
                key: first_index,
            },
            LoadNull(null),
            JStrictNeq { a, b, .. },
            GetByVal {
                dst: entry,
                obj: entries,
                key: second_index,
            },
            JNullish {
                cond,
                target: absent,
            },
        ],
    ) = ops(fa, body)
    else {
        return;
    };
    // Only the state === null, entry == null path can skip the rest of the body.
    if limit != len
        || first_index != index
        || second_index != index
        || cond != entry
        || state == null
        || !((a, b) == (state, null) || (a, b) == (null, state))
    {
        return;
    }
    let Some(&absent) = fa.pc_to_idx.get(&absent) else {
        return;
    };
    let Some(
        [
            LoadUndef(result),
            JStrictNeq {
                a,
                b,
                target: latch,
            },
        ],
    ) = ops(fa, absent)
    else {
        return;
    };
    let guard = if a == result {
        b
    } else if b == result {
        a
    } else {
        return;
    };
    let Some(&latch) = fa.pc_to_idx.get(&latch) else {
        return;
    };
    let Some(
        [
            AddI8N { dst, src, imm: 1 },
            Jmp { target } | Jmp32 { target },
        ],
    ) = ops(fa, latch)
    else {
        return;
    };
    if (src, dst, target) != (index, index, fa.insts[top].pc)
        || body <= top + 1
        || absent <= body + 4
        || latch <= absent + 1
    {
        return;
    }
    // Advancing the index is the sole observable register write at the next header.
    let mut inputs = RegSet::EMPTY;
    for reg in [bound, states, entries, guard, index] {
        inputs.insert(reg);
    }
    if inputs.len() != 5
        || [len, state, null, entry, result]
            .iter()
            .any(|&r| inputs.contains(r) || fa.live_in[top].contains(r))
    {
        return;
    }
    helpers.push_str(include_str!("nullish_walk.c"));
    let _ = writeln!(
        out,
        "    {{ uint32_t n = ibex_aot_nullish_slots(cage, r{bound}, r{states}, r{entries}, r{guard}, r{index}, budget);"
    );
    let _ = writeln!(
        out,
        "      if (n) {{ r{index} = f64_to_u64(u64_to_f64(r{index}) + n); budget -= n; }} }}"
    );
}
