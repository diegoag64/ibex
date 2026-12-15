//! Split counted-i32 loop narrowing & GC-free TypedArray loop promotion passes
//! (`prove_loops.rs`), keeping `prove.rs` well under the 1,500-line cap (`rules/RULES.md`).

use crate::hir::{CmpOp, Effect, HirFunction, HirOp, InstId, Terminator, ValId};
use crate::prove::dominates;
use crate::rules::apply_replacements;
use std::collections::{HashMap, HashSet};

/// A named property access predicts an object. A fused concatenation predicts
/// strings. Check the element at its original load, before any getter could
/// run. Run after value numbering so speculation cannot move other reads.
/// @ref LLP 0032.001#2.1 — specialize indexed reads
pub(crate) fn specialize_array_reads(hir: &mut HirFunction, despec: &[u32]) {
    use crate::hir::ValueType;

    let mut changed = false;
    for block in &hir.blocks {
        let backedge = matches!(
            block.term,
            Terminator::Jump { is_backedge: true, .. }
                | Terminator::Branch { then_backedge: true, .. }
                | Terminator::Branch { else_backedge: true, .. }
        );
        for (i, &id) in block.insts.iter().enumerate() {
            let (ty, inputs) = match hir.insts[id.0 as usize].op {
                HirOp::GuardObjShape { val, .. }
                | HirOp::LoadObjSlotPoly { obj: val, .. }
                | HirOp::GetById { obj: val, .. }
                    if backedge && i != 0 && hir.inst(val).id == block.insts[i - 1] =>
                {
                    (ValueType::TAGGED_OBJECT, [Some(val), None])
                }
                HirOp::ConcatLength { a, b, .. } | HirOp::JoinStrings { a, b, .. } => {
                    (ValueType::TAGGED_STRING, [Some(a), Some(b)])
                }
                _ => continue,
            };
            for v in inputs.into_iter().flatten() {
                let read = hir.inst(v);
                let HirOp::GetByVal { obj, key, deopt, can_speculate: true } = read.op else {
                    continue;
                };
                if despec.contains(&read.bc_pc) {
                    continue;
                }
                let HirOp::BoxF64(idx) = hir.inst(key).op else {
                    continue;
                };
                let idx = match hir.inst(idx).op {
                    HirOp::I32ToF64(x) => x,
                    _ => idx,
                };
                let ix = read.id.0 as usize;
                hir.insts[ix].ty = ty;
                hir.insts[ix].op = HirOp::LoadArrayRef { arr: obj, idx, deopt };
                changed = true;
            }
        }
    }
    if changed {
        crate::rules::eliminate_dead_insts(hir);
    }
}

/// @ref LLP 0032.001#2.1 — the intermediate string must be dead even on exits.
pub(crate) fn fuse_concats(
    hir: &mut HirFunction,
    view: &ibex_bc::format::ModuleView<'_>,
    despec: &[u32],
) {
    if !hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::TaggedAdd { .. })) {
        return;
    }
    let (uses, terms) = hir.value_use_counts();
    let mut exits = vec![0usize; hir.deopts.len()];
    for inst in &hir.insts {
        if !inst.dead && let Some(d) = crate::rules::inst_deopt_id(&inst.op) {
            exits[d as usize] += 1;
        }
    }
    for block in &hir.blocks {
        if let Terminator::Deopt { deopt } = block.term {
            exits[deopt as usize] += 1;
        }
    }
    let mut saved = vec![0usize; uses.len()];
    for (state, count) in hir.deopts.iter().zip(exits) {
        for &(_, v) in &state.reg_map {
            saved[v.0 as usize] += count;
        }
    }
    for block in &mut hir.blocks {
        for pair in block.insts.windows(2) {
            let (ix, iy) = (pair[0].0 as usize, pair[1].0 as usize);
            let (add, next) = (&hir.insts[ix], &hir.insts[iy]);
            let HirOp::TaggedAdd { a, b, deopt, can_speculate: true } = add.op else { continue };
            let v = add.val.0 as usize;
            if uses[v] != 1 || terms[v] != 0
                || add.bc_pc >= next.bc_pc || hir.deopts[deopt as usize].bc_pc != add.bc_pc
                || despec.contains(&add.bc_pc)
            {
                continue;
            }
            let (op, after) = match next.op {
                HirOp::GetLength { obj, deopt: after } if obj == add.val => {
                    (HirOp::ConcatLength { a, b, deopt }, after)
                }
                HirOp::TaggedAdd { a: left, b: right, deopt: after, can_speculate: true }
                    if left == add.val && !despec.contains(&next.bc_pc) =>
                {
                    let literal = &hir.insts[hir.val_to_inst[b.0 as usize].0 as usize];
                    let HirOp::LoadStr(id) = literal.op else { continue };
                    let Some(entry) = view.string_entry(id) else { continue };
                    if entry.is_two_byte || entry.raw.len() != 1 {
                        continue;
                    }
                    (HirOp::JoinStrings { a, separator: entry.raw[0], b: right, deopt }, after)
                }
                _ => continue,
            };
            // Only the eliminated consumer may reconstruct the concatenation.
            let own = hir.deopts[after as usize].reg_map.iter()
                .filter(|(_, x)| *x == add.val).count();
            if saved[v] == own {
                hir.insts[ix].dead = true;
                hir.insts[iy].op = op;
                hir.insts[iy].bc_pc = hir.insts[ix].bc_pc;
            }
        }
        block.insts.retain(|id| !hir.insts[id.0 as usize].dead);
    }
}

pub(crate) fn narrow_counted_i32_loops(hir: &mut HirFunction, idom: &[Option<usize>]) {
    let n = hir.blocks.len();
    for hdr in 1..n {
        let back_preds: Vec<usize> = hir.blocks[hdr]
            .preds
            .iter()
            .map(|p| p.0 as usize)
            .filter(|&p| dominates(idom, hdr, p))
            .collect();
        if back_preds.len() != 1 {
            continue;
        }
        let non_back: Vec<usize> = hir.blocks[hdr]
            .preds
            .iter()
            .map(|p| p.0 as usize)
            .filter(|&p| !dominates(idom, hdr, p))
            .collect();
        if non_back.len() != 1 {
            continue;
        }
        let preheader = non_back[0];
        let back_bb = back_preds[0];
        let hdr_id = crate::hir::BlockId(hdr as u32);
        let pre_args = match edge_args_to(&hir.blocks[preheader].term, hdr_id) {
            Some(a) => a,
            None => continue,
        };
        let back_args = match edge_args_to(&hir.blocks[back_bb].term, hdr_id) {
            Some(a) => a,
            None => continue,
        };

        let num_params = hir.blocks[hdr].params.len();
        for pi in 0..num_params {
            if hir.blocks[hdr].param_types[pi].repr != crate::hir::Repr::F64 {
                continue;
            }
            let pval = hir.blocks[hdr].params[pi];
            let init_v = pre_args[pi];
            let next_v = back_args[pi];
            // 1. Check `init_v` is `ConstF64(k)` with exact non-negative integer `0 <= k <= 0x3FFF_FFFF`.
            let init_k = match hir.inst(init_v).op {
                HirOp::ConstF64(bits) if bits != (1u64 << 63) => {
                    let d = f64::from_bits(bits);
                    let k = d as i32;
                    if d.is_finite() && (k as f64) == d && (0..=0x3FFF_FFFF).contains(&k) {
                        k
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            // 2. Check `next_v` is `pval + step` OR a chain of `1..=8` `F64Bin(Add, prev, ConstF64(s))`
            //    (handles `ibex-compile`'s 4x-unrolled loops like `m-loop`: `v43=i+1, v50=v43+1, v57=v50+1, v65=v57+1`!).
            let mut chain: Vec<(ValId, ValId, i32)> = Vec::new(); // (val, prev, delta) from tail -> head
            let mut cur = next_v;
            let mut total_step: i32 = 0;
            let mut matched_chain = false;
            for _ in 0..8 {
                let HirOp::F64Bin {
                    op: crate::hir::NumBinOp::Add,
                    a,
                    b,
                } = hir.inst(cur).op
                else {
                    break;
                };
                let step_pair = match (&hir.inst(a).op, &hir.inst(b).op) {
                    (_, &HirOp::ConstF64(bits)) => {
                        let d = f64::from_bits(bits);
                        let s = d as i32;
                        (d.is_finite() && (s as f64) == d && (1..=64).contains(&s)).then_some((a, s))
                    }
                    (&HirOp::ConstF64(bits), _) => {
                        let d = f64::from_bits(bits);
                        let s = d as i32;
                        (d.is_finite() && (s as f64) == d && (1..=64).contains(&s)).then_some((b, s))
                    }
                    _ => None,
                };
                let Some((prev, s)) = step_pair else {
                    break;
                };
                total_step += s;
                if total_step > 64 {
                    break;
                }
                chain.push((cur, prev, s));
                if prev == pval {
                    matched_chain = true;
                    break;
                }
                cur = prev;
            }
            if !matched_chain {
                continue;
            }
            chain.reverse(); // now in topological order: [pval+s0, prev+s1, ..., next_v]
            let step_k = total_step;
            // 3. Verify `hdr` or `back_bb` guards `pval < limit` (or `next_v < limit`) with an upper bound
            //    guaranteed `< i32::MAX - step_k` so `i + step_k` can NEVER overflow `i32`!
            let find_safe_limit = |cmp_val: ValId, target_var: ValId| -> Option<(ValId, SafeLimitKind)> {
                if let HirOp::F64Cmp { op: CmpOp::Lt, a, b } = hir.inst(cmp_val).op
                    && a == target_var
                {
                    match hir.inst(b).op {
                        HirOp::ConstF64(bits) if bits != (1u64 << 63) => {
                            let d = f64::from_bits(bits);
                            let lim = d as i32;
                            if d.is_finite()
                                && (lim as f64) == d
                                && lim >= 0
                                && lim <= i32::MAX - step_k
                            {
                                return Some((b, SafeLimitKind::ConstI32(lim)));
                            }
                        }
                        HirOp::GuardNum { val: gv, .. } => {
                            if let HirOp::GetLength { obj, .. } = hir.inst(gv).op {
                                return Some((b, SafeLimitKind::GetLengthObj(obj)));
                            }
                        }
                        HirOp::I32ToF64(iv) => {
                            if matches!(hir.inst(iv).op, HirOp::ArrOrTaLen(_) | HirOp::InlineStrLen(_)) {
                                return Some((b, SafeLimitKind::ExistingI32(iv)));
                            }
                        }
                        _ => {}
                    }
                }
                None
            };
            let cmp_cand: Option<(ValId, ValId, SafeLimitKind)> = match hir.blocks[hdr].term {
                Terminator::Branch { cond, .. } => {
                    find_safe_limit(cond, pval).map(|(lim, k)| (cond, lim, k))
                }
                _ => None,
            }
            .or_else(|| match hir.blocks[back_bb].term {
                Terminator::Branch { cond, .. } => {
                    find_safe_limit(cond, next_v).map(|(lim, k)| (cond, lim, k))
                }
                _ => None,
            });
            let Some((cmp_val, _lim_val, lim_kind)) = cmp_cand else {
                continue;
            };
            // Check if `lim_kind` is `GetLengthObj(obj)` — ensure `obj` has a `GuardTypedArray` or
            // `GuardInlineAsciiStr` dominating `hdr` (so its length fits in `0..=0x7FFF_FF00`, since
            // Ibex3 cage size is <= 2 GiB and `Uint8Array` / `String` max length is `< 2^30`!).
            let lim_i32_val: ValId = match lim_kind {
                SafeLimitKind::ConstI32(k) => {
                    let ppc = hir.blocks[preheader].bc_pc;
                    hir.emit(
                        crate::hir::BlockId(preheader as u32),
                        ppc,
                        crate::hir::ValueType::i32_range(k, k),
                        HirOp::ConstI32(k),
                    )
                }
                SafeLimitKind::ExistingI32(iv) => iv,
                SafeLimitKind::GetLengthObj(obj) => {
                    // Find a dominating `GuardTypedArray { val: obj, .. }` or `GuardInlineAsciiStr { val: obj, .. }` in `preheader`!
                    let guarded = hir.blocks[preheader].insts.iter().find_map(|&id| {
                        let ins = &hir.insts[id.0 as usize];
                        if !ins.dead {
                            match ins.op {
                                HirOp::GuardTypedArray { val, .. }
                                | HirOp::GuardPackedDoubleArr { val, .. }
                                | HirOp::GuardPackedValuesArr { val, .. }
                                    if val == obj =>
                                {
                                    Some((ins.val, false))
                                }
                                HirOp::GuardInlineAsciiStr { val, .. } if val == obj => Some((ins.val, true)),
                                _ => None,
                            }
                        } else {
                            None
                        }
                    });
                    let Some((gval, is_str)) = guarded else {
                        continue;
                    };
                    let ppc = hir.blocks[preheader].bc_pc;
                    if is_str {
                        hir.emit(
                            crate::hir::BlockId(preheader as u32),
                            ppc,
                            crate::hir::ValueType::i32_range(0, i32::MAX - step_k),
                            HirOp::InlineStrLen(gval),
                        )
                    } else {
                        hir.emit(
                            crate::hir::BlockId(preheader as u32),
                            ppc,
                            crate::hir::ValueType::i32_range(0, i32::MAX - step_k),
                            HirOp::ArrOrTaLen(gval),
                        )
                    }
                }
            };
            // The bound above proves every intermediate value fits in i32.
            // Permit index guards and ToInt32 uses on the chain. Other uses
            // of intermediate f64 results would need explicit conversions.
            let chain_vals: Vec<ValId> = chain.iter().map(|&(v, _, _)| v).collect();
            let mut safe_next_uses = true;
            for inst in &hir.insts {
                if inst.dead || inst.val == cmp_val || chain_vals.contains(&inst.val) {
                    continue;
                }
                let mut uses_chain = false;
                inst.op.for_each_use(|u| {
                    if chain_vals.contains(&u) {
                        uses_chain = true;
                    }
                });
                if uses_chain && !matches!(inst.op, HirOp::F64ToI32(_) | HirOp::GuardIndex { .. }) {
                    safe_next_uses = false;
                    break;
                }
            }
            // Check if `next_v` escapes as an `F64` edge arg to the loop-exit block (`back_bb`'s non-header
            // branch target, e.g. `ibex-compile` 4x-unrolled loop passing `next_v` to the scalar tail!).
            let mut next_escapes_on_back_exit = false;
            for (bi2, b2) in hir.blocks.iter().enumerate() {
                match &b2.term {
                    Terminator::Return(v) if chain_vals.contains(v) => {
                        safe_next_uses = false;
                    }
                    Terminator::Jump { target, args, .. } => {
                        for (ai, &a) in args.iter().enumerate() {
                            if chain_vals.contains(&a) && !(*target == hdr_id && ai == pi) {
                                safe_next_uses = false;
                            }
                        }
                    }
                    Terminator::Branch {
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        ..
                    } => {
                        for (ai, &a) in then_args.iter().enumerate() {
                            if chain_vals.contains(&a) && !(*then_bb == hdr_id && ai == pi) {
                                if bi2 == back_bb && a == next_v {
                                    next_escapes_on_back_exit = true;
                                } else {
                                    safe_next_uses = false;
                                }
                            }
                        }
                        for (ai, &a) in else_args.iter().enumerate() {
                            if chain_vals.contains(&a) && !(*else_bb == hdr_id && ai == pi) {
                                if bi2 == back_bb && a == next_v {
                                    next_escapes_on_back_exit = true;
                                } else {
                                    safe_next_uses = false;
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !safe_next_uses {
                continue;
            }
            // Rewrite!
            // a) Emit `ConstI32(init_k)` in `preheader`.
            let ppc = hir.blocks[preheader].bc_pc;
            let init_i32 = hir.emit(
                crate::hir::BlockId(preheader as u32),
                ppc,
                crate::hir::ValueType::i32_range(init_k, init_k),
                HirOp::ConstI32(init_k),
            );
            // b) Promote `hdr.params[pi]` from `F64` -> `I32` (`i32_min = init_k >= 0`)!
            hir.blocks[hdr].param_types[pi] = crate::hir::ValueType::i32_range(init_k, i32::MAX);
            let p_iid = hir.val_to_inst[pval.0 as usize];
            hir.insts[p_iid.0 as usize].ty = crate::hir::ValueType::i32_range(init_k, i32::MAX);
            // c) Rewrite every step in `chain` from `F64Bin(Add, prev, delta)` -> `I32Bin(Add, prev, ConstI32(delta))`!
            for &(cv, prev, delta) in &chain {
                let d_i32 = hir.emit(
                    crate::hir::BlockId(preheader as u32),
                    ppc,
                    crate::hir::ValueType::i32_range(delta, delta),
                    HirOp::ConstI32(delta),
                );
                let c_iid = hir.val_to_inst[cv.0 as usize];
                hir.insts[c_iid.0 as usize].op = HirOp::I32Bin {
                    op: crate::hir::IntBinOp::Add,
                    a: prev,
                    b: d_i32,
                };
                hir.insts[c_iid.0 as usize].ty = crate::hir::ValueType::i32_range(init_k, i32::MAX);
            }
            let next_iid = hir.val_to_inst[next_v.0 as usize];
            // d) Rewrite `cmp_val` from `F64Cmp(Lt, var, lim)` -> `I32Cmp(Lt, var, lim_i32_val)`!
            let cmp_iid = hir.val_to_inst[cmp_val.0 as usize];
            let cmp_lhs = match hir.insts[cmp_iid.0 as usize].op {
                HirOp::F64Cmp { a, .. } => a,
                _ => pval,
            };
            hir.insts[cmp_iid.0 as usize].op = HirOp::I32Cmp {
                op: CmpOp::Lt,
                a: cmp_lhs,
                b: lim_i32_val,
            };
            // e) Rewrite edge arg `preheader -> hdr[pi]` to `init_i32`!
            rewrite_edge_arg(&mut hir.blocks[preheader].term, hdr_id, pi, init_i32);
            // f) Both ToInt32 and the exact index guard now return the induction value.
            let mut need_f64_p = false;
            let mut rep: Vec<Option<ValId>> = vec![None; hir.val_to_inst.len()];
            for idx in 0..hir.insts.len() {
                if hir.insts[idx].dead
                    || idx == cmp_iid.0 as usize
                    || chain_vals.contains(&hir.insts[idx].val)
                {
                    continue;
                }
                match hir.insts[idx].op {
                    HirOp::F64ToI32(u) | HirOp::GuardIndex { val: u, .. }
                        if u == pval || chain_vals.contains(&u) =>
                    {
                        rep[hir.insts[idx].val.0 as usize] = Some(u);
                        hir.insts[idx].dead = true;
                    }
                    _ => {
                        hir.insts[idx].op.for_each_use(|u| {
                            if u == pval {
                                need_f64_p = true;
                            }
                        });
                    }
                }
            }
            for (bi2, b2) in hir.blocks.iter().enumerate() {
                match &b2.term {
                    Terminator::Return(v) if *v == pval => {}
                    Terminator::Jump { target, args, .. } => {
                        for (ai, &a) in args.iter().enumerate() {
                            if a == pval && !(*target == hdr_id && ai == pi) {
                                need_f64_p = true;
                            }
                        }
                    }
                    Terminator::Branch {
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        ..
                    } => {
                        for (ai, &a) in then_args.iter().enumerate() {
                            if a == pval && !(*then_bb == hdr_id && ai == pi) {
                                need_f64_p = true;
                            }
                        }
                        for (ai, &a) in else_args.iter().enumerate() {
                            if a == pval && !(*else_bb == hdr_id && ai == pi) {
                                need_f64_p = true;
                            }
                        }
                    }
                    _ => {
                        let _ = bi2;
                    }
                }
            }
            if rep.iter().any(Option::is_some) {
                apply_replacements(hir, &rep);
            }
            if next_escapes_on_back_exit {
                let bpc = hir.blocks[back_bb].bc_pc;
                let nf = hir.emit(
                    crate::hir::BlockId(back_bb as u32),
                    bpc,
                    crate::hir::ValueType::UNBOXED_F64,
                    HirOp::I32ToF64(next_v),
                );
                if let Terminator::Branch {
                    then_bb,
                    then_args,
                    else_bb,
                    else_args,
                    ..
                } = &mut hir.blocks[back_bb].term
                {
                    if *then_bb != hdr_id {
                        for a in then_args.iter_mut() {
                            if *a == next_v {
                                *a = nf;
                            }
                        }
                    }
                    if *else_bb != hdr_id {
                        for a in else_args.iter_mut() {
                            if *a == next_v {
                                *a = nf;
                            }
                        }
                    }
                }
            }
            if need_f64_p {
                let f_id = InstId(hir.insts.len() as u32);
                let f_val = ValId(hir.val_to_inst.len() as u32);
                hir.val_to_inst.push(f_id);
                hir.insts.push(crate::hir::HirInst {
                    id: f_id,
                    val: f_val,
                    ty: crate::hir::ValueType::UNBOXED_F64,
                    op: HirOp::I32ToF64(pval),
                    bc_pc: hir.blocks[hdr].bc_pc,
                    dead: false,
                });
                for idx in 0..hir.insts.len() {
                    if idx == f_id.0 as usize
                        || idx == next_iid.0 as usize
                        || idx == cmp_iid.0 as usize
                        || hir.insts[idx].dead
                    {
                        continue;
                    }
                    // @ref LLP 0032.003#2.2 — for a[i] = i only the value needs widening.
                    if let HirOp::StorePackedDoubleElem { val, .. }
                        | HirOp::StoreTypedArrayElem { val, .. }
                        | HirOp::StoreTaElemSilentOob { val, .. }
                        | HirOp::StoreTaElemFast { val, .. } = &mut hir.insts[idx].op
                    {
                        if *val == pval {
                            *val = f_val;
                        }
                        continue;
                    }
                    // Integer consumers (including an existing conversion) still use pval.
                    if matches!(
                        hir.insts[idx].op,
                        HirOp::LoadTypedArrayElem { .. }
                            | HirOp::LoadPackedDoubleElem { .. }
                            | HirOp::LoadArrayRef { .. }
                            | HirOp::LoadPackedValuesElem { .. }
                            | HirOp::LoadTaElemFast { .. }
                            | HirOp::I32ToF64(_)
                            | HirOp::GuardBounds { .. }
                            | HirOp::InlineStrCharCode { .. }
                            | HirOp::I32Bin { .. }
                            | HirOp::I32Cmp { .. }
                    ) {
                        continue;
                    }
                    hir.insts[idx].op.rewrite_uses(|u| {
                        if *u == pval {
                            *u = f_val;
                        }
                    });
                }
                for b2 in &mut hir.blocks {
                    match &mut b2.term {
                        Terminator::Jump { target, args, .. } => {
                            for (ai, a) in args.iter_mut().enumerate() {
                                if *a == pval && !(*target == hdr_id && ai == pi) {
                                    *a = f_val;
                                }
                            }
                        }
                        Terminator::Branch {
                            then_bb,
                            then_args,
                            else_bb,
                            else_args,
                            ..
                        } => {
                            for (ai, a) in then_args.iter_mut().enumerate() {
                                if *a == pval && !(*then_bb == hdr_id && ai == pi) {
                                    *a = f_val;
                                }
                            }
                            for (ai, a) in else_args.iter_mut().enumerate() {
                                if *a == pval && !(*else_bb == hdr_id && ai == pi) {
                                    *a = f_val;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                hir.blocks[hdr].insts.insert(0, f_id);
            }
        }
    }
}

enum SafeLimitKind {
    ConstI32(i32),
    ExistingI32(ValId),
    GetLengthObj(ValId),
}

fn edge_args_to(term: &Terminator, target_bb: crate::hir::BlockId) -> Option<Vec<ValId>> {
    match term {
        Terminator::Jump { target, args, .. } if *target == target_bb => Some(args.clone()),
        Terminator::Branch {
            then_bb,
            then_args,
            else_bb,
            else_args,
            ..
        } => {
            if *then_bb == target_bb && *else_bb != target_bb {
                Some(then_args.clone())
            } else if *else_bb == target_bb && *then_bb != target_bb {
                Some(else_args.clone())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn rewrite_edge_arg(
    term: &mut Terminator,
    target_bb: crate::hir::BlockId,
    pi: usize,
    new_val: ValId,
) {
    match term {
        Terminator::Jump { target, args, .. } if *target == target_bb => {
            args[pi] = new_val;
        }
        Terminator::Branch {
            then_bb,
            then_args,
            else_bb,
            else_args,
            ..
        } => {
            if *then_bb == target_bb {
                then_args[pi] = new_val;
            }
            if *else_bb == target_bb {
                else_args[pi] = new_val;
            }
        }
        _ => {}
    }
}

/// Promote `LoadTypedArrayElem` / `StoreTypedArrayElem` inside GC-free natural loops into hoisted
/// `LoadTaDataPtr` + `ArrOrTaLen` + `GuardBounds` (eliminated by `walk_dom`!) + 2-instruction
/// `LoadTaElemFast` / `StoreTaElemFast`!
///
/// Safety invariant (verified by `check_lir`!):
/// - `LoadTaDataPtr` produces `Repr::RawPtr`, so we ONLY perform this promotion when the ENTIRE
///   natural loop contains ZERO `Effect::MAY_GC` instructions (and no calls/allocs)!
/// - `FuelCheck` (`ibex_slow_budget`) NEVER triggers GC or detaches ArrayBuffers!
pub(crate) fn promote_gc_free_ta_loops(hir: &mut HirFunction, idom: &[Option<usize>]) {
    if !hir.insts.iter().any(|i| !i.dead && matches!(
        i.op, HirOp::LoadTypedArrayElem { .. } | HirOp::StoreTypedArrayElem { .. }
    )) {
        return;
    }
    let n = hir.blocks.len();
    for hdr in 1..n {
        let back_preds: Vec<usize> = hir.blocks[hdr]
            .preds
            .iter()
            .map(|p| p.0 as usize)
            .filter(|&p| dominates(idom, hdr, p))
            .collect();
        if back_preds.is_empty() {
            continue;
        }
        let non_back: Vec<usize> = hir.blocks[hdr]
            .preds
            .iter()
            .map(|p| p.0 as usize)
            .filter(|&p| !dominates(idom, hdr, p))
            .collect();
        if non_back.len() != 1 {
            continue;
        }
        let preheader = non_back[0];
        let mut loop_blocks = HashSet::new();
        loop_blocks.insert(hdr);
        let mut stack = back_preds;
        while let Some(b) = stack.pop() {
            if loop_blocks.insert(b) {
                for &p in &hir.blocks[b].preds {
                    stack.push(p.0 as usize);
                }
            }
        }
        // Check: ZERO `Effect::MAY_GC` instructions anywhere inside the loop!
        let mut has_gc = false;
        let mut loop_defs = vec![false; hir.val_to_inst.len()];
        for &lb in &loop_blocks {
            for &p in &hir.blocks[lb].params {
                loop_defs[p.0 as usize] = true;
            }
            for &id in &hir.blocks[lb].insts {
                let inst = &hir.insts[id.0 as usize];
                if !inst.dead {
                    loop_defs[inst.val.0 as usize] = true;
                    if inst.op.effect().has(Effect::MAY_GC) {
                        has_gc = true;
                        break;
                    }
                }
            }
            if has_gc {
                break;
            }
        }
        if has_gc {
            continue;
        }
        // Check if `preheader` has a valid `DeoptState` for hoisting `LoadTaDataPtr` (reuse the
        // `GuardTypedArray` deopt ID in `preheader`, since `GuardTypedArray` already lives there!).
        let mut ta_hoisted: HashMap<ValId, (ValId, ValId)> = HashMap::new(); // ta -> (data_ptr, len)
        for &lb in &loop_blocks {
            let inst_ids = hir.blocks[lb].insts.clone();
            let mut new_insts = Vec::with_capacity(inst_ids.len() + 2);
            for id in inst_ids {
                let inst = hir.insts[id.0 as usize].clone();
                if inst.dead {
                    continue;
                }
                match inst.op {
                    HirOp::LoadTypedArrayElem { ta, idx, kind, deopt }
                        if !loop_defs[ta.0 as usize] =>
                    {
                        let (dp, len) = *ta_hoisted.entry(ta).or_insert_with(|| {
                            let ppc = hir.blocks[preheader].bc_pc;
                            let g_deopt = crate::rules::inst_deopt_id(&hir.inst(ta).op).unwrap_or(0);
                            let dp_v = hir.emit(
                                crate::hir::BlockId(preheader as u32),
                                ppc,
                                crate::hir::ValueType {
                                    repr: crate::hir::Repr::RawPtr,
                                    tags: 0,
                                    shape_id: 0,
                                    i32_min: 0,
                                    i32_max: 0,
                                },
                                HirOp::LoadTaDataPtr { ta, deopt: g_deopt },
                            );
                            let len_v = hir.emit(
                                crate::hir::BlockId(preheader as u32),
                                ppc,
                                crate::hir::ValueType::i32_range(0, i32::MAX),
                                HirOp::ArrOrTaLen(ta),
                            );
                            (dp_v, len_v)
                        });
                        // Emit `GuardBounds { idx, len, deopt }` right before the load (subsequent `walk_dom` eliminates it if `0 <= idx < len` is proved!)
                        let gb_id = InstId(hir.insts.len() as u32);
                        let gb_val = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(gb_id);
                        hir.insts.push(crate::hir::HirInst {
                            id: gb_id,
                            val: gb_val,
                            ty: crate::hir::ValueType::VOID,
                            op: HirOp::GuardBounds { idx, len, deopt },
                            bc_pc: inst.bc_pc,
                            dead: false,
                        });
                        new_insts.push(gb_id);
                        hir.insts[id.0 as usize].op = HirOp::LoadTaElemFast {
                            data_ptr: dp,
                            idx,
                            kind,
                        };
                        new_insts.push(id);
                    }
                    HirOp::StoreTypedArrayElem { ta, idx, val, kind, deopt }
                        if !loop_defs[ta.0 as usize] =>
                    {
                        let (dp, len) = *ta_hoisted.entry(ta).or_insert_with(|| {
                            let ppc = hir.blocks[preheader].bc_pc;
                            let g_deopt = crate::rules::inst_deopt_id(&hir.inst(ta).op).unwrap_or(0);
                            let dp_v = hir.emit(
                                crate::hir::BlockId(preheader as u32),
                                ppc,
                                crate::hir::ValueType {
                                    repr: crate::hir::Repr::RawPtr,
                                    tags: 0,
                                    shape_id: 0,
                                    i32_min: 0,
                                    i32_max: 0,
                                },
                                HirOp::LoadTaDataPtr { ta, deopt: g_deopt },
                            );
                            let len_v = hir.emit(
                                crate::hir::BlockId(preheader as u32),
                                ppc,
                                crate::hir::ValueType::i32_range(0, i32::MAX),
                                HirOp::ArrOrTaLen(ta),
                            );
                            (dp_v, len_v)
                        });
                        let gb_id = InstId(hir.insts.len() as u32);
                        let gb_val = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(gb_id);
                        hir.insts.push(crate::hir::HirInst {
                            id: gb_id,
                            val: gb_val,
                            ty: crate::hir::ValueType::VOID,
                            op: HirOp::GuardBounds { idx, len, deopt },
                            bc_pc: inst.bc_pc,
                            dead: false,
                        });
                        new_insts.push(gb_id);
                        hir.insts[id.0 as usize].op = HirOp::StoreTaElemFast {
                            data_ptr: dp,
                            idx,
                            val,
                            kind,
                            deopt,
                        };
                        new_insts.push(id);
                    }
                    _ => new_insts.push(id),
                }
            }
            hir.blocks[lb].insts = new_insts;
        }
    }
    // Also promote intra-block GC-free runs of `>= 3` `LoadTypedArrayElem` / `StoreTypedArrayElem`
    // on the same guarded `ta` (e.g. Delaunator `_legalize` `bb5` reading `coords` 8x + `triangles` 4x,
    // `_addTriangle` `bb0` storing `triangles` 3x, `quicksort`!). Since `LoadTaDataPtr` + `ArrOrTaLen`
    // are emitted at the start of the GC-free run and NEVER live past any `MAY_GC` instruction,
    // `check_lir`'s `RawPtr` GC-safety invariant holds 100%!
    for bi in 0..hir.blocks.len() {
        let inst_ids = hir.blocks[bi].insts.clone();
        // Split block into GC-free segments `[seg_start .. seg_end]` separated by `Effect::MAY_GC`.
        let mut segments: Vec<(usize, usize)> = Vec::new();
        let mut s = 0usize;
        for (idx, &id) in inst_ids.iter().enumerate() {
            let inst = &hir.insts[id.0 as usize];
            if !inst.dead && inst.op.effect().has(Effect::MAY_GC) {
                if idx > s {
                    segments.push((s, idx));
                }
                s = idx + 1;
            }
        }
        if inst_ids.len() > s {
            segments.push((s, inst_ids.len()));
        }
        // Check if any segment has `>= 3` TA accesses on the same `ta`!
        let mut any_promote = false;
        let mut seg_hot_tas: Vec<HashSet<ValId>> = Vec::with_capacity(segments.len());
        for &(a, b) in &segments {
            let mut counts: HashMap<ValId, usize> = HashMap::new();
            for &id in &inst_ids[a..b] {
                let inst = &hir.insts[id.0 as usize];
                if inst.dead {
                    continue;
                }
                match inst.op {
                    HirOp::LoadTypedArrayElem { ta, .. } | HirOp::StoreTypedArrayElem { ta, .. } => {
                        *counts.entry(ta).or_insert(0) += 1;
                    }
                    _ => {}
                }
            }
            let hot: HashSet<ValId> = counts
                .into_iter()
                .filter_map(|(ta, c)| (c >= 3).then_some(ta))
                .collect();
            if !hot.is_empty() {
                any_promote = true;
            }
            seg_hot_tas.push(hot);
        }
        if !any_promote {
            continue;
        }
        let mut new_insts = Vec::with_capacity(inst_ids.len() + 16);
        let mut pos = 0usize;
        for (si, &(a, b)) in segments.iter().enumerate() {
            while pos < a {
                new_insts.push(inst_ids[pos]);
                pos += 1;
            }
            let hot = &seg_hot_tas[si];
            if hot.is_empty() {
                new_insts.extend_from_slice(&inst_ids[a..b]);
                pos = b;
                continue;
            }
            let mut hoisted: HashMap<ValId, (ValId, ValId)> = HashMap::new();
            for &id in &inst_ids[a..b] {
                let inst = hir.insts[id.0 as usize].clone();
                if inst.dead {
                    continue;
                }
                match inst.op {
                    HirOp::LoadTypedArrayElem { ta, idx, kind, deopt } if hot.contains(&ta) => {
                        let (dp, len) = *hoisted.entry(ta).or_insert_with(|| {
                            let dp_id = InstId(hir.insts.len() as u32);
                            let dp_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(dp_id);
                            hir.insts.push(crate::hir::HirInst {
                                id: dp_id,
                                val: dp_v,
                                ty: crate::hir::ValueType {
                                    repr: crate::hir::Repr::RawPtr,
                                    tags: 0,
                                    shape_id: 0,
                                    i32_min: 0,
                                    i32_max: 0,
                                },
                                op: HirOp::LoadTaDataPtr { ta, deopt },
                                bc_pc: inst.bc_pc,
                                dead: false,
                            });
                            new_insts.push(dp_id);
                            let len_id = InstId(hir.insts.len() as u32);
                            let len_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(len_id);
                            hir.insts.push(crate::hir::HirInst {
                                id: len_id,
                                val: len_v,
                                ty: crate::hir::ValueType::i32_range(0, i32::MAX),
                                op: HirOp::ArrOrTaLen(ta),
                                bc_pc: inst.bc_pc,
                                dead: false,
                            });
                            new_insts.push(len_id);
                            (dp_v, len_v)
                        });
                        let gb_id = InstId(hir.insts.len() as u32);
                        let gb_val = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(gb_id);
                        hir.insts.push(crate::hir::HirInst {
                            id: gb_id,
                            val: gb_val,
                            ty: crate::hir::ValueType::VOID,
                            op: HirOp::GuardBounds { idx, len, deopt },
                            bc_pc: inst.bc_pc,
                            dead: false,
                        });
                        new_insts.push(gb_id);
                        hir.insts[id.0 as usize].op = HirOp::LoadTaElemFast {
                            data_ptr: dp,
                            idx,
                            kind,
                        };
                        new_insts.push(id);
                    }
                    HirOp::StoreTypedArrayElem { ta, idx, val, kind, deopt } if hot.contains(&ta) => {
                        let (dp, len) = *hoisted.entry(ta).or_insert_with(|| {
                            let dp_id = InstId(hir.insts.len() as u32);
                            let dp_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(dp_id);
                            hir.insts.push(crate::hir::HirInst {
                                id: dp_id,
                                val: dp_v,
                                ty: crate::hir::ValueType {
                                    repr: crate::hir::Repr::RawPtr,
                                    tags: 0,
                                    shape_id: 0,
                                    i32_min: 0,
                                    i32_max: 0,
                                },
                                op: HirOp::LoadTaDataPtr { ta, deopt },
                                bc_pc: inst.bc_pc,
                                dead: false,
                            });
                            new_insts.push(dp_id);
                            let len_id = InstId(hir.insts.len() as u32);
                            let len_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(len_id);
                            hir.insts.push(crate::hir::HirInst {
                                id: len_id,
                                val: len_v,
                                ty: crate::hir::ValueType::i32_range(0, i32::MAX),
                                op: HirOp::ArrOrTaLen(ta),
                                bc_pc: inst.bc_pc,
                                dead: false,
                            });
                            new_insts.push(len_id);
                            (dp_v, len_v)
                        });
                        let gb_id = InstId(hir.insts.len() as u32);
                        let gb_val = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(gb_id);
                        hir.insts.push(crate::hir::HirInst {
                            id: gb_id,
                            val: gb_val,
                            ty: crate::hir::ValueType::VOID,
                            op: HirOp::GuardBounds { idx, len, deopt },
                            bc_pc: inst.bc_pc,
                            dead: false,
                        });
                        new_insts.push(gb_id);
                        hir.insts[id.0 as usize].op = HirOp::StoreTaElemFast {
                            data_ptr: dp,
                            idx,
                            val,
                            kind,
                            deopt,
                        };
                        new_insts.push(id);
                    }
                    _ => new_insts.push(id),
                }
            }
            pos = b;
        }
        while pos < inst_ids.len() {
            new_insts.push(inst_ids[pos]);
            pos += 1;
        }
        hir.blocks[bi].insts = new_insts;
    }
}

// @ref LLP 0032.003#2.2 — both paths can bail out at the same inlined
// call. Only speculate pure arithmetic and guarded, direct integer reads.
pub(crate) fn fold_predicate_joins(hir: &mut HirFunction) {
    use crate::hir::{IntBinOp, ValueType};
    for i in 0..hir.blocks.len() {
        let head = &hir.blocks[i];
        let Terminator::Branch {
            cond,
            then_bb,
            then_args,
            else_bb,
            else_args,
            then_backedge: false,
            else_backedge: false,
        } = &head.term
        else {
            continue;
        };
        let cond = *cond;
        if !matches!(hir.inst(cond).op, HirOp::I32Cmp { .. }) {
            continue;
        }
        let (rhs, join, op) = if then_args == &[cond] && else_args.is_empty() {
            (*else_bb, *then_bb, IntBinOp::BitOr)
        } else if else_args == &[cond] && then_args.is_empty() {
            (*then_bb, *else_bb, IntBinOp::BitAnd)
        } else {
            continue;
        };
        let arm = &hir.blocks[rhs.0 as usize];
        let merge = &hir.blocks[join.0 as usize];
        if arm.preds != [head.id]
            || join == head.id
            || merge.preds.len() != 2
            || merge.param_types != [ValueType::UNBOXED_BOOL]
        {
            continue;
        }
        let Terminator::Jump { target, args, is_backedge: false } = &arm.term else { continue };
        let [b] = args[..] else { continue };
        if *target != join || !matches!(hir.inst(b).op, HirOp::I32Cmp { .. }) {
            continue;
        }
        let Some(first) = merge.insts.iter().map(|id| &hir.insts[id.0 as usize]).find(|ins| !ins.dead) else {
            continue;
        };
        let HirOp::ChargeCallFuel { deopt, .. } = first.op else { continue };
        if !arm.insts.iter().all(|id| {
            let ins = &hir.insts[id.0 as usize];
            ins.dead
                || matches!(ins.op, HirOp::I32Cmp { .. } | HirOp::ConstI32(_))
                || matches!(ins.op, HirOp::LoadObjSlotI32 { deopt: d, .. } if d == deopt)
        }) || std::env::var_os("IBEX_JIT_NO_PREDICATE_JOIN").is_some()
        {
            continue;
        }
        // Integer comparisons return canonical zero or one in a GPR.
        let val = hir.emit(rhs, first.bc_pc, ValueType::UNBOXED_BOOL, HirOp::I32Bin { op, a: cond, b });
        hir.blocks[i].term = Terminator::Jump { target: rhs, args: vec![], is_backedge: false };
        hir.blocks[rhs.0 as usize].term = Terminator::Jump { target: join, args: vec![val], is_backedge: false };
        hir.blocks[join.0 as usize].preds = vec![rhs];
    }
}

// @ref LLP 0032.003#2.2 — forward the value of a completed store on
// every incoming edge. Keep the receiver check and every write barrier.
pub(crate) fn forward_join_stores(hir: &mut HirFunction) {
    use crate::hir::{HirOp::*, Repr, ValueType};
    for i in 1..hir.blocks.len() {
        let join = &hir.blocks[i];
        if join.preds.len() < 2 || !join.params.is_empty() {
            continue;
        }
        let mut live = join.insts.iter().map(|id| &hir.insts[id.0 as usize]).filter(|ins| !ins.dead);
        let (Some(guard), Some(read)) = (live.next(), live.next()) else { continue };
        let GuardObjShape { val: recv, shape_id: shape, .. } = guard.op else { continue };
        let LoadObjSlot { obj, slot: index } = read.op else { continue };
        if obj != guard.val
            || read.ty != ValueType::ANY_TAGGED
            || !matches!(hir.inst(recv).op, EntryReg(_) | LoadThis)
        {
            continue;
        }
        let stored = |&p: &crate::hir::BlockId| {
            let from = &hir.blocks[p.0 as usize];
            if !matches!(from.term, Terminator::Jump { target, .. } if target == join.id) {
                return None;
            }
            let last = from.insts.iter().rev().map(|id| &hir.insts[id.0 as usize]).find(|ins| !ins.dead)?;
            let StoreObjSlot { obj, slot, val, .. } = last.op else { return None };
            let GuardObjShape { val: base, shape_id, .. } = hir.inst(obj).op else { return None };
            (slot == index && base == recv && shape_id == shape && hir.val_ty(val).repr == Repr::Tagged)
                .then_some((p, val))
        };
        let edges = join.preds.iter().map(stored).collect::<Option<Vec<_>>>();
        let Some(edges) = edges else { continue };
        if std::env::var_os("IBEX_JIT_NO_EDGE_SLOTS").is_some() {
            continue;
        }
        // Keep the original SSA value in every use, including snapshots.
        let (bb, id, value) = (join.id, read.id, read.val);
        let join = &mut hir.blocks[i];
        join.insts.retain(|&inst| inst != id);
        join.params.push(value);
        join.param_types.push(ValueType::ANY_TAGGED);
        hir.insts[id.0 as usize].op = BlockParam { block: bb, idx: 0 };
        for (p, val) in edges {
            if let Terminator::Jump { args, .. } = &mut hir.blocks[p.0 as usize].term {
                args.push(val);
            }
        }
    }
}

#[cfg(test)]
mod field_tests {
    use super::*;
    use crate::hir::{DeoptState, HirOp::*, IntBinOp, ValueType as T};

    #[test]
    fn widen_for_both_siblings_and_forward_only_matching_writes() {
        for other_slot in [0, 1] {
            let mut h = HirFunction::new(0, 2, 0);
            let [entry, left, right, join] = [0, 1, 2, 3].map(|pc| h.new_block(pc));
            let base = h.emit(entry, 0, T::ANY_TAGGED, EntryReg(0));
            let value = h.emit(entry, 0, T::ANY_TAGGED, EntryReg(1));
            let deopt = h.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, base), (1, value)] });
            let shape = |min_inline_cap| GuardObjShape { val: base, shape_id: 7, min_inline_cap, deopt };
            let first = h.emit(entry, 0, T::TAGGED_OBJECT, shape(1));
            let cond = h.emit(entry, 0, T::UNBOXED_BOOL, TaggedIsNullish(value));
            h.blocks[0].term = Terminator::Branch {
                cond,
                then_bb: left,
                then_args: vec![],
                else_bb: right,
                else_args: vec![],
                then_backedge: false,
                else_backedge: false,
            };
            for (p, cap, slot, val) in [(left, 6, 0, base), (right, 2, other_slot, value)] {
                let obj = h.emit(p, 0, T::TAGGED_OBJECT, shape(cap));
                h.emit(p, 0, T::VOID, StoreObjSlot { obj, slot, val, deopt });
                h.blocks[p.0 as usize].term = Terminator::Jump { target: join, args: vec![], is_backedge: false };
            }
            let obj = h.emit(join, 0, T::TAGGED_OBJECT, shape(1));
            let loaded = h.emit(join, 0, T::ANY_TAGGED, LoadObjSlot { obj, slot: 0 });
            h.blocks[3].term = Terminator::Return(loaded);
            crate::prove::run_gvn_and_bce_only(&mut h);
            assert!(matches!(h.inst(first).op, GuardObjShape { min_inline_cap: 6, deopt: 0, .. }));
            forward_join_stores(&mut h);
            crate::check::check_hir(&h).unwrap();
            assert!(!h.inst(obj).dead);
            assert_eq!(matches!(h.inst(loaded).op, BlockParam { .. }), other_slot == 0);
        }
    }

    #[test]
    fn speculate_integer_comparison_only_at_the_call_exit() {
        for same_exit in [true, false] {
            let mut h = HirFunction::new(0, 1, 0);
            let [head, arm, join] = [0, 1, 2].map(|pc| h.new_block(pc));
            let base = h.emit(head, 0, T::ANY_TAGGED, EntryReg(0));
            let deopt = h.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, base)] });
            let charge =
                if same_exit { deopt } else { h.add_deopt(DeoptState { bc_pc: 1, reg_map: vec![(0, base)] }) };
            let obj = h.emit(
                head,
                0,
                T::TAGGED_OBJECT,
                GuardObjShape { val: base, shape_id: 7, min_inline_cap: 2, deopt },
            );
            let x = h.emit(head, 0, T::ANY_TAGGED, LoadObjSlot { obj, slot: 0 });
            let a = h.emit(head, 0, T::UNBOXED_F64, GuardNum { val: x, deopt });
            let input = h.emit(head, 0, T::UNBOXED_I32, F64ToI32(a));
            let mask = h.emit(head, 0, T::UNBOXED_I32, ConstI32(2));
            let bits = h.emit(head, 0, T::UNBOXED_I32, I32Bin { op: IntBinOp::BitAnd, a: input, b: mask });
            let cond = h.emit(head, 0, T::UNBOXED_BOOL, I32Cmp { op: CmpOp::Eq, a: bits, b: mask });
            h.blocks[0].term = Terminator::Branch {
                cond,
                then_bb: join,
                then_args: vec![cond],
                else_bb: arm,
                else_args: vec![],
                then_backedge: false,
                else_backedge: false,
            };
            let y = h.emit(arm, 0, T::ANY_TAGGED, LoadObjSlot { obj, slot: 1 });
            let b = h.emit(arm, 0, T::UNBOXED_F64, GuardNum { val: y, deopt });
            let test = h.emit(arm, 0, T::UNBOXED_BOOL, F64Cmp { op: CmpOp::Eq, a, b });
            h.blocks[1].term = Terminator::Jump { target: join, args: vec![test], is_backedge: false };
            let result = h.add_block_param(join, T::UNBOXED_BOOL);
            h.emit(join, 0, T::VOID, ChargeCallFuel { count: 1, deopt: charge });
            h.blocks[2].term = Terminator::Return(result);
            h.recompute_preds();
            crate::slots::integer_fields(&mut h);
            assert!(matches!(h.inst(test).op, I32Cmp { .. }));
            fold_predicate_joins(&mut h);
            crate::check::check_hir(&h).unwrap();
            assert_eq!(matches!(h.blocks[0].term, Terminator::Jump { .. }), same_exit);
        }
    }
}
