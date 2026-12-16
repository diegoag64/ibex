//! Single-block numeric loops with one or more independent unit-stride array cursors.
//!
//! Tracks copies and integer offsets from loop-entry registers, groups bounds
//! checks per `(array, cursor)` pair before entering a fuel-chunked loop, and
//! falls through to the original bytecode header with exact register state and
//! remaining fuel.
//!
//! @ref LLP 0004#implementation-status-2026-12-02 — unit-stride multi-cursor affine array loops

use crate::analyze::{CountedLoop, DecodedOp::*, FuncAnalysis, Inst, RegSet, op_use_def};
use crate::emit::EmitCtx;
use crate::loop_opt::emit_unboxed_body;
use std::collections::BTreeMap;
use std::fmt::Write;

#[path = "loop_opt_words.rs"]
mod words;
#[path = "loop_opt_word_call.rs"]
pub(crate) mod word_call;

#[derive(Clone, Copy)]
enum Bound {
    TopRegister {
        limit: u8,
        inclusive: bool,
    },
    BottomRegister {
        limit: u8,
        inclusive: bool,
        inc_at_backedge: bool,
    },
    Countdown,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Origin {
    Reg(u8, i32),
    Const(i32),
    Element,
    Unknown,
}

pub(crate) struct Loop<'a> {
    body: &'a [Inst],
    /// Instruction index of the loop's exit-branch fallthrough (for bottom-tested
    /// and countdown loops) used to reset the per-loop miss counter on exit.
    exit_inst_idx: Option<usize>,
    counter: u8,
    bound: Bound,
    inputs: RegSet,
    written: RegSet,
    arrays: RegSet,
    written_arrays: RegSet,
    // At iteration i, the access at pc reads/writes `obj[entry[base] + offset + i]`.
    accesses: BTreeMap<usize, (u8, u8, i32)>,
}

/// Shared eligibility policy used by both C emission and `--aot-report`:
/// match loop headers not already handled by a specialized counted loop, plus
/// register-bounded `TypedNumericLoop`s (shifted reads / multiple cursors).
pub(crate) fn plan_affine_loops(fa: &FuncAnalysis) -> BTreeMap<usize, Loop<'_>> {
    let mut out = BTreeMap::new();
    if !fa.has_loops {
        return out;
    }
    for &pc in &fa.cfg_label_pcs {
        let typed = match fa.counted_loops.get(&pc) {
            None => false,
            Some(CountedLoop::TypedNumericLoop { top_test: None, .. }) => true,
            Some(_) => continue,
        };
        if let Some(&top) = fa.pc_to_idx.get(&pc)
            && let Some(plan) = detect(fa, top)
        {
            // Leave direct counter accesses to the existing typed emitter.
            // Only add a prefix if we proved a second cursor or a shift.
            if typed
                && plan
                    .accesses
                    .values()
                    .all(|&(_, base, off)| base == plan.counter && off == 0)
            {
                continue;
            }
            out.insert(top, plan);
        }
    }
    out
}

pub(crate) fn emit_decls(out: &mut String, plan: &BTreeMap<usize, Loop<'_>>) {
    for &top in plan.keys() {
        let _ = writeln!(out, "    uint8_t _aff_miss_{top} = 0u;");
    }
}

/// Reset the miss counter on fallthrough entry into a top-tested loop so outer
/// iterations see newly promoted `PackedDouble` storage (LLP 0031.000).
pub(crate) fn emit_preheader_reset(out: &mut String, top: usize, plan: &Loop<'_>) {
    if matches!(plan.bound, Bound::TopRegister { .. }) {
        let _ = writeln!(out, "    _aff_miss_{top} = 0u;");
    }
}

/// Index exits once. A typed tail jumps directly to the successor label.
pub(crate) fn exit_resets(plan: &BTreeMap<usize, Loop<'_>>) -> BTreeMap<usize, usize> {
    plan.iter()
        .filter_map(|(&top, lp)| lp.exit_inst_idx.map(|idx| (idx, top)))
        .collect()
}

fn detect(fa: &FuncAnalysis, top: usize) -> Option<Loop<'_>> {
    let code = &fa.insts[top..];
    let pc = code.first()?.pc;

    let (start, end, counter, bound, temps) = if let [
        Inst {
            op:
                IncDec {
                    dst: t,
                    old: n,
                    delta: -1,
                },
            ..
        },
        Inst {
            op: Mov { dst, src },
            ..
        },
        Inst {
            op: LoadZero(z), ..
        },
        Inst {
            op: Ge { dst: flag, a, b },
            ..
        },
        Inst {
            op: JTrue { cond, target },
            ..
        },
        ..,
    ] = code
    {
        if dst != n
            || src != t
            || a != t
            || b != z
            || flag != cond
            || t == z
            || n == z
            || n == flag
            || *target >= pc
        {
            return None;
        }
        let start = *fa.pc_to_idx.get(target)?;
        let mut temps = RegSet::EMPTY;
        for inst in &code[..5] {
            temps.union_with(op_use_def(inst.op, fa.meta.num_regs).1);
        }
        temps.remove(*n);
        (start, top, *n, Bound::Countdown, temps)
    } else if let Some((counter, limit, target, inclusive, test_len)) = match code[0].op {
        JLess { a, b, target } | JLessN { a, b, target } => Some((a, b, target, false, 1)),
        Le { dst, a, b } => match code.get(1).map(|i| i.op) {
            Some(JTrue { cond, target }) if cond == dst => Some((a, b, target, true, 2)),
            _ => None,
        },
        _ => None,
    } {
        if counter == limit {
            return None;
        }
        let len = test_len + 1;
        if code.get(len)?.pc != target {
            return None;
        }
        let start = top + len;
        let end = start
            + fa.insts[start..].iter().take(65).position(
                |inst| matches!(inst.op, Jmp { target } | Jmp32 { target } if target == pc),
            )?;
        if !matches!(
            code[len - 1].op,
            Jmp { target: exit } | Jmp32 { target: exit } if exit > fa.insts[end].pc
        ) {
            return None;
        }
        let mut temps = RegSet::EMPTY;
        for inst in &code[..len] {
            temps.union_with(op_use_def(inst.op, fa.meta.num_regs).1);
        }
        (
            start,
            end,
            counter,
            Bound::TopRegister { limit, inclusive },
            temps,
        )
    } else {
        let rel = code
            .iter()
            .enumerate()
            .skip(1)
            .take(64)
            .find_map(|(i, inst)| match inst.op {
                IncAndJLessN { ra, rb, target } if target == pc => Some((i, ra, rb, false, true)),
                JLessN { a, b, target } if target == pc => Some((i, a, b, false, false)),
                JLeN { a, b, target } if target == pc => Some((i, a, b, true, false)),
                _ => None,
            })?;
        let (rel_end, counter, limit, inclusive, inc_at_backedge) = rel;
        if counter == limit {
            return None;
        }
        (
            top,
            top + rel_end,
            counter,
            Bound::BottomRegister {
                limit,
                inclusive,
                inc_at_backedge,
            },
            RegSet::EMPTY,
        )
    };

    if end <= start || end - start > 64 {
        return None;
    }
    let body_first_pc = fa.insts[start].pc;
    let body_end_pc = fa.insts[end].pc;
    let has_internal_label = if matches!(bound, Bound::Countdown) {
        fa.cfg_label_pcs
            .range((body_first_pc + 1)..body_end_pc)
            .next()
            .is_some()
    } else {
        fa.cfg_label_pcs
            .range((body_first_pc + 1)..=body_end_pc)
            .next()
            .is_some()
    };
    if has_internal_label {
        return None;
    }
    // The original header runs again after the chunk; its temporaries must not
    // feed the body.
    if !temps.intersect(fa.live_in[start]).is_empty() || temps.contains(counter) {
        return None;
    }

    let body = &fa.insts[start..end];
    let inc_at_backedge = matches!(
        bound,
        Bound::BottomRegister {
            inc_at_backedge: true,
            ..
        }
    );
    let AccessPlan {
        mut inputs,
        written,
        arrays,
        written_arrays,
        accesses,
    } = analyze_accesses(
        body,
        fa.meta.num_regs,
        (!matches!(bound, Bound::Countdown)).then_some(counter),
        inc_at_backedge,
    )?;
    let changed = written.union(temps);
    match bound {
        Bound::Countdown => {
            if inputs.contains(counter) || written.contains(counter) || arrays.contains(counter) {
                return None;
            }
        }
        Bound::TopRegister { limit, .. } | Bound::BottomRegister { limit, .. } => {
            if changed.contains(limit) || arrays.contains(limit) || arrays.contains(counter) {
                return None;
            }
            inputs.insert(limit);
        }
    }
    inputs.insert(counter);

    let exit_inst_idx = match bound {
        Bound::TopRegister { .. } => None,
        Bound::BottomRegister { .. } => Some(end + 1),
        Bound::Countdown => Some(top + 5),
    };

    Some(Loop {
        body,
        exit_inst_idx,
        counter,
        bound,
        inputs,
        written,
        arrays,
        written_arrays,
        accesses,
    })
}

struct AccessPlan {
    inputs: RegSet,
    written: RegSet,
    arrays: RegSet,
    written_arrays: RegSet,
    accesses: BTreeMap<usize, (u8, u8, i32)>,
}

fn analyze_accesses(
    body: &[Inst],
    num_regs: u16,
    counter: Option<u8>,
    inc_at_backedge: bool,
) -> Option<AccessPlan> {
    let mut arrays = RegSet::EMPTY;
    let mut written_arrays = RegSet::EMPTY;
    let mut required_objects = RegSet::EMPTY;
    let mut inputs = RegSet::EMPTY;
    let mut written = RegSet::EMPTY;
    let mut accesses = BTreeMap::new();
    let mut computed_store = false;
    let mut origins = BTreeMap::new();

    for inst in body {
        let (mut uses, defs) = op_use_def(inst.op, num_regs);
        let origin = |r: u8| origins.get(&r).copied().unwrap_or(Origin::Reg(r, 0));
        let derived = match inst.op {
            // Compound indexed assignments check the receiver and coerce the
            // key before reading. Only elide RequireObject for a guarded array.
            // ToPropertyKey (549) is identity on numeric values (including -0).
            RequireObject { src } => {
                required_objects.insert(src);
                uses.remove(src);
                Origin::Unknown
            }
            Mov { src, .. }
            | CallBuiltin {
                bid: 549,
                base: src,
                argc: 1,
                ..
            } => origin(src),
            LoadZero(_) => Origin::Const(0),
            LoadI8 { imm, .. } => Origin::Const(i32::from(imm)),
            LoadI32 { imm, .. } => Origin::Const(imm),
            IncDec {
                old: src,
                delta: imm,
                ..
            }
            | AddI8N { src, imm, .. } => match origin(src) {
                Origin::Reg(r, off) => off
                    .checked_add(i32::from(imm))
                    .map_or(Origin::Unknown, |o| Origin::Reg(r, o)),
                Origin::Const(c) => c
                    .checked_add(i32::from(imm))
                    .map_or(Origin::Unknown, Origin::Const),
                Origin::Element | Origin::Unknown => Origin::Unknown,
            },
            Add { a, b, .. } | AddN { a, b, .. } => match (origin(a), origin(b)) {
                (Origin::Reg(r, off), Origin::Const(c))
                | (Origin::Const(c), Origin::Reg(r, off)) => off
                    .checked_add(c)
                    .map_or(Origin::Unknown, |o| Origin::Reg(r, o)),
                (Origin::Const(c1), Origin::Const(c2)) => {
                    c1.checked_add(c2).map_or(Origin::Unknown, Origin::Const)
                }
                _ => Origin::Unknown,
            },
            Sub { a, b, .. } | SubN { a, b, .. } => match (origin(a), origin(b)) {
                (Origin::Reg(r, off), Origin::Const(c)) => off
                    .checked_sub(c)
                    .map_or(Origin::Unknown, |o| Origin::Reg(r, o)),
                (Origin::Const(c1), Origin::Const(c2)) => {
                    c1.checked_sub(c2).map_or(Origin::Unknown, Origin::Const)
                }
                _ => Origin::Unknown,
            },
            GetByVal { obj, key, .. } | PutByVal { obj, key, .. } => {
                if obj == key || matches!(inst.op, PutByVal { val, .. } if val == obj) {
                    return None;
                }
                arrays.insert(obj);
                if let PutByVal { val, .. } = inst.op {
                    computed_store |= origin(val) != Origin::Element;
                    written_arrays.insert(obj);
                }
                uses.remove(obj);
                let Origin::Reg(base, offset) = origin(key) else {
                    return None;
                };
                accesses.insert(inst.pc, (obj, base, offset));
                Origin::Element
            }
            LoadConstF64 { .. }
            | Mul { .. }
            | MulN { .. }
            | Div { .. }
            | DivN { .. }
            | Mod { .. }
            | Neg { .. }
            | BitAnd { .. }
            | BitOr { .. }
            | BitXor { .. }
            | BitNot { .. }
            | BitAndI8N { .. }
            | BitAndU16N { .. }
            | Shl { .. }
            | Shr { .. }
            | UShr { .. }
            | ShlI8 { .. }
            | ShrI8 { .. }
            | UShrI8 { .. } => Origin::Unknown,
            _ => return None,
        };
        for r in defs.iter() {
            origins.insert(r, derived);
        }
        inputs.union_with(uses.difference(written));
        written.union_with(defs);
    }

    let is_unit_cursor = |r: u8| -> bool {
        if inc_at_backedge && Some(r) == counter {
            !written.contains(r)
        } else {
            origins.get(&r) == Some(&Origin::Reg(r, 1))
        }
    };

    // A raw copy offers no evidence of numeric elements. Even one failed
    // probe per call is expensive for short object or string transfers.
    if counter.is_some_and(|r| !is_unit_cursor(r))
        || arrays.is_empty()
        || (!written_arrays.is_empty() && !computed_store)
        || !required_objects.difference(arrays).is_empty()
        || !arrays.intersect(inputs.union(written)).is_empty()
        || accesses.values().any(|&(_, base, _)| !is_unit_cursor(base))
    {
        return None;
    }

    Some(AccessPlan {
        inputs,
        written,
        arrays,
        written_arrays,
        accesses,
    })
}

pub(crate) fn emit_array_guard(out: &mut String, r: u8, is_written: bool, checked: bool) {
    let ptr_ty = if is_written {
        "uint8_t *"
    } else {
        "const uint8_t *"
    };
    let resolve_fn = if is_written {
        "ept_resolve_typed_array_rw"
    } else {
        "ept_resolve_typed_array_ro"
    };
    let arr_flags = if is_written {
        "0xffu | FLAG_FROZEN | FLAG_ARRAY_HAS_INDEX_PROPS"
    } else {
        "0xffu | FLAG_ARRAY_HAS_INDEX_PROPS"
    };
    let ta_flags = if is_written {
        "0xffu | FLAG_TA_AUTO_LEN | FLAG_FROZEN"
    } else {
        "0xffu | FLAG_TA_AUTO_LEN"
    };
    let max_kind = if checked { 2u32 } else { 0u32 };

    let _ = writeln!(out, "        if ((r{r} & PTAG_MASK) != PTAG_OBJECT) break;");
    let _ = writeln!(
        out,
        "        {ptr_ty}_data{r}; uint32_t _len{r}, _kind{r}; {{"
    );
    let _ = writeln!(
        out,
        "            {ptr_ty}_a = cage + (uint32_t)r{r}; uint32_t _m; memcpy(&_m, _a, 4);"
    );
    let _ = writeln!(
        out,
        "            if ((_m & ({arr_flags})) == CELL_ARRAY && (_m >> 16) <= {max_kind}u) {{"
    );
    let _ = writeln!(
        out,
        "                _kind{r} = _m >> 16; uint32_t _s, _p, _dl; memcpy(&_len{r}, _a + OFF_HDR_EXTRA, 4); memcpy(&_s, _a + OFF_ARR_STORAGE, 4); memcpy(&_p, _a + OFF_ARR_PROPS, 4); if (_p || !_s) break;"
    );
    // DoubleArrayCell and SmallValueArrayCell share len (+8) and data (+16) offsets (c_abi_parity.rs).
    let _ = writeln!(
        out,
        "                memcpy(&_dl, cage + _s + OFF_DA_LEN, 4); if (_dl < _len{r}) _len{r} = _dl; _data{r} = cage + _s + OFF_DA_ELEMS;"
    );
    let _ = writeln!(
        out,
        "            }} else if ((_m & ({ta_flags})) == CELL_TYPED_ARRAY && (_m >> 16) == 8u) {{"
    );
    let _ = writeln!(
        out,
        "                uint32_t _abo, _av, _al, _abm, _tah, _abh; {ptr_ty}_dp; memcpy(&_abo, _a + OFF_TA_BUFFER, 4); memcpy(&_tah, _a + OFF_TA_EPT, 4); if (!_abo || !_tah || !{resolve_fn}(vm, _a, &_dp, &_av)) break;"
    );
    let _ = writeln!(
        out,
        "                memcpy(&_abm, cage + _abo, 4); memcpy(&_abh, cage + _abo + OFF_AB_EPT, 4); if ((_abm & (0xffu | FLAG_AB_RESIZABLE)) != CELL_ARRAY_BUFFER || _abh != _tah) break;"
    );
    let _ = writeln!(
        out,
        "                memcpy(&_al, _a + OFF_HDR_EXTRA, 4); uint32_t _maxe = _av >> 3; _len{r} = _al < _maxe ? _al : _maxe; _data{r} = _dp; _kind{r} = 0u;"
    );
    let _ = writeln!(out, "            }} else break; }}");
}

pub(crate) fn emit_affine_loop(out: &mut String, ctx: &EmitCtx<'_>, top: usize, plan: &Loop<'_>) {
    let n = plan.counter;
    // SmallValue accesses can bail out inside a chunk. Only allow them when
    // every possible bailout precedes the iteration's first observable store.
    let mut stored = false;
    let checked = plan.body.iter().all(|inst| match inst.op {
        GetByVal { .. } => !stored,
        PutByVal { .. } => !std::mem::replace(&mut stored, true),
        _ => true,
    });
    let mut carried = plan.written.intersect(ctx.fa.live_in[top]);
    let inc_at_backedge = matches!(
        plan.bound,
        Bound::BottomRegister {
            inc_at_backedge: true,
            ..
        }
    );
    if inc_at_backedge {
        carried.insert(n);
    }

    // Suppress retries for this traversal after a failed guard or a
    // partial chunk. Alternating holes must not trigger a probe per pair.
    let _ = writeln!(
        out,
        "    if (__builtin_expect(!_aff_miss_{top}, 1)) do {{ /* unit-stride affine array loop */"
    );
    // Leave at least one fuel unit for the original backedge so OSR pauses
    // always observe the exact bytecode PC and header temporaries.
    out.push_str("        if (budget <= 1u) break;\n");
    let _ = writeln!(out, "        _aff_miss_{top} = 1u;");
    for r in plan.inputs.iter() {
        let _ = writeln!(out, "        if (r{r} >= FIRST_TAG_BITS) break;");
    }
    for r in plan.inputs.union(plan.written).iter() {
        if plan.inputs.contains(r) {
            let _ = writeln!(out, "        double _d{r} = u64_to_f64(r{r});");
        } else {
            let _ = writeln!(out, "        double _d{r};");
        }
    }
    let _ = writeln!(
        out,
        "        if (!(_d{n} >= 0.0 && _d{n} <= 2147483647.0 && (double)(uint32_t)_d{n} == _d{n})) break;"
    );
    match plan.bound {
        Bound::Countdown => {
            let _ = writeln!(out, "        uint32_t _count = (uint32_t)_d{n};");
        }
        Bound::TopRegister { limit, inclusive } => {
            let eq = u8::from(inclusive);
            let _ = writeln!(
                out,
                "        if (!(_d{limit} >= 0.0 && _d{limit} <= 2147483647.0 && (double)(uint32_t)_d{limit} == _d{limit})) break;"
            );
            let _ = writeln!(
                out,
                "        if (_d{limit} < _d{n}) {{ _aff_miss_{top} = 0u; break; }}"
            );
            let _ = writeln!(
                out,
                "        uint32_t _count = (uint32_t)_d{limit} - (uint32_t)_d{n} + {eq}u;"
            );
        }
        Bound::BottomRegister {
            limit, inclusive, ..
        } => {
            let _ = writeln!(
                out,
                "        if (!(_d{limit} >= 0.0 && _d{limit} <= 2147483647.0 && (double)(uint32_t)_d{limit} == _d{limit})) break;"
            );
            let _ = writeln!(
                out,
                "        if (_d{limit} <= _d{n}) {{ _aff_miss_{top} = 0u; break; }}"
            );
            let sub = u8::from(!inclusive);
            let _ = writeln!(
                out,
                "        uint32_t _count = (uint32_t)_d{limit} - (uint32_t)_d{n} - {sub}u;"
            );
        }
    }
    let _ = writeln!(
        out,
        "        if (_count >= budget) _count = budget - 1u; if (!_count) {{ _aff_miss_{top} = 0u; break; }}"
    );

    for r in plan.arrays.iter() {
        emit_array_guard(out, r, plan.written_arrays.contains(r), checked);
    }

    let mut cursors = emit_ranges(out, n, &plan.accesses);
    if !matches!(plan.bound, Bound::Countdown) {
        cursors.insert(n);
    }

    // Reconstruct exact unit-stride cursors from the completed iteration count
    // rather than carrying floating-point recurrences across bailout boundaries.
    let saved = carried.difference(cursors);
    for r in saved.iter() {
        let _ = writeln!(out, "        double _last{r};");
    }
    out.push_str("        uint32_t _i = 0u;\n");
    if checked {
        words::emit(out, plan, cursors, saved);
        // Keep bailouts out of the dense double loop so the C compiler can
        // vectorize non-overlapping arrays while preserving alias order.
        out.push_str("        if (1");
        for r in plan.arrays.iter() {
            let _ = write!(out, " && !_kind{r}");
        }
        out.push_str(") {\n");
        emit_chunk(
            out,
            ctx.view,
            plan.body,
            saved,
            false,
            inc_at_backedge.then_some(n),
        );
        out.push_str("        } else\n");
    }
    emit_chunk(
        out,
        ctx.view,
        plan.body,
        saved,
        checked,
        inc_at_backedge.then_some(n),
    );

    // Commit only completed iterations and fall through to the original header.
    let _ = writeln!(
        out,
        "        if (!_i) break; _aff_miss_{top} = (_i != _count); budget -= _i;"
    );
    if matches!(plan.bound, Bound::Countdown) {
        let _ = writeln!(out, "        r{n} = f64_to_u64(_d{n} - (double)_i);");
    }
    for r in carried.intersect(cursors).iter() {
        let _ = writeln!(
            out,
            "        r{r} = f64_to_u64(u64_to_f64(r{r}) + (double)_i);"
        );
    }
    for r in saved.iter() {
        let _ = writeln!(out, "        r{r} = f64_to_u64(_last{r});");
    }
    out.push_str("    } while (0);\n");
}

fn emit_ranges(out: &mut String, n: u8, accesses: &BTreeMap<usize, (u8, u8, i32)>) -> RegSet {
    let mut cursors = RegSet::EMPTY;
    let mut ranges: BTreeMap<(u8, u8), (i32, i32)> = BTreeMap::new();
    for &(obj, base, offset) in accesses.values() {
        cursors.insert(base);
        ranges
            .entry((obj, base))
            .and_modify(|(lo, hi)| {
                *lo = (*lo).min(offset);
                *hi = (*hi).max(offset);
            })
            .or_insert((offset, offset));
    }
    for base in cursors.iter() {
        if base != n {
            let _ = writeln!(
                out,
                "        if (!(_d{base} >= -2147483648.0 && _d{base} <= 4294967295.0 && (double)(int64_t)_d{base} == _d{base})) break;"
            );
        }
    }
    for ((obj, base), (lo, hi)) in ranges {
        let _ = writeln!(
            out,
            "        if (!(_d{base} + (double)({lo}LL) >= 0.0 && _d{base} + (double)({hi}LL) + (double)_count <= (double)_len{obj})) break;"
        );
    }
    for (&at, &(_, base, offset)) in accesses {
        let _ = writeln!(
            out,
            "        size_t _key{at} = (size_t)(_d{base} + (double)({offset}LL));"
        );
    }
    cursors
}

// @ref LLP 0031.001#unit-stride-prefixes — reuse the packed guards and scalar tail.
pub(crate) fn emit_captured_prefix(
    out: &mut String,
    view: &ibex_bc::ModuleView<'_>,
    body: &[Inst],
    n: u8,
    inclusive: bool,
) {
    let Some(plan) = analyze_accesses(body, 256, Some(n), true) else {
        return;
    };
    out.push_str("            do { /* captured cursor ranges */\n");
    let _ = writeln!(
        out,
        "        if (!((r{n} >> 63) == 0u && _d_tlim <= 2147483647.0 && (double)(uint32_t)_d{n} == _d{n} && (double)(uint32_t)_d_tlim == _d_tlim)) break;"
    );
    // The enclosing guard proves start <= limit. Leave one iteration and
    // one fuel unit to the scalar loop, including all live-out handling.
    let tail = u8::from(!inclusive);
    let _ = writeln!(
        out,
        "        uint32_t _count = (uint32_t)_d_tlim - (uint32_t)_d{n} - {tail}u;"
    );
    out.push_str(
        "        if (budget <= 1u || !_count) break; if (_count >= budget) _count = budget - 1u;\n",
    );
    for r in plan.arrays.iter() {
        let _ = writeln!(out, "        uint32_t _len{r} = _tlen_{r};");
        let _ = writeln!(
            out,
            "        {}uint8_t *_data{r} = _tdp_{r};",
            if plan.written_arrays.contains(r) {
                ""
            } else {
                "const "
            }
        );
    }
    emit_ranges(out, n, &plan.accesses);
    out.push_str("        uint32_t _i = 0u;\n");
    emit_chunk(out, view, body, RegSet::EMPTY, false, Some(n));
    out.push_str("        budget -= _count; _it_done = 1u;\n            } while (0);\n");
}

fn emit_chunk(
    out: &mut String,
    view: &ibex_bc::ModuleView<'_>,
    body: &[Inst],
    saved: RegSet,
    checked: bool,
    increment: Option<u8>,
) {
    // Use __builtin_memcpy so fortified Darwin libc macros do not inhibit vectorization.
    out.push_str("        for (; _i < _count; ++_i) {\n");
    for inst in body {
        let at = inst.pc;
        match inst.op {
            GetByVal { obj, dst, .. } => {
                if checked {
                    let _ = writeln!(
                        out,
                        "            if (_kind{obj}) {{ uint32_t sv; __builtin_memcpy(&sv, _data{obj} + (_key{at} + _i) * 4u, 4);"
                    );
                    let _ = writeln!(
                        out,
                        "                if ((sv & STAG_MASK) == STAG_SMI) _d{dst} = (double)((int32_t)sv >> 3); else if ((sv & STAG_MASK) == STAG_BOXED_DOUBLE) __builtin_memcpy(&_d{dst}, cage + (sv & ~7u) + OFF_BD_VALUE, 8); else break; }} else"
                    );
                }
                let _ = writeln!(
                    out,
                    "            __builtin_memcpy(&_d{dst}, _data{obj} + (_key{at} + _i) * 8u, 8);"
                );
            }
            PutByVal { obj, val, .. } => {
                if checked {
                    let _ = writeln!(
                        out,
                        "            if (_kind{obj}) {{ uint32_t old, sv; uint8_t *slot = _data{obj} + (_key{at} + _i) * 4u;"
                    );
                    // @ref LLP 0031.000#review-refinements — raw SMI stores never
                    // sample or promote, so cached backing survives aliased writes.
                    let _ = writeln!(
                        out,
                        "                __builtin_memcpy(&old, slot, 4); if (old == SV_EMPTY || !pack_sv_noalloc(f64_to_u64(_d{val}), &sv)) break; __builtin_memcpy(slot, &sv, 4); }} else"
                    );
                }
                let _ = writeln!(
                    out,
                    "            {{ uint64_t bits = f64_to_u64(_d{val}); __builtin_memcpy(_data{obj} + (_key{at} + _i) * 8u, &bits, 8); }}"
                );
            }
            RequireObject { .. } => {}
            CallBuiltin {
                dst,
                base: old,
                bid: 549,
                argc: 1,
            }
            | IncDec { dst, old, delta: 0 } => {
                if dst != old {
                    let _ = writeln!(out, "            _d{dst} = _d{old};");
                }
            }
            IncDec { dst, old, delta } => {
                let _ = writeln!(out, "            _d{dst} = _d{old} + (double)({delta});");
            }
            _ => emit_unboxed_body(out, view, std::slice::from_ref(inst), None, "            "),
        }
    }
    if let Some(n) = increment {
        let _ = writeln!(out, "            _d{n} += 1.0;");
    }
    for r in saved.iter() {
        let _ = writeln!(out, "            _last{r} = _d{r};");
    }
    out.push_str("        }\n");
}
