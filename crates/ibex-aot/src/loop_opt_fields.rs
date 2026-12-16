//! @ref LLP 0004#property-loops — hoist slot selection, never field values.
use super::{Chunk, FuncAnalysis, Inst};
use crate::analyze::DecodedOp::*;
use std::collections::BTreeMap;
use std::fmt::Write;

pub(super) fn plan(fa: &FuncAnalysis, top: usize) -> Option<Chunk> {
    let pc = fa.insts[top].pc;
    let tail = &fa.insts[top..];
    let end = tail
        .iter()
        .take(65)
        .position(|i| i.op.jump_target() == Some(pc))?;
    let body = &tail[..end];
    let mut slots = BTreeMap::new();
    let mut accesses = 0;
    let mut writes = false;
    for inst in body {
        if inst.op.jump_target().is_some_and(|t| t <= inst.pc) {
            return None;
        }
        match inst.op {
            GetById { atom, ic, .. } => {
                slots.entry(atom).or_insert(ic);
                accesses += 1;
            }
            PutById { atom, ic, .. } => {
                // A writable own slot also proves a read. Never use a read to prove a write.
                slots.insert(atom, ic);
                accesses += 1;
                writes = true;
            }
            Mov { .. }
            | JTrue { .. }
            | JFalse { .. }
            | Jmp { .. }
            | Jmp32 { .. }
            | JLess { .. }
            | Lt { .. }
            | Gt { .. } => (),
            _ => return None,
        }
    }
    if !writes || slots.len() > 8 || accesses < 2 * slots.len() {
        return None;
    }

    let mut code = String::new();
    let out = &mut code;
    let GetById { obj, .. } = body.first()?.op else {
        return None;
    };
    writeln!(
        out,
        "        do {{
            if (budget <= 1u || (r{obj} & PTAG_MASK) != PTAG_OBJECT) break;
            uint32_t shape = rd_u32(cage + (uint32_t)r{obj} + 4);
            if (!shape) break;"
    )
    .unwrap();
    for (atom, ic) in slots {
        writeln!(
            out,
            "            const PicEntry *p{atom} = ics[{ic}].entries;
            unsigned k{atom} = 0;
            while (k{atom} < 4 && p{atom}[k{atom}].shape_id != shape) ++k{atom};
            if (k{atom} == 4 || (p{atom}[k{atom}].kind_epoch & 255u) != PIC_OWN_INLINE) break;
            uint32_t slot{atom} = p{atom}[k{atom}].slot;"
        )
        .unwrap();
    }
    let mut misses = Vec::new();
    let back = tail[end].pc;
    for inst in body {
        if fa.cfg_label_pcs.contains(&inst.pc) {
            writeln!(out, "field_{}: ;", inst.pc).unwrap();
        }
        if emit(out, inst, back) {
            misses.push(inst.pc);
        }
    }
    writeln!(out, "field_{back}: ;").unwrap();
    // A rotated loop tests its condition at the backedge. If it is false
    // or needs coercion, ordinary AOT finishes the branch without a debit.
    match tail[end].op {
        Jmp { .. } | Jmp32 { .. } => (),
        JTrue { cond, .. } | JFalse { cond, .. } => {
            let neg = if matches!(tail[end].op, JTrue { .. }) {
                "!"
            } else {
                ""
            };
            writeln!(
                out,
                "            if ({neg}inline_truthy(vm, cage, r{cond})) goto ordinary_{back};"
            )
            .unwrap();
            misses.push(back);
        }
        JLess { a, b, .. } => {
            writeln!(
                out,
                "            if (r{a} >= FIRST_TAG_BITS || r{b} >= FIRST_TAG_BITS ||
                !(u64_to_f64(r{a}) < u64_to_f64(r{b}))) goto ordinary_{back};"
            )
            .unwrap();
            misses.push(back);
        }
        _ => return None,
    }
    writeln!(
        out,
        "            _tries_{pc} = 2u;
            if (--budget > 1u) goto field_{pc};
        }} while (0);"
    )
    .unwrap();
    Some(Chunk {
        pc,
        kind: "property_loop",
        action: None,
        code,
        misses,
    })
}

// Write directly into the ordinary register locals. A miss after any number
// of stores enters ordinary AOT at the failing instruction, before its effect.
fn emit(out: &mut String, inst: &Inst, back: usize) -> bool {
    let pc = inst.pc;
    let target = inst
        .op
        .jump_target()
        .map(|t| {
            if t <= back {
                format!("field_{t}")
            } else {
                format!("L_pc_{t}")
            }
        })
        .unwrap_or_default();
    match inst.op {
        GetById { obj, atom, .. } | PutById { obj, atom, .. } => {
            writeln!(out, "            {{
                if ((r{obj} & PTAG_MASK) != PTAG_OBJECT) goto ordinary_{pc};
                uint32_t off = (uint32_t)r{obj};
                uint64_t h; memcpy(&h, cage + off, 8);
                if ((uint32_t)(h >> 32) != shape ||
                    (h & (255u | FLAG_FROZEN | FLAG_IMMUTABLE_PROTO)) != CELL_OBJECT ||
                    slot{atom} >= ((uint32_t)h >> 16)) goto ordinary_{pc};").unwrap();
            if let GetById { dst, .. } = inst.op {
                writeln!(out, "                r{dst} = unpack_sv(cage, rd_u32(cage + off + 16 + 4 * slot{atom}));").unwrap();
            } else if let PutById { val, .. } = inst.op {
                writeln!(out, "                if (!aot_store_slot(vm, cage, off, 16 + 4 * slot{atom}, r{val})) goto ordinary_{pc};").unwrap();
            }
            out.push_str("            }\n");
            return true;
        }
        Mov { dst, src } => writeln!(out, "            r{dst} = r{src};"),
        JTrue { cond, .. } | JFalse { cond, .. } => {
            let neg = if matches!(inst.op, JFalse { .. }) { "!" } else { "" };
            writeln!(out, "            if ({neg}inline_truthy(vm, cage, r{cond})) goto {target};")
        }
        Jmp { .. } | Jmp32 { .. } => writeln!(out, "            goto {target};"),
        JLess { a, b, .. } | Lt { a, b, .. } | Gt { a, b, .. } => {
            writeln!(out, "            if (r{a} >= FIRST_TAG_BITS || r{b} >= FIRST_TAG_BITS) goto ordinary_{pc};").unwrap();
            if let Lt { dst, .. } | Gt { dst, .. } = inst.op {
                let cmp = if matches!(inst.op, Gt { .. }) { ">" } else { "<" };
                writeln!(out, "            r{dst} = ETAG_BOOL | (u64_to_f64(r{a}) {cmp} u64_to_f64(r{b}));").unwrap();
            } else {
                writeln!(out, "            if (u64_to_f64(r{a}) < u64_to_f64(r{b})) goto {target};").unwrap();
            }
            return true;
        }
        _ => unreachable!(),
    }.unwrap();
    false
}
