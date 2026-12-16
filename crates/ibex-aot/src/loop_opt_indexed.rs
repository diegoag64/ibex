//! Numeric loops with forward branches and data-dependent dense array indices.
//! @ref LLP 0004#indexed-array-loops — replay a failed iteration before its first effect

use super::Context;
use crate::analyze::{DecodedOp::*, FuncAnalysis, Inst, RegSet, op_use_def};
use crate::loop_opt::emit_unboxed_body;
use std::fmt::Write;

struct IndexedLoop<'a> {
    body: &'a [Inst],
    exit_jump: usize,
    arrays: RegSet,
    output: u8,
    cells: RegSet,
    numbers: RegSet,
    written: RegSet,
}

fn detect(fa: &FuncAnalysis, top: usize) -> Option<IndexedLoop<'_>> {
    let code = &fa.insts[top..];
    let pc = code.first()?.pc;
    // One top test, possibly loading a captured bound, and one unconditional
    // backedge. All branches inside the body must stay within the iteration.
    let test = usize::from(matches!(code[0].op, LoadCell { .. }));
    let (exit, start) = match code.get(test)?.op {
        JLess { target, .. } | JLessN { target, .. } => (test + 1, target),
        Le { .. } | Lt { .. } | Gt { .. } | Ge { .. } => {
            let JTrue { target, .. } = code.get(test + 1)?.op else {
                return None;
            };
            (test + 2, target)
        }
        _ => return None,
    };
    if code.get(exit + 1)?.pc != start {
        return None;
    }
    // The access mask has one bit per instruction. Bound code growth too.
    let end = code
        .iter()
        .take(81)
        .position(|inst| matches!(inst.op, Jmp { target } | Jmp32 { target } if target == pc))?;
    if !matches!(code[exit].op, Jmp { target } | Jmp32 { target } if target > code[end].pc) {
        return None;
    }
    let body = &code[..end];
    let mut arrays = RegSet::EMPTY;
    let mut cells = RegSet::EMPTY;
    let mut numbers = RegSet::EMPTY;
    let mut written = RegSet::EMPTY;
    let mut store = None;
    let mut branched = false;
    for (i, inst) in body.iter().enumerate() {
        let (mut uses, defs) = op_use_def(inst.op, fa.meta.num_regs);
        let mut branch = None;
        match inst.op {
            Jmp { .. } | Jmp32 { .. } if i == exit => {}
            Jmp { target } | Jmp32 { target } | JLess { target, .. } | JLessN { target, .. } => {
                branch = Some(target);
            }
            // A comparison result can be represented as 0/1 only if the
            // adjacent branch is its sole consumer and has no other entry.
            Gt { dst, .. } | Ge { dst, .. } | Lt { dst, .. } | Le { dst, .. } => {
                if !matches!(body.get(i + 1)?.op, JTrue { cond, .. } | JFalse { cond, .. } if cond == dst)
                    || fa.label_pcs.contains(&body[i + 1].pc)
                    || fa.live_after[top + i + 1].contains(dst)
                {
                    return None;
                }
            }
            JTrue { target, .. } | JFalse { target, .. } => {
                if !matches!(
                    body[i.checked_sub(1)?].op,
                    Gt { .. } | Ge { .. } | Lt { .. } | Le { .. }
                ) {
                    return None;
                }
                branch = Some(target);
            }
            LoadCell { cell, .. } => {
                uses.remove(cell);
                cells.insert(cell);
            }
            GetByVal { obj, key, .. } | PutByVal { obj, key, .. } => {
                // A failed guard replays this iteration. No read, second
                // store or other fallible operation may follow the store.
                if store.is_some()
                    || obj == key
                    || matches!(inst.op, PutByVal { val, .. } if val == obj)
                {
                    return None;
                }
                if matches!(inst.op, PutByVal { .. }) {
                    store = Some(obj);
                }
                uses.remove(obj);
                arrays.insert(obj);
            }
            Mov { .. }
            | LoadZero(_)
            | LoadI8 { .. }
            | LoadI32 { .. }
            | LoadConstF64 { .. }
            | IncDec { .. }
            | AddI8N { .. }
            | Add { .. }
            | AddN { .. }
            | Sub { .. }
            | SubN { .. }
            | Mul { .. }
            | MulN { .. }
            | Div { .. }
            | DivN { .. }
            | Neg { .. }
            | ShlI8 { .. }
            | BitOr { .. }
            | BitAnd { .. }
            | BitXor { .. } => {}
            _ => return None,
        }
        if let Some(target) = branch {
            if target <= inst.pc || target >= code[end].pc {
                return None;
            }
            branched |= i > exit;
        }
        numbers.union_with(uses.union(defs));
        written.union_with(defs);
    }
    // Hoist guards only for rooted references. Unreachable instructions
    // can mention a register that was dead at the previous safepoint.
    let references = arrays.union(cells);
    if !branched
        || !arrays.intersect(cells).is_empty()
        || !numbers.intersect(references).is_empty()
        || !references.difference(fa.live_in[top]).is_empty()
    {
        return None;
    }
    Some(IndexedLoop {
        body,
        exit_jump: exit,
        arrays,
        output: store?,
        cells,
        numbers,
        written,
    })
}

// A leading ++pos is executed once on every body path. Its temporary
// and the assigned register can both index several different arrays.
// @ref LLP 0004#indexed-array-loops — guard before the first effect
struct Cursor {
    reg: u8,
    dst: u8,
    arrays: RegSet,
    accesses: u128,
}

fn shared_cursor(plan: &IndexedLoop<'_>, nregs: u16, live: RegSet) -> Option<Cursor> {
    let first = plan.exit_jump + 1;
    let (reg, dst) = match plan.body.get(first)?.op {
        AddI8N { dst, src, imm: 1 }
        | IncDec {
            dst,
            old: src,
            delta: 1,
        } => (src, dst),
        _ => return None,
    };
    if !live.contains(reg) {
        return None;
    }
    let assignment = first + usize::from(dst != reg);
    if dst != reg
        && !matches!(plan.body.get(assignment)?.op, Mov { dst: d, src: s } if d == reg && s == dst)
    {
        return None;
    }
    let mut aliases = RegSet::EMPTY;
    aliases.insert(reg);
    aliases.insert(dst);
    let mut arrays = RegSet::EMPTY;
    let mut accesses = 0u128;
    for (i, inst) in plan.body.iter().enumerate() {
        let defs = op_use_def(inst.op, nregs).1;
        if defs.contains(reg) && i != assignment {
            return None;
        }
        if i <= assignment {
            continue;
        }
        if let GetByVal { obj, key, .. } | PutByVal { obj, key, .. } = inst.op
            && aliases.contains(key)
        {
            arrays.insert(obj);
            accesses |= 1u128 << i;
        }
        // Even conditional definitions invalidate the alias.
        aliases = aliases.difference(defs);
    }
    (accesses.count_ones() >= 2).then_some(Cursor {
        reg,
        dst,
        arrays,
        accesses,
    })
}

pub(super) fn emit(ctx: &Context<'_>, top: usize) -> Option<String> {
    let plan = detect(ctx.fa, top)?;
    let mut code = String::new();
    let out = &mut code;
    let live = ctx.fa.live_in[top];
    out.push_str("    do { /* indexed array loop */\n");
    for r in plan.numbers.iter() {
        if live.contains(r) {
            let _ = writeln!(
                out,
                "        if (r{r} >= FIRST_TAG_BITS) break; double _d{r} = u64_to_f64(r{r});"
            );
        } else {
            let _ = writeln!(out, "        double _d{r};");
        }
    }
    // No calls, allocation or cell writes can invalidate these guards.
    for r in plan.cells.iter() {
        let _ = writeln!(out, "        if ((r{r} & PTAG_MASK) != PTAG_CELL) break;");
        let _ = writeln!(
            out,
            "        double _cell{r}; {{ uint32_t sv; memcpy(&sv, cage + (uint32_t)r{r} + OFF_UPVAL_VALUE, 4);"
        );
        let _ = writeln!(
            out,
            "            uint64_t v = unpack_sv(cage, sv); if (v >= FIRST_TAG_BITS) break; _cell{r} = u64_to_f64(v); }}"
        );
    }
    for r in plan.arrays.iter() {
        crate::loop_opt::affine::emit_array_guard(out, r, r == plan.output, false);
    }
    let cursor = shared_cursor(&plan, ctx.fa.meta.num_regs, live);
    if let Some(c) = &cursor {
        let r = c.reg;
        // Test the actual JS sum, so an initial -1 is valid. The minimum
        // length is at most UINT32_MAX and bounds every subsequent increment.
        let _ = writeln!(
            out,
            "        double _first = _d{r} + 1.0; uint32_t _next = (uint32_t)js_to_i32(_first); if ((double)_next != _first) break;"
        );
        out.push_str("        uint32_t _limit = UINT32_MAX;\n");
        for a in c.arrays.iter() {
            let _ = writeln!(out, "        if (_len{a} < _limit) _limit = _len{a};");
        }
    }

    // Leave the last unit to the ordinary backedge for precise suspension.
    out.push_str("        while (budget > 1u) {\n");
    for (i, inst) in plan.body.iter().enumerate() {
        let pc = inst.pc;
        if i > 0 && ctx.fa.label_pcs.contains(&pc) {
            let _ = writeln!(out, "        ix_{top}_{pc}: ;");
        }
        if let Some(c) = &cursor
            && i == plan.exit_jump + 1
        {
            let _ = writeln!(
                out,
                "            if (_next >= _limit) break; uint32_t _pos = _next++; _d{} = (double)_pos;",
                c.dst
            );
            continue;
        }
        match inst.op {
            Jmp { .. } | Jmp32 { .. } if i == plan.exit_jump => {
                out.push_str("            break;\n")
            }
            Jmp { target } | Jmp32 { target } => {
                let _ = writeln!(out, "            goto ix_{top}_{target};");
            }
            JLess { a, b, target } | JLessN { a, b, target } => {
                let _ = writeln!(
                    out,
                    "            if (_d{a} < _d{b}) goto ix_{top}_{target};"
                );
            }
            Gt { dst, a, b } | Ge { dst, a, b } | Lt { dst, a, b } | Le { dst, a, b } => {
                let op = match inst.op {
                    Gt { .. } => ">",
                    Ge { .. } => ">=",
                    Lt { .. } => "<",
                    _ => "<=",
                };
                let _ = writeln!(out, "            _d{dst} = _d{a} {op} _d{b};");
            }
            JTrue { cond, target } | JFalse { cond, target } => {
                let invert = if matches!(inst.op, JFalse { .. }) {
                    "!"
                } else {
                    ""
                };
                let _ = writeln!(
                    out,
                    "            if ({invert}_d{cond}) goto ix_{top}_{target};"
                );
            }
            LoadCell { dst, cell } => {
                let _ = writeln!(out, "            _d{dst} = _cell{cell};");
            }
            GetByVal { obj, key, .. } | PutByVal { obj, key, .. } => {
                if cursor
                    .as_ref()
                    .is_some_and(|c| c.accesses & (1u128 << i) != 0)
                {
                    out.push_str("            { uint32_t idx = _pos;\n");
                } else {
                    // ToUint32 is defined for all doubles. The round trip rejects
                    // wrapped, non-finite and fractional keys, but accepts -0.
                    let _ = writeln!(
                        out,
                        "            {{ uint32_t idx = (uint32_t)js_to_i32(_d{key}); if ((double)idx != _d{key} || idx >= _len{obj}) break;"
                    );
                }
                let slot = format!("_data{obj} + (size_t)idx * 8u");
                if let GetByVal { dst, .. } = inst.op {
                    let _ = writeln!(out, "              memcpy(&_d{dst}, {slot}, 8); }}");
                } else if let PutByVal { val, .. } = inst.op {
                    let _ = writeln!(
                        out,
                        "              uint64_t v = f64_to_u64(_d{val}); memcpy({slot}, &v, 8); }}"
                    );
                }
            }
            IncDec { dst, old, delta: 0 } => {
                let _ = writeln!(out, "            _d{dst} = _d{old};");
            }
            _ => emit_unboxed_body(
                out,
                ctx.view,
                std::slice::from_ref(inst),
                None,
                "            ",
            ),
        }
    }
    for r in plan.written.intersect(live).iter() {
        let _ = writeln!(out, "            r{r} = f64_to_u64(_d{r});");
    }
    out.push_str("            --budget;\n        }\n    } while (0);\n");
    Some(code)
}
