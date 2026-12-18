//! Skip consecutive Map values rejected by a direct string-field filter.
//! @ref LLP 0004#map-value-filters — resume ordinary iteration at the first unproved value.

use crate::analyze::DecodedOp;
use crate::emit::EmitCtx;
use std::fmt::Write;

pub(crate) fn emit_after_rejection(out: &mut String, ctx: &EmitCtx<'_>, cmp_idx: usize) {
    use DecodedOp::{GetById, IterNext, JStrictNeq, Jmp, Jmp32};
    let Some(i) = cmp_idx.checked_sub(2) else { return };
    let insts = &ctx.fa.insts;
    let IterNext {
        dst, iter, next, ..
    } = insts[i].op
    else {
        return;
    };
    let get = &insts[i + 1];
    let GetById {
        dst: field,
        obj,
        ic,
        ..
    } = get.op
    else {
        return;
    };
    let cmp = &insts[cmp_idx];
    let JStrictNeq { a, b, target } = cmp.op else {
        return;
    };
    let needle = if a == field {
        b
    } else if b == field {
        a
    } else {
        return;
    };
    if obj != dst
        || field == dst
        || [iter, next, needle].iter().any(|&r| r == field || r == dst)
    {
        return;
    }
    let head = insts[i].pc;
    if target != head {
        let Ok(j) = insts.binary_search_by_key(&target, |inst| inst.pc) else {
            return;
        };
        if target <= cmp.pc
            || !matches!(insts[j].op, Jmp { target } | Jmp32 { target } if target == head)
        {
            return;
        }
    }
    let _ = writeln!(
        out,
        "    {{ uint64_t _item, _field; uint32_t _n = aot_skip_map_value_rejects(vm, cage, r{iter}, r{next}, r{needle}, &ics[{ic}u].entries[0], budget, &_item, &_field);"
    );
    let _ = write!(out, "      if (_n) {{ budget -= _n; r{dst} = _item; r{field} = _field;");
    // Rejects bypass the ordinary property load that could produce a cached header.
    for slot in 0..ctx.cse.num_slots {
        let _ = write!(out, " _cse_hdr_{slot} = 0u;");
    }
    out.push_str(" } }\n");
}
