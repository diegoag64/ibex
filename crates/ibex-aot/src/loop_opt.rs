//! Counted hot-loop detection and fuel-chunked vectorizable/unboxed C11 emission.
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — sound fuel-chunked hot-loop specialization

use crate::analyze::{CountedLoop, DecodedOp, Inst, RegSet, TopTest};
use ibex_bc::ModuleView;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

// @ref LLP 0031.001#recognition-and-exits — keep the captured cell live across the backedge.
fn top_test(full: &[Inst]) -> Option<(TopTest, u8, u8)> {
    use DecodedOp::*;
    let (source, rb) = match full[0].op {
        GetLength { dst, obj } => (obj, dst),
        LoadCell { dst, cell } => (cell, dst),
        _ => return None,
    };
    let (ra, limit, body, predicate) = match (full[1].op, full[2].op) {
        (JLess { a, b, target } | JLessN { a, b, target }, _) => (a, b, target, None),
        (Le { dst, a, b }, JTrue { cond, target }) if dst == cond => (a, b, target, Some(dst)),
        _ => return None,
    };
    if limit != rb || ra == rb || source == ra || source == rb
        || predicate.is_some_and(|p| [source, ra, rb].contains(&p))
    {
        return None;
    }
    let test = match full[0].op {
        GetLength { .. } if predicate.is_none() => TopTest::Length(source),
        LoadCell { .. } => TopTest::Cell { source, predicate },
        _ => return None,
    };
    let last = full.last()?.op;
    let unit = match last {
        AddI8N { dst, src, imm: 1 } => dst == ra && src == ra,
        IncDec { dst, old, delta: 1 } => dst == ra && old == ra && matches!(test, TopTest::Cell { .. }),
        _ => false,
    };
    (unit && full.get(test.header_len())?.pc == body).then_some((test, ra, rb))
}

/// Scan a function's decoded instructions for single-block counted loops ending in `IncAndJLessN`
/// that can be safely specialized into fuel-chunked vectorized or unboxed native C loops.
pub fn detect_counted_loops(
    insts: &[Inst],
    label_pcs: &mut BTreeSet<usize>,
) -> BTreeMap<usize, CountedLoop> {
    let mut out = BTreeMap::new();
    let mut pc_to_idx = BTreeMap::new();
    for (idx, inst) in insts.iter().enumerate() {
        pc_to_idx.insert(inst.pc, idx);
    }

    for (inc_idx, inst) in insts.iter().enumerate() {
        // Top-tested array length or captured numeric bound.
        if let DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } = inst.op
            && target < inst.pc
            && let Some(&top_idx) = pc_to_idx.get(&target)
            && inc_idx >= top_idx + 5
        {
            let full = &insts[top_idx..inc_idx];
            if let Some((test, ra, rb)) = top_test(full)
                && let DecodedOp::Jmp { target: exit_pc } | DecodedOp::Jmp32 { target: exit_pc } =
                    full[test.header_len() - 1].op
                && pc_to_idx.contains_key(&exit_pc)
                && exit_pc > inst.pc
                && label_pcs.range((target + 1)..=inst.pc).all(|&p| p == full[test.header_len()].pc)
            {
                let inner = &full[test.header_len()..full.len() - 1];
                if let TopTest::Length(len_obj) = test
                    && inner.len() == 2
                    && let DecodedOp::GetByVal { dst: elem, obj: obj2, key: ra2 } = inner[0].op
                    && obj2 == len_obj
                    && ra2 == ra
                    && let DecodedOp::Add { dst: acc, a, b } | DecodedOp::AddN { dst: acc, a, b } =
                        inner[1].op
                    && ((a == acc && b == elem) || (a == elem && b == acc))
                    && len_obj != acc
                    && len_obj != elem
                    && acc != ra
                    && acc != rb
                    && acc != elem
                    && ra != elem
                {
                    label_pcs.insert(exit_pc);
                    out.insert(
                        target,
                        CountedLoop::Uint8Sum {
                            loop_top: target,
                            after_pc: exit_pc,
                            obj: len_obj,
                            ra,
                            rb,
                            acc,
                            elem,
                            top_tested: true,
                        },
                    );
                    continue;
                }
                if let Some(tnl) = analyze_typed_numeric_loop(
                    inner,
                    target,
                    inc_idx,
                    exit_pc,
                    ra,
                    rb,
                    true,
                    test.predicate().is_some(),
                    Some(test),
                ) {
                    label_pcs.insert(exit_pc);
                    for bi in inner {
                        if matches!(bi.op, DecodedOp::GetByVal { .. } | DecodedOp::PutByVal { .. }) {
                            label_pcs.insert(bi.pc);
                        }
                    }
                    out.insert(target, tnl);
                    continue;
                }
            }
        }
        let (ra, rb, target, inc_at_backedge, is_le) = match inst.op {
            DecodedOp::IncAndJLessN { ra, rb, target } => (ra, rb, target, true, false),
            DecodedOp::JLessN { a, b, target } => (a, b, target, false, false),
            DecodedOp::JLeN { a, b, target } => (a, b, target, false, true),
            _ => continue,
        };
        if target >= inst.pc || ra == rb {
            continue;
        }
        let Some(&top_idx) = pc_to_idx.get(&target) else {
            continue;
        };
        let after_pc = inst.pc + inst.len;
        let body = &insts[top_idx..inc_idx];
        if body.is_empty() {
            continue;
        }
        // Check for hoisted 1-byte string `charCodeAt(i)` loops (which may have an internal
        // conditional skip jumping directly to `inst.pc`, e.g. `if (s.charCodeAt(i) === 10) c++`).
        if inc_at_backedge {
            let has_non_inc_label = label_pcs.range((target + 1)..inst.pc).next().is_some();
            if let Some(sbl) = crate::loop_opt_str::analyze_string_byte_loop(
                body,
                target,
                inst.pc,
                after_pc,
                ra,
                rb,
                has_non_inc_label,
            ) {
                out.insert(target, sbl);
                continue;
            }
        }
        // Only a guarded call may have a single interior destination, immediately
        // after its throw. Keep the label in the ordinary bytecode path.
        let mut interior = label_pcs.range((target + 1)..=inst.pc);
        if let Some(&ready) = interior.next() {
            if inc_at_backedge && interior.next().is_none()
                && let Some(cll) = crate::loop_opt_call::analyze_call_leaf_loop(
                    body, target, inc_idx, ra, rb, Some(ready),
                )
            {
                out.insert(target, cll);
            }
            continue;
        }

        if inc_at_backedge {
            // Pattern 1: Uint8Array accumulation loop (`j7-u8-16m`):
            //   GetByVal elem, obj, ra
            //   Add/AddN acc, acc, elem (or acc, elem, acc)
            //   IncAndJLessN ra, rb, -> target
            if body.len() == 2
                && let DecodedOp::GetByVal { dst: elem, obj, key } = body[0].op
                && key == ra
                && let DecodedOp::Add { dst: acc, a, b } | DecodedOp::AddN { dst: acc, a, b } =
                    body[1].op
                && ((a == acc && b == elem) || (a == elem && b == acc))
                && obj != ra
                && obj != rb
                && obj != acc
                && obj != elem
                && acc != ra
                && acc != rb
                && acc != elem
                && elem != ra
                && elem != rb
            {
                label_pcs.insert(after_pc);
                out.insert(
                    target,
                    CountedLoop::Uint8Sum {
                        loop_top: target,
                        after_pc,
                        obj,
                        ra,
                        rb,
                        acc,
                        elem,
                        top_tested: false,
                    },
                );
                continue;
            }

            // Pattern 2: Pure single-block numeric loop (`m-loop`, tight numeric kernels).
            if let Some(pure) = analyze_pure_numeric_loop(body, target, inc_idx, after_pc, ra, rb) {
                label_pcs.insert(after_pc);
                out.insert(target, pure);
                continue;
            }

            // Pattern 3: Read-only dense array + GetById PIC numeric reduction loop (`j1-*`).
            if let Some(dar) = analyze_dense_array_read_loop(body, target, inc_idx, ra, rb) {
                out.insert(target, dar);
                continue;
            }

            // Pattern 3b: Single-block counted loop calling an invariant pure-numeric leaf
            // (`Call0..3` or `CallProp0`, e.g. `m-call0`, `m-call1`, `m-call3`, `m-call-method`).
            if let Some(cll) =
                crate::loop_opt_call::analyze_call_leaf_loop(body, target, inc_idx, ra, rb, None)
            {
                out.insert(target, cll);
                continue;
            }
        }

        // Pattern 4: TypedArray / PackedDoubles read+write unboxed numeric/bitwise loop
        // (supports IncAndJLessN, JLessN, and JLeN backedges + arbitrary numeric indices).
        if let Some(tnl) =
            analyze_typed_numeric_loop(body, target, inc_idx, after_pc, ra, rb, inc_at_backedge, is_le, None)
        {
            label_pcs.insert(after_pc);
            for bi in body {
                if matches!(bi.op, DecodedOp::GetByVal { .. } | DecodedOp::PutByVal { .. }) {
                    label_pcs.insert(bi.pc);
                }
            }
            out.insert(target, tnl);
        }
    }

    out
}

fn analyze_dense_array_read_loop(
    body: &[Inst],
    loop_top: usize,
    inc_idx: usize,
    ra: u8,
    rb: u8,
) -> Option<CountedLoop> {
    if body.len() > 32 {
        return None;
    }
    let mut arr_reg: Option<u8> = None;
    let mut elem_regs = BTreeSet::new();
    let mut written_nums = BTreeSet::new();
    let mut live_in_nums = BTreeSet::new();
    let mut all_num_regs = BTreeSet::new();
    let mut has_get_by_id = false;

    for inst in body {
        match inst.op {
            DecodedOp::GetByVal { dst, obj, key } => {
                if key != ra || obj == ra || obj == rb || dst == ra || dst == rb || dst == obj {
                    return None;
                }
                if let Some(prev) = arr_reg {
                    if prev != obj {
                        return None;
                    }
                } else {
                    arr_reg = Some(obj);
                }
                if written_nums.contains(&dst) || live_in_nums.contains(&dst) {
                    return None;
                }
                elem_regs.insert(dst);
            }
            DecodedOp::GetById { dst, obj, .. } => {
                if !elem_regs.contains(&obj) || dst == ra || dst == rb || Some(dst) == arr_reg {
                    return None;
                }
                if elem_regs.contains(&dst) {
                    return None;
                }
                has_get_by_id = true;
                written_nums.insert(dst);
                all_num_regs.insert(dst);
            }
            DecodedOp::Mov { dst, src } => {
                if elem_regs.contains(&src)
                    || elem_regs.contains(&dst)
                    || dst == ra
                    || dst == rb
                    || Some(dst) == arr_reg
                    || Some(src) == arr_reg
                {
                    return None;
                }
                if !written_nums.contains(&src) && src != ra {
                    live_in_nums.insert(src);
                }
                all_num_regs.insert(src);
                written_nums.insert(dst);
                all_num_regs.insert(dst);
            }
            DecodedOp::LoadZero(dst)
            | DecodedOp::LoadI8 { dst, .. }
            | DecodedOp::LoadI32 { dst, .. }
            | DecodedOp::LoadConstF64 { dst, .. } => {
                if elem_regs.contains(&dst) || dst == ra || dst == rb || Some(dst) == arr_reg {
                    return None;
                }
                written_nums.insert(dst);
                all_num_regs.insert(dst);
            }
            DecodedOp::Add { dst, a, b }
            | DecodedOp::AddN { dst, a, b }
            | DecodedOp::Sub { dst, a, b }
            | DecodedOp::SubN { dst, a, b }
            | DecodedOp::Mul { dst, a, b }
            | DecodedOp::MulN { dst, a, b }
            | DecodedOp::Div { dst, a, b }
            | DecodedOp::DivN { dst, a, b }
            | DecodedOp::Mod { dst, a, b }
            | DecodedOp::BitAnd { dst, a, b }
            | DecodedOp::BitOr { dst, a, b }
            | DecodedOp::BitXor { dst, a, b }
            | DecodedOp::Shl { dst, a, b }
            | DecodedOp::Shr { dst, a, b }
            | DecodedOp::UShr { dst, a, b } => {
                if elem_regs.contains(&a)
                    || elem_regs.contains(&b)
                    || elem_regs.contains(&dst)
                    || dst == ra
                    || dst == rb
                    || Some(dst) == arr_reg
                    || Some(a) == arr_reg
                    || Some(b) == arr_reg
                {
                    return None;
                }
                if !written_nums.contains(&a) && a != ra {
                    live_in_nums.insert(a);
                }
                if !written_nums.contains(&b) && b != ra {
                    live_in_nums.insert(b);
                }
                all_num_regs.insert(a);
                all_num_regs.insert(b);
                written_nums.insert(dst);
                all_num_regs.insert(dst);
            }
            DecodedOp::Neg { dst, src }
            | DecodedOp::BitNot { dst, src }
            | DecodedOp::AddI8N { dst, src, .. }
            | DecodedOp::BitAndI8N { dst, src, .. }
            | DecodedOp::BitAndU16N { dst, src, .. }
            | DecodedOp::ShlI8 { dst, src, .. }
            | DecodedOp::ShrI8 { dst, src, .. }
            | DecodedOp::UShrI8 { dst, src, .. } => {
                if elem_regs.contains(&src)
                    || elem_regs.contains(&dst)
                    || dst == ra
                    || dst == rb
                    || Some(dst) == arr_reg
                    || Some(src) == arr_reg
                {
                    return None;
                }
                if !written_nums.contains(&src) && src != ra {
                    live_in_nums.insert(src);
                }
                all_num_regs.insert(src);
                written_nums.insert(dst);
                all_num_regs.insert(dst);
            }
            _ => return None,
        }
    }

    let arr = arr_reg?;
    if !has_get_by_id || live_in_nums.contains(&arr) || written_nums.contains(&arr) {
        return None;
    }
    let carried_nums: Vec<u8> = written_nums.intersection(&live_in_nums).copied().collect();
    Some(CountedLoop::DenseArrayReadLoop {
        loop_top,
        inc_idx,
        ra,
        rb,
        arr,
        elem_regs: elem_regs.into_iter().collect(),
        live_in_nums: live_in_nums.into_iter().collect(),
        carried_nums,
        all_num_regs: all_num_regs.into_iter().collect(),
    })
}

fn analyze_pure_numeric_loop(
    body: &[Inst],
    loop_top: usize,
    inc_idx: usize,
    after_pc: usize,
    ra: u8,
    rb: u8,
) -> Option<CountedLoop> {
    let mut written = BTreeSet::new();
    let mut live_in = BTreeSet::new();
    let mut all_regs = BTreeSet::new();
    let mut ra_add1_count: u32 = 0;
    let mut ra_simple = true;
    let mut rb_written = false;

    let note_read = |r: u8, written: &BTreeSet<u8>, live_in: &mut BTreeSet<u8>, all: &mut BTreeSet<u8>| {
        all.insert(r);
        if !written.contains(&r) {
            live_in.insert(r);
        }
    };

    for inst in body {
        match inst.op {
            DecodedOp::Mov { dst, src } => {
                note_read(src, &written, &mut live_in, &mut all_regs);
                if dst == ra { ra_simple = false; }
                if dst == rb { rb_written = true; }
                written.insert(dst);
                all_regs.insert(dst);
            }
            DecodedOp::LoadZero(dst)
            | DecodedOp::LoadI8 { dst, .. }
            | DecodedOp::LoadI32 { dst, .. }
            | DecodedOp::LoadConstF64 { dst, .. } => {
                if dst == ra { ra_simple = false; }
                if dst == rb { rb_written = true; }
                written.insert(dst);
                all_regs.insert(dst);
            }
            DecodedOp::Add { dst, a, b }
            | DecodedOp::AddN { dst, a, b }
            | DecodedOp::Sub { dst, a, b }
            | DecodedOp::SubN { dst, a, b }
            | DecodedOp::Mul { dst, a, b }
            | DecodedOp::MulN { dst, a, b }
            | DecodedOp::Div { dst, a, b }
            | DecodedOp::DivN { dst, a, b }
            | DecodedOp::Mod { dst, a, b }
            | DecodedOp::BitAnd { dst, a, b }
            | DecodedOp::BitOr { dst, a, b }
            | DecodedOp::BitXor { dst, a, b }
            | DecodedOp::Shl { dst, a, b }
            | DecodedOp::Shr { dst, a, b }
            | DecodedOp::UShr { dst, a, b } => {
                note_read(a, &written, &mut live_in, &mut all_regs);
                note_read(b, &written, &mut live_in, &mut all_regs);
                if dst == ra { ra_simple = false; }
                if dst == rb { rb_written = true; }
                written.insert(dst);
                all_regs.insert(dst);
            }
            DecodedOp::Neg { dst, src }
            | DecodedOp::BitNot { dst, src }
            | DecodedOp::BitAndI8N { dst, src, .. }
            | DecodedOp::BitAndU16N { dst, src, .. }
            | DecodedOp::ShlI8 { dst, src, .. }
            | DecodedOp::ShrI8 { dst, src, .. }
            | DecodedOp::UShrI8 { dst, src, .. } => {
                note_read(src, &written, &mut live_in, &mut all_regs);
                if dst == ra { ra_simple = false; }
                if dst == rb { rb_written = true; }
                written.insert(dst);
                all_regs.insert(dst);
            }
            DecodedOp::AddI8N { dst, src, imm } => {
                note_read(src, &written, &mut live_in, &mut all_regs);
                if dst == ra {
                    if src == ra && imm == 1 {
                        ra_add1_count += 1;
                    } else {
                        ra_simple = false;
                    }
                }
                if dst == rb { rb_written = true; }
                written.insert(dst);
                all_regs.insert(dst);
            }
            _ => return None,
        }
    }

    live_in.insert(ra);
    live_in.insert(rb);
    written.insert(ra);
    all_regs.insert(ra);
    all_regs.insert(rb);

    let step = if ra_simple && !rb_written {
        Some(ra_add1_count + 1)
    } else {
        None
    };

    Some(CountedLoop::PureNumeric {
        loop_top,
        inc_idx,
        after_pc,
        ra,
        rb,
        step,
        live_in: live_in.into_iter().collect(),
        written: written.into_iter().collect(),
        all_regs: all_regs.into_iter().collect(),
    })
}

#[allow(clippy::too_many_arguments)]
fn analyze_typed_numeric_loop(
    body: &[Inst],
    loop_top: usize,
    back_idx: usize,
    after_pc: usize,
    ra: u8,
    rb: u8,
    inc_at_backedge: bool,
    is_le: bool,
    top_test: Option<TopTest>,
) -> Option<CountedLoop> {
    if body.is_empty() || body.len() > 64 {
        return None;
    }
    let mut arr_map: BTreeMap<u8, bool> = BTreeMap::new();
    let mut written = BTreeSet::new();
    let mut live_in = BTreeSet::new();
    let mut all_nums = BTreeSet::new();

    for inst in body {
        match inst.op {
            DecodedOp::GetByVal { obj, .. } => {
                arr_map.entry(obj).or_insert(false);
            }
            DecodedOp::PutByVal { obj, .. } => {
                arr_map.insert(obj, true);
            }
            _ => {}
        }
    }
    if let Some(TopTest::Length(len_obj)) = top_test {
        arr_map.entry(len_obj).or_insert(false);
    }
    if arr_map.is_empty() || arr_map.len() > 4 || arr_map.contains_key(&ra) || arr_map.contains_key(&rb) {
        return None;
    }

    let note_read = |r: u8, arr_map: &BTreeMap<u8, bool>, written: &BTreeSet<u8>, live_in: &mut BTreeSet<u8>, all: &mut BTreeSet<u8>| -> bool {
        if arr_map.contains_key(&r) {
            return false;
        }
        all.insert(r);
        if !written.contains(&r) {
            live_in.insert(r);
        }
        true
    };
    let note_write = |r: u8, arr_map: &BTreeMap<u8, bool>, written: &mut BTreeSet<u8>, all: &mut BTreeSet<u8>| -> bool {
        if arr_map.contains_key(&r) {
            return false;
        }
        written.insert(r);
        all.insert(r);
        true
    };

    let mut math_calls: Vec<crate::analyze::HoistedMathCall> = Vec::new();
    let mut pending_math: BTreeMap<u8, (u16, u16, u16)> = BTreeMap::new();
    let mut idx = 0usize;
    while idx < body.len() {
        let inst = &body[idx];
        match inst.op {
            DecodedOp::GetGlobalById { dst: r_m, ic: ic_g, .. } if idx + 1 < body.len() => {
                if let DecodedOp::GetById { dst: r_fn, obj, atom: atom_p, ic: ic_p } = body[idx + 1].op
                    && obj == r_m
                    && r_m == r_fn.wrapping_add(1)
                    && !arr_map.contains_key(&r_m)
                    && !arr_map.contains_key(&r_fn)
                    && r_m != ra
                    && (top_test.is_some() || r_m != rb)
                    && r_fn != ra
                    && (top_test.is_some() || r_fn != rb)
                {
                    pending_math.insert(r_fn, (u16::from(ic_g), u16::from(ic_p), atom_p));
                    idx += 2;
                    continue;
                }
                return None;
            }
            DecodedOp::Call { dst, base, argc } if argc == 1 || argc == 2 => {
                let (ic_g, ic_p, atom_p) = pending_math.remove(&base)?;
                let arg0 = base.wrapping_add(2);
                if !note_read(arg0, &arr_map, &written, &mut live_in, &mut all_nums) {
                    return None;
                }
                if argc == 2 {
                    let arg1 = base.wrapping_add(3);
                    if !note_read(arg1, &arr_map, &written, &mut live_in, &mut all_nums) {
                        return None;
                    }
                }
                if !note_write(dst, &arr_map, &mut written, &mut all_nums) {
                    return None;
                }
                math_calls.push(crate::analyze::HoistedMathCall {
                    call_pc: inst.pc,
                    ic_g,
                    ic_p,
                    atom_p,
                    base,
                    dst,
                    argc,
                });
            }
            DecodedOp::GetByVal { dst, obj: _, key } => {
                if !note_read(key, &arr_map, &written, &mut live_in, &mut all_nums)
                    || !note_write(dst, &arr_map, &mut written, &mut all_nums)
                {
                    return None;
                }
            }
            DecodedOp::PutByVal { obj: _, key, val } => {
                if !note_read(key, &arr_map, &written, &mut live_in, &mut all_nums)
                    || !note_read(val, &arr_map, &written, &mut live_in, &mut all_nums)
                {
                    return None;
                }
            }
            DecodedOp::IncDec { dst, old: src, delta: 1 }
            | DecodedOp::Mov { dst, src } => {
                if matches!(inst.op, DecodedOp::IncDec { .. }) && !matches!(top_test, Some(TopTest::Cell { .. })) {
                    return None;
                }
                if !note_read(src, &arr_map, &written, &mut live_in, &mut all_nums)
                    || !note_write(dst, &arr_map, &mut written, &mut all_nums)
                {
                    return None;
                }
            }
            DecodedOp::LoadZero(dst)
            | DecodedOp::LoadI8 { dst, .. }
            | DecodedOp::LoadI32 { dst, .. }
            | DecodedOp::LoadConstF64 { dst, .. } => {
                if !note_write(dst, &arr_map, &mut written, &mut all_nums) {
                    return None;
                }
            }
            DecodedOp::Add { dst, a, b }
            | DecodedOp::AddN { dst, a, b }
            | DecodedOp::Sub { dst, a, b }
            | DecodedOp::SubN { dst, a, b }
            | DecodedOp::Mul { dst, a, b }
            | DecodedOp::MulN { dst, a, b }
            | DecodedOp::Div { dst, a, b }
            | DecodedOp::DivN { dst, a, b }
            | DecodedOp::Mod { dst, a, b }
            | DecodedOp::BitAnd { dst, a, b }
            | DecodedOp::BitOr { dst, a, b }
            | DecodedOp::BitXor { dst, a, b }
            | DecodedOp::Shl { dst, a, b }
            | DecodedOp::Shr { dst, a, b }
            | DecodedOp::UShr { dst, a, b } => {
                if !note_read(a, &arr_map, &written, &mut live_in, &mut all_nums)
                    || !note_read(b, &arr_map, &written, &mut live_in, &mut all_nums)
                    || !note_write(dst, &arr_map, &mut written, &mut all_nums)
                {
                    return None;
                }
            }
            DecodedOp::Neg { dst, src }
            | DecodedOp::BitNot { dst, src }
            | DecodedOp::AddI8N { dst, src, .. }
            | DecodedOp::BitAndI8N { dst, src, .. }
            | DecodedOp::BitAndU16N { dst, src, .. }
            | DecodedOp::ShlI8 { dst, src, .. }
            | DecodedOp::ShrI8 { dst, src, .. }
            | DecodedOp::UShrI8 { dst, src, .. } => {
                if !note_read(src, &arr_map, &written, &mut live_in, &mut all_nums)
                    || !note_write(dst, &arr_map, &mut written, &mut all_nums)
                {
                    return None;
                }
            }
            _ => return None,
        }
        idx += 1;
    }
    if !pending_math.is_empty() {
        return None;
    }

    // No user code or mutation of the protected header registers. The compiler
    // may recycle a header temporary after defining it inside the body.
    if let Some(TopTest::Cell { source, predicate }) = top_test
        && (!math_calls.is_empty() || written.contains(&ra)
            || all_nums.contains(&source) || arr_map.contains_key(&source)
            || predicate.is_some_and(|p| live_in.contains(&p) || arr_map.contains_key(&p)))
    {
        return None;
    }
    if top_test.is_some() && live_in.contains(&rb) {
        return None;
    }
    live_in.insert(ra);
    if top_test.is_none() {
        live_in.insert(rb);
        all_nums.insert(rb);
    }
    if inc_at_backedge {
        written.insert(ra);
    }
    all_nums.insert(ra);

    Some(CountedLoop::TypedNumericLoop {
        loop_top,
        back_idx,
        after_pc,
        ra,
        rb,
        inc_at_backedge,
        is_le,
        top_test,
        arr_regs: arr_map.into_iter().collect(),
        live_in_nums: live_in.into_iter().collect(),
        written_nums: written.into_iter().collect(),
        all_num_regs: all_nums.into_iter().collect(),
        math_calls,
    })
}


#[path = "loop_opt_cursors.rs"]
pub(crate) mod affine;
#[path = "loop_opt_emit.rs"]
mod loop_opt_emit;
/// Local C definitions emitted immediately before their owning function.
pub(crate) struct LoopHelpers {
    pub fn_id: u32,
    pub code: String,
}

pub use loop_opt_emit::{canonical_f64_bits, emit_counted_loop};
pub(crate) use loop_opt_emit::{emit_counted_loop_with_helpers, emit_live_spill_line, emit_unboxed_body};
