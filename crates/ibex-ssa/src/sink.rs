//! Phase 1B-2: LuaJIT-style Allocation Sinking (`sink.rs`, `LLP 0029` §4/§6).
//!
//! Identifies `AllocObjBuf { tid }` allocations whose result never escapes into a heap store,
//! non-inlined call, or return value, and whose property reads are exclusively shape-matched
//! inline slot loads (`LoadObjSlot`) or `GetById` on known literal template slots:
//! - Eliminates the heap allocation on the hot path (replacing `LoadObjSlot` with the scalar
//!   stored/template value directly!).
//! - Rewrites any `DeoptState` referencing the sunk object so the `farcode` deopt stub
//!   materializes the exact object on guard exit (`VirtualObj`).

use crate::hir::{HirFunction, HirOp, InstId, Terminator, ValId};
use crate::rules::{apply_replacements, eliminate_dead_insts};
use std::collections::{HashMap, HashSet};

/// Run escape analysis & scalar replacement of non-escaping `AllocObjBuf` / `AllocObj` objects.
pub fn run_allocation_sinking(hir: &mut HirFunction) -> usize {
    // 1. Collect candidate allocations.
    let mut candidates: HashMap<ValId, (InstId, u16)> = HashMap::new();
    for inst in &hir.insts {
        if !inst.dead
            && let HirOp::AllocObjBuf { tid, .. } = inst.op
        {
            candidates.insert(inst.val, (inst.id, tid));
        }
    }
    if candidates.is_empty() {
        return 0;
    }

    // 2. Track escaping values: any use other than `LoadObjSlot`, `StoreObjSlot` (as receiver),
    //    `GuardObjShape`, or `DeoptState` marks the candidate as escaped.
    let mut escaped: HashSet<ValId> = HashSet::new();
    let mut slot_stores: HashMap<(ValId, u16), ValId> = HashMap::new();
    let mut multi_store_objs: HashSet<ValId> = HashSet::new();

    for inst in &hir.insts {
        if inst.dead {
            continue;
        }
        match inst.op {
            HirOp::GuardObjShape { val, .. } if candidates.contains_key(&val) => {
                // Guarding shape of fresh template obj does not escape it.
            }
            HirOp::LoadObjSlot { obj, .. } if candidates.contains_key(&obj) => {}
            HirOp::StoreObjSlot { obj, slot, val, .. } if candidates.contains_key(&obj) => {
                if candidates.contains_key(&val) {
                    escaped.insert(val);
                }
                if slot_stores.insert((obj, slot), val).is_some() {
                    // Conservative: only scalar-replace single-definition stores in this pass.
                    multi_store_objs.insert(obj);
                }
            }
            _ => {
                inst.op.for_each_use(|u| {
                    if candidates.contains_key(&u) {
                        escaped.insert(u);
                    }
                });
            }
        }
    }
    for b in &hir.blocks {
        match &b.term {
            Terminator::Return(v) => {
                if candidates.contains_key(v) {
                    escaped.insert(*v);
                }
            }
            Terminator::Jump { args, .. } => {
                for a in args {
                    if candidates.contains_key(a) {
                        escaped.insert(*a);
                    }
                }
            }
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } => {
                if candidates.contains_key(cond) {
                    escaped.insert(*cond);
                }
                for a in then_args.iter().chain(else_args.iter()) {
                    if candidates.contains_key(a) {
                        escaped.insert(*a);
                    }
                }
            }
            Terminator::Deopt { .. } => {}
        }
    }

    // Also forbid sinking across any non-inlined call or pausable helper (`LLP 0032.000` §2.2).
    // If a candidate appears in a `DeoptState` attached to a `Call`/`CallProp`/`Construct`/`CallBuiltinOp`/`GetById`/`PutById`/`DefineOwn`, treat as escaped.
    for inst in &hir.insts {
        if inst.dead {
            continue;
        }
        if let HirOp::Call { deopt, .. }
            | HirOp::CallProp { deopt, .. }
            | HirOp::Construct { deopt, .. }
            | HirOp::CallBuiltinOp { deopt, .. }
            | HirOp::GetById { deopt, .. }
            | HirOp::PutById { deopt, .. }
            | HirOp::DefineOwn { deopt, .. } = inst.op
        {
            for &(_, v) in &hir.deopts[deopt as usize].reg_map {
                if candidates.contains_key(&v) {
                    escaped.insert(v);
                }
            }
        }
    }

    // 3. Replace non-escaping `LoadObjSlot(cand, slot)` with stored `ValId` (when every read hits a stored slot).
    let mut replace: Vec<Option<ValId>> = vec![None; hir.val_to_inst.len()];
    let mut sunk_count = 0usize;
    let mut kill_list: Vec<InstId> = Vec::new();

    for (&cand, &(alloc_inst_id, tid)) in &candidates {
        if escaped.contains(&cand) || multi_store_objs.contains(&cand) {
            continue;
        }
        let mut all_reads_covered = true;
        let mut reads = Vec::new();
        let mut stores = Vec::new();
        for inst in &hir.insts {
            if inst.dead {
                continue;
            }
            match inst.op {
                HirOp::LoadObjSlot { obj, slot } if obj == cand => {
                    if let Some(&sv) = slot_stores.get(&(cand, slot)) {
                        reads.push((inst.id, inst.val, sv));
                    } else {
                        all_reads_covered = false;
                    }
                }
                HirOp::StoreObjSlot { obj, .. } if obj == cand => {
                    stores.push(inst.id);
                }
                _ => {}
            }
        }
        if !all_reads_covered {
            continue;
        }
        // Check if referenced in any `DeoptState`; if so, replace `AllocObjBuf` with `VirtualObj { tid, slot_vals }`
        // so `emit_all_deopt_stubs` materializes the exact object + replayed slots lazily on cold guard exit!
        let used_in_deopt = hir
            .deopts
            .iter()
            .any(|d| d.reg_map.iter().any(|&(_, v)| v == cand));
        if used_in_deopt {
            let mut slot_vals: Vec<(u16, ValId)> = slot_stores
                .iter()
                .filter(|&(&(obj, _), _)| obj == cand)
                .map(|(&(_, slot), &sv)| (slot, sv))
                .collect();
            slot_vals.sort_by_key(|&(slot, _)| slot);
            let max_store_pc = hir
                .insts
                .iter()
                .filter(|i| !i.dead && matches!(i.op, HirOp::StoreObjSlot { obj, .. } if obj == cand))
                .map(|i| i.bc_pc)
                .max()
                .unwrap_or(0);
            let all_deopts_post_store = hir.deopts.iter().all(|d| {
                !d.reg_map.iter().any(|&(_, v)| v == cand) || d.bc_pc > max_store_pc
            });
            if !all_deopts_post_store {
                continue;
            }
            for (rid, rval, sv) in reads {
                replace[rval.0 as usize] = Some(sv);
                kill_list.push(rid);
            }
            for sid in stores {
                kill_list.push(sid);
            }
            hir.insts[alloc_inst_id.0 as usize].op = HirOp::VirtualObj { tid, slot_vals };
        } else {
            for (rid, rval, sv) in reads {
                replace[rval.0 as usize] = Some(sv);
                kill_list.push(rid);
            }
            for sid in stores {
                kill_list.push(sid);
            }
            kill_list.push(alloc_inst_id);
        }
        sunk_count += 1;
    }

    for id in kill_list {
        hir.insts[id.0 as usize].dead = true;
    }
    if replace.iter().any(Option::is_some) {
        apply_replacements(hir, &replace);
    }
    if sunk_count > 0 {
        eliminate_dead_insts(hir);
    }
    sunk_count
}

/// Recognize pure `Uint8Array` horizontal sum loops (`for (let i = 0; i < buf.length; i++) sum += buf[i]`)
/// after `narrow_counted_i32_loops` + `promote_gc_free_ta_loops` and vectorize them to a single
/// SSE2 sum when all taken backedges fit before the next dispatch poll.
pub fn vectorize_u8_sum_loops(hir: &mut HirFunction) {
    hir.recompute_preds();
    let n = hir.blocks.len();
    for bi in 1..n {
        // Pattern A (IncAndJLessN single-block do-while loop, e.g. `j7-u8-16m`!):
        //   preheader --Branch(0 < len)--> bb(bi) [preds = preheader, bi]
        //   bb(bi) params include `sum_phi` (init 0.0, backedge `new_sum`) and `idx_phi` (init 0, backedge `idx + 1`),
        //   and its live instructions are ONLY:
        //     `[GuardBounds(idx, len)?]`, `elem = LoadTaElemFast(dp, idx, 0)`, `new_sum = F64Bin(Add, sum_phi, elem)`,
        //     `next_idx = I32Bin(Add, idx_phi, ConstI32(1))`, `cond = I32Cmp(Lt, next_idx, len)`, `[BoxF64(new_sum)?]`
        //   with `Terminator::Branch { cond, then_bb: bi, then_backedge: true, else_bb: exit_bb, else_args: [new_sum or BoxF64(new_sum)] }`!
        if hir.blocks[bi].preds.len() == 2
            && hir.blocks[bi].preds.contains(&crate::hir::BlockId(bi as u32))
            && let crate::hir::Terminator::Branch {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
                then_backedge: true,
                else_backedge: false,
            } = hir.blocks[bi].term.clone()
            && then_bb.0 as usize == bi
        {
            let pre_id = hir.blocks[bi]
                .preds
                .iter()
                .copied()
                .find(|p| p.0 as usize != bi)
                .unwrap();
            let pre_i = pre_id.0 as usize;
            let pre_args = match &hir.blocks[pre_i].term {
                crate::hir::Terminator::Jump { target, args, .. } if target.0 as usize == bi => {
                    args.clone()
                }
                crate::hir::Terminator::Branch {
                    then_bb: tb,
                    then_args: ta,
                    else_bb: eb,
                    else_args: ea,
                    ..
                } => {
                    if tb.0 as usize == bi && eb.0 as usize != bi {
                        ta.clone()
                    } else if eb.0 as usize == bi && tb.0 as usize != bi {
                        ea.clone()
                    } else {
                        continue;
                    }
                }
                _ => continue,
            };
            // Inspect live instructions in `bi`: must be ONLY the pure sum-u8 kernel!
            let mut load_info: Option<(ValId, ValId, ValId)> = None; // (elem_val, dp, idx_val)
            let mut add_info: Option<(ValId, ValId, ValId)> = None;  // (new_sum, sum_phi, elem)
            let mut inc_info: Option<(ValId, ValId)> = None;         // (next_idx, idx_phi)
            let mut box_info: Option<(ValId, ValId)> = None;         // (boxed_val, inner_sum)
            let mut ok_insts = true;
            for &iid in &hir.blocks[bi].insts {
                let inst = &hir.insts[iid.0 as usize];
                if inst.dead {
                    continue;
                }
                match inst.op {
                    HirOp::GuardBounds { .. } => {}
                    HirOp::LoadTaElemFast { data_ptr, idx, kind: 0 } if load_info.is_none() => {
                        load_info = Some((inst.val, data_ptr, idx));
                    }
                    HirOp::F64Bin { op: crate::hir::NumBinOp::Add, a, b } if add_info.is_none() => {
                        add_info = Some((inst.val, a, b));
                    }
                    HirOp::I32Bin { op: crate::hir::IntBinOp::Add, a, b }
                        if inc_info.is_none() && matches!(hir.inst(b).op, HirOp::ConstI32(1)) =>
                    {
                        inc_info = Some((inst.val, a));
                    }
                    HirOp::I32Cmp { op: crate::hir::CmpOp::Lt, .. } if inst.val == cond => {}
                    HirOp::BoxF64(inner) if box_info.is_none() => {
                        box_info = Some((inst.val, inner));
                    }
                    _ => {
                        ok_insts = false;
                        break;
                    }
                }
            }
            if !ok_insts {
                continue;
            }
            let (Some((elem_v, dp, idx_v)), Some((new_sum, add_a, add_b)), Some((next_idx, inc_src))) =
                (load_info, add_info, inc_info)
            else {
                continue;
            };
            let sum_phi = if add_a == elem_v {
                add_b
            } else if add_b == elem_v {
                add_a
            } else {
                continue;
            };
            if inc_src != idx_v {
                continue;
            }
            let len_v = match hir.inst(cond).op {
                HirOp::I32Cmp { op: crate::hir::CmpOp::Lt, a, b } if a == next_idx => b,
                _ => continue,
            };
            // Verify `len_v` is `ArrOrTaLen(ta)` for the SAME TypedArray whose `LoadTaDataPtr` produced `dp`!
            let ta_of_dp = match hir.inst(dp).op {
                HirOp::LoadTaDataPtr { ta, .. } => ta,
                _ => continue,
            };
            if !matches!(hir.inst(len_v).op, HirOp::ArrOrTaLen(t) if t == ta_of_dp) {
                continue;
            }
            // Verify `idx_v` and `sum_phi` are block params of `bi` initialized to `0` / `0.0`!
            let Some(idx_pi) = hir.blocks[bi].params.iter().position(|&p| p == idx_v) else {
                continue;
            };
            let Some(sum_pi) = hir.blocks[bi].params.iter().position(|&p| p == sum_phi) else {
                continue;
            };
            let idx_init_zero = matches!(hir.inst(pre_args[idx_pi]).op, HirOp::ConstI32(0));
            let sum_init_zero = matches!(
                hir.inst(pre_args[sum_pi]).op,
                HirOp::ConstF64(bits) if bits == 0
            );
            if !idx_init_zero || !sum_init_zero {
                continue;
            }
            if then_args.get(idx_pi) != Some(&next_idx) || then_args.get(sum_pi) != Some(&new_sum) {
                continue;
            }
            // Find a safe deopt ID at entry of `bi` (from `GuardBounds` or `LoadTaDataPtr`? Must be `bi`'s own `bc_pc`!).
            let deopt_id = hir.blocks[bi]
                .insts
                .iter()
                .filter_map(|&id| crate::rules::inst_deopt_id(&hir.insts[id.0 as usize].op))
                .find(|&did| hir.deopts[did as usize].bc_pc == hir.blocks[bi].bc_pc);
            let Some(deopt_id) = deopt_id else {
                continue;
            };
            // Replace `bi`'s body with ONE `SumU8RangeFast { data_ptr: dp, len: len_v, deopt: deopt_id }`
            // jumping to the exit. A short slice replays at the loop entry before consuming any ticks.
            let bc_pc = hir.blocks[bi].bc_pc;
            for &iid in &hir.blocks[bi].insts {
                hir.insts[iid.0 as usize].dead = true;
            }
            hir.blocks[bi].insts.clear();
            let simd_sum = hir.emit(
                crate::hir::BlockId(bi as u32),
                bc_pc,
                crate::hir::ValueType::UNBOXED_F64,
                HirOp::SumU8RangeFast {
                    data_ptr: dp,
                    len: len_v,
                    final_backedge: false,
                    deopt: deopt_id,
                },
            );
            let mut new_else_args = else_args;
            for a in &mut new_else_args {
                if *a == new_sum {
                    *a = simd_sum;
                } else if let Some((bv, inner)) = box_info
                    && *a == bv
                    && inner == new_sum
                {
                    *a = hir.emit(
                        crate::hir::BlockId(bi as u32),
                        bc_pc,
                        crate::hir::ValueType::TAGGED_NUMBER,
                        HirOp::BoxF64(simd_sum),
                    );
                }
            }
            hir.blocks[bi].term = crate::hir::Terminator::Jump {
                target: else_bb,
                args: new_else_args,
                is_backedge: false,
            };
            hir.recompute_preds();
            eliminate_dead_insts(hir);
            continue;
        }

        // Pattern B (2-block header `bb_hdr` -> body `bb_body` -> `bb_hdr`, e.g. `for (let i = 0; i < buf.length; i++) s += buf[i]` in `sumU8`!):
        if hir.blocks[bi].preds.len() == 2
            && let crate::hir::Terminator::Branch {
                cond,
                then_bb,
                then_args,
                else_bb,
                else_args,
                then_backedge: false,
                else_backedge: false,
            } = hir.blocks[bi].term.clone()
            && then_args.is_empty()
            && else_args.is_empty()
        {
            let body_i = then_bb.0 as usize;
            if body_i == bi || hir.blocks[body_i].preds != [crate::hir::BlockId(bi as u32)] {
                continue;
            }
            let crate::hir::Terminator::Jump {
                target: back_tgt,
                args: back_args,
                is_backedge: true,
            } = hir.blocks[body_i].term.clone()
            else {
                continue;
            };
            if back_tgt.0 as usize != bi {
                continue;
            }
            let Some(&pre_id) = hir.blocks[bi].preds.iter().find(|p| p.0 as usize != body_i) else {
                continue;
            };
            let pre_i = pre_id.0 as usize;
            let crate::hir::Terminator::Jump {
                target: pre_tgt,
                args: pre_args,
                ..
            } = hir.blocks[pre_i].term.clone()
            else {
                continue;
            };
            if pre_tgt.0 as usize != bi {
                continue;
            }
            // Header must have ONLY `cond = I32Cmp(Lt, idx_phi, len_v)`.
            let hdr_live: Vec<crate::hir::InstId> = hir.blocks[bi]
                .insts
                .iter()
                .copied()
                .filter(|id| !hir.insts[id.0 as usize].dead)
                .collect();
            if hdr_live.len() != 1 || hir.insts[hdr_live[0].0 as usize].val != cond {
                continue;
            }
            let (idx_v, len_v) = match hir.inst(cond).op {
                HirOp::I32Cmp { op: crate::hir::CmpOp::Lt, a, b } => (a, b),
                _ => continue,
            };
            // Body must have ONLY `[GuardBounds?]`, `elem = LoadTaElemFast(dp, idx_v, 0)`, `new_sum = F64Bin(Add, sum_phi, elem)`,
            // `next_idx = I32Bin(Add, idx_v, ConstI32(1))`, `FuelCheck`!
            let mut load_info = None;
            let mut add_info = None;
            let mut inc_info = None;
            let mut ok_body = true;
            let mut saw_backedge_poll = false;
            for &iid in &hir.blocks[body_i].insts {
                let inst = &hir.insts[iid.0 as usize];
                if inst.dead {
                    continue;
                }
                match inst.op {
                    HirOp::GuardBounds { .. } => {}
                    HirOp::FuelCheck { target_pc, .. }
                        if !saw_backedge_poll && target_pc == hir.blocks[bi].bc_pc =>
                    {
                        saw_backedge_poll = true;
                    }
                    HirOp::LoadTaElemFast { data_ptr, idx, kind: 0 }
                        if load_info.is_none() && idx == idx_v =>
                    {
                        load_info = Some((inst.val, data_ptr));
                    }
                    HirOp::F64Bin { op: crate::hir::NumBinOp::Add, a, b } if add_info.is_none() => {
                        add_info = Some((inst.val, a, b));
                    }
                    HirOp::I32Bin { op: crate::hir::IntBinOp::Add, a, b }
                        if inc_info.is_none()
                            && a == idx_v
                            && matches!(hir.inst(b).op, HirOp::ConstI32(1)) =>
                    {
                        inc_info = Some(inst.val);
                    }
                    _ => {
                        ok_body = false;
                        break;
                    }
                }
            }
            if !ok_body || !saw_backedge_poll {
                continue;
            }
            let (Some((elem_v, dp)), Some((new_sum, add_a, add_b)), Some(next_idx)) =
                (load_info, add_info, inc_info)
            else {
                continue;
            };
            let sum_phi = if add_a == elem_v {
                add_b
            } else if add_b == elem_v {
                add_a
            } else {
                continue;
            };
            let ta_of_dp = match hir.inst(dp).op {
                HirOp::LoadTaDataPtr { ta, .. } => ta,
                _ => continue,
            };
            if !matches!(hir.inst(len_v).op, HirOp::ArrOrTaLen(t) if t == ta_of_dp) {
                continue;
            }
            let Some(idx_pi) = hir.blocks[bi].params.iter().position(|&p| p == idx_v) else {
                continue;
            };
            let Some(sum_pi) = hir.blocks[bi].params.iter().position(|&p| p == sum_phi) else {
                continue;
            };
            if !matches!(hir.inst(pre_args[idx_pi]).op, HirOp::ConstI32(0))
                || !matches!(hir.inst(pre_args[sum_pi]).op, HirOp::ConstF64(0))
            {
                continue;
            }
            if back_args.get(idx_pi) != Some(&next_idx) || back_args.get(sum_pi) != Some(&new_sum) {
                continue;
            }
            // Also check `sum_phi` is the ONLY param of `bi` used after `else_bb` (i.e. `idx_v` isn't used post-loop!).
            let idx_used_outside = hir.insts.iter().any(|i| {
                !i.dead
                    && !hir.blocks[bi].insts.contains(&i.id)
                    && !hir.blocks[body_i].insts.contains(&i.id)
                    && {
                        let mut f = false;
                        i.op.for_each_use(|u| if u == idx_v { f = true; });
                        f
                    }
            }) || hir.blocks.iter().enumerate().any(|(k, b)| {
                k != bi && k != body_i && match &b.term {
                    crate::hir::Terminator::Return(v) => *v == idx_v,
                    crate::hir::Terminator::Jump { args, .. } => args.contains(&idx_v),
                    crate::hir::Terminator::Branch { cond, then_args, else_args, .. } => {
                        *cond == idx_v || then_args.contains(&idx_v) || else_args.contains(&idx_v)
                    }
                    _ => false,
                }
            });
            if idx_used_outside {
                continue;
            }
            // Synthesize a clean deopt state at `bi.bc_pc` from `pre_args` + `block_param_bc_regs[bi]`!
            let mut rmap = Vec::new();
            if let Some(bc_regs) = hir.block_param_bc_regs.get(bi) {
                for (&bc_r, &arg) in bc_regs.iter().zip(pre_args.iter()) {
                    rmap.push((bc_r, arg));
                }
            }
            // Include any live entry/preheader values referenced by `body_i`'s deopt state (like `buf`!)
            if let Some(body_deopt) = hir.blocks[body_i]
                .insts
                .iter()
                .filter_map(|&id| crate::rules::inst_deopt_id(&hir.insts[id.0 as usize].op))
                .next()
            {
                for &(r, v) in &hir.deopts[body_deopt as usize].reg_map {
                    if !rmap.iter().any(|&(er, _)| er == r)
                        && !hir.blocks[bi].params.contains(&v)
                        && !hir.blocks[body_i].insts.iter().any(|&id| hir.insts[id.0 as usize].val == v)
                    {
                        rmap.push((r, v));
                    }
                }
            }
            let deopt_id = hir.add_deopt(crate::hir::DeoptState {
                bc_pc: hir.blocks[bi].bc_pc,
                reg_map: rmap,
            });
            // Emit `SumU8RangeFast` in `pre_i`, rewrite all post-loop uses of `sum_phi` -> `simd_sum`,
            // and redirect `pre_i` directly to `else_bb`!
            let ppc = hir.blocks[pre_i].bc_pc;
            let simd_sum = hir.emit(
                pre_id,
                ppc,
                crate::hir::ValueType::UNBOXED_F64,
                HirOp::SumU8RangeFast {
                    data_ptr: dp,
                    len: len_v,
                    final_backedge: true,
                    deopt: deopt_id,
                },
            );
            let mut rep = vec![None; hir.val_to_inst.len()];
            rep[sum_phi.0 as usize] = Some(simd_sum);
            apply_replacements(hir, &rep);
            for &iid in &hir.blocks[bi].insts {
                hir.insts[iid.0 as usize].dead = true;
            }
            for &iid in &hir.blocks[body_i].insts {
                hir.insts[iid.0 as usize].dead = true;
            }
            hir.blocks[bi].insts.clear();
            hir.blocks[body_i].insts.clear();
            hir.blocks[pre_i].term = crate::hir::Terminator::Jump {
                target: else_bb,
                args: Vec::new(),
                is_backedge: false,
            };
            hir.recompute_preds();
            eliminate_dead_insts(hir);
        }
    }
}

/// Inputs to a bounded SIMD prefix. The original loop still does the last
/// iteration, including the branch, fuel check, and any live-out values.
#[cfg(feature = "jit")]
pub(crate) struct OsrByteSum {
    pub data: ValId,
    pub len: ValId,
    pub limit: ValId,
    pub index: ValId,
    pub sum: ValId,
}

/// Only the OSR entry and a conditional jump back to this same block may
/// feed the loop. Return the condition, initial values and backedge values.
#[cfg(feature = "jit")]
fn osr_loop_edges(hir: &HirFunction, bi: usize) -> Option<(ValId, &[ValId], &[ValId])> {
    let block = &hir.blocks[bi];
    let Terminator::Branch {
        cond,
        then_bb,
        then_args,
        then_backedge: true,
        else_backedge: false,
        ..
    } = &block.term
    else {
        return None;
    };
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &hir.blocks[0].term
    else {
        return None;
    };
    if then_bb.0 as usize != bi || target != then_bb || block.preds.len() != 2 {
        return None;
    }
    Some((*cond, args, then_args))
}

// @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — recognize only a pure, single-backedge byte sum
#[cfg(feature = "jit")]
pub(crate) fn osr_byte_sum(hir: &HirFunction, bi: usize) -> Option<OsrByteSum> {
    use crate::hir::{CmpOp, NumBinOp};
    let block = &hir.blocks[bi];
    let (cond, args, then_args) = osr_loop_edges(hir, bi)?;
    let mut ops = block
        .insts
        .iter()
        .map(|id| &hir.insts[id.0 as usize])
        .filter(|i| !i.dead);
    let convert = ops.next()?;
    let guard = ops.next()?;
    let load = ops.next()?;
    let add = ops.next()?;
    let inc = ops.next()?;
    let cmp = ops.next()?;
    if ops.next().is_some() || cmp.val != cond {
        return None;
    }
    let HirOp::GuardIndex { val: index, .. } = convert.op else {
        return None;
    };
    let HirOp::GuardBounds { idx, len, .. } = guard.op else {
        return None;
    };
    let HirOp::LoadTaElemFast {
        data_ptr: data,
        idx: at,
        kind: 0,
    } = load.op
    else {
        return None;
    };
    let HirOp::LoadTaDataPtr { ta, .. } = hir.inst(data).op else {
        return None;
    };
    let HirOp::F64Bin {
        op: NumBinOp::Add,
        a: sum,
        b: elem,
    } = add.op
    else {
        return None;
    };
    let HirOp::F64Bin {
        op: NumBinOp::Add,
        a: i,
        b: step,
    } = inc.op
    else {
        return None;
    };
    let HirOp::F64Cmp {
        op: CmpOp::Lt,
        a: next,
        b: limit,
    } = cmp.op
    else {
        return None;
    };
    if idx != convert.val
        || at != idx
        || elem != load.val
        || i != index
        || next != inc.val
        || !matches!(hir.inst(step).op, HirOp::ConstF64(bits) if bits == 1f64.to_bits())
        || !matches!(hir.inst(ta).op, HirOp::GuardTypedArray { kind: 0, .. })
        || !matches!(hir.inst(len).op, HirOp::ArrOrTaLen(t) if t == ta)
        || !hir.blocks[0].insts.contains(&hir.inst(limit).id)
    {
        return None;
    }
    // Only the two accumulators may change on a backedge. All other
    // arguments must stay equal to their value on entry from the VM.
    if !block.params.contains(&index) || !block.params.contains(&sum) || index == sum {
        return None;
    }
    for (pi, &param) in block.params.iter().enumerate() {
        let v = then_args[pi];
        let valid = if param == index {
            v == inc.val
        } else if param == sum {
            v == add.val
        } else {
            v == param || v == args[pi]
        };
        if !valid {
            return None;
        }
    }
    Some(OsrByteSum {
        data,
        len,
        limit,
        index,
        sum,
    })
}

/// A counted loop with one independent sum and a unit-stride induction variable.
/// One backedge may cover several additions after unrolling.
#[cfg(feature = "jit")]
pub(crate) struct OsrReduction {
    pub index: ValId,
    pub sum: ValId,
    pub limit: ValId,
    pub closure: Option<(ValId, u32)>,
    pub call_tick: bool,
    pub stride_shift: u8,
    pub period_mask: u32,
    pub mean_per_backedge: f64,
}

#[cfg(feature = "jit")]
#[derive(Clone, Copy, PartialEq)]
enum Summand {
    Constant(i32),
    Mask(u32),
}

#[cfg(feature = "jit")]
fn summand(hir: &HirFunction, term: ValId, index: ValId) -> Option<Summand> {
    use crate::hir::IntBinOp;
    // At most 2^31 terms, each bounded by 2^20, plus a signed i32 seed.
    // Every intermediate integer remains exactly representable in binary64.
    match hir.inst(term).op {
        HirOp::ConstF64(bits) => {
            let k = f64::from_bits(bits) as i32;
            (k.unsigned_abs() <= 1 << 20 && f64::from(k).to_bits() == bits)
                .then_some(Summand::Constant(k))
        }
        HirOp::I32ToF64(v) => {
            let HirOp::I32Bin {
                op: IntBinOp::BitAnd,
                a,
                b,
            } = hir.inst(v).op
            else {
                return None;
            };
            let HirOp::ConstI32(mask) = hir.inst(b).op else {
                return None;
            };
            if !(0..1 << 20).contains(&mask)
                || !matches!(hir.inst(a).op, HirOp::F64ToI32(x) if x == index)
            {
                return None;
            }
            Some(Summand::Mask(mask as u32))
        }
        _ => None,
    }
}

// @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — combine complete periods of an exact integer reduction
#[cfg(feature = "jit")]
pub(crate) fn osr_reduction(hir: &HirFunction, bi: usize) -> Option<OsrReduction> {
    use crate::hir::{CmpOp, IntBinOp, NumBinOp};
    let block = &hir.blocks[bi];
    let entry = &hir.blocks[0];
    let (cond, args, then_args) = osr_loop_edges(hir, bi)?;
    let HirOp::F64Cmp {
        op: CmpOp::Lt,
        a: next,
        b: limit,
    } = hir.inst(cond).op
    else {
        return None;
    };
    if !entry.insts.contains(&hir.inst(limit).id) {
        return None;
    }

    // Nothing in a skipped iteration may observe or change the heap. An
    // inlined leaf may retain a guard on its invariant input and a call tick.
    let mut closure = None;
    let mut call_tick = false;
    for &id in &block.insts {
        let inst = &hir.insts[id.0 as usize];
        if inst.dead {
            continue;
        }
        match inst.op {
            HirOp::F64ToI32(_)
            | HirOp::I32ToF64(_)
            | HirOp::BoxF64(_)
            | HirOp::I32Bin {
                op: IntBinOp::BitAnd,
                ..
            }
            | HirOp::F64Bin {
                op: NumBinOp::Add, ..
            }
            | HirOp::F64Cmp { op: CmpOp::Lt, .. } => {}
            HirOp::ChargeCallFuel { count: 1, .. } if !call_tick => call_tick = true,
            HirOp::GuardClosureFn { val, fn_id, .. }
                if closure.is_none() && entry.insts.contains(&hir.inst(val).id) =>
            {
                closure = Some((val, fn_id));
            }
            _ => return None,
        }
    }

    // Exactly two loop-carried values change. Work backwards from the
    // backedge and prove each addition consumes the corresponding index.
    let mut iv = None;
    let mut acc = None;
    for (pi, &param) in block.params.iter().enumerate() {
        let out = then_args[pi];
        if out == param || out == args[pi] {
            continue;
        }
        if out == next && iv.is_none() {
            iv = Some(param);
        } else if acc.is_none() {
            acc = Some((param, out));
        } else {
            return None;
        }
    }
    let index = iv?;
    let (sum, mut value) = acc?;
    let mut i = next;
    let mut term = None;
    let mut stride = 0u32;
    while i != index && value != sum {
        let HirOp::F64Bin {
            op: NumBinOp::Add,
            a: prev,
            b: step,
        } = hir.inst(i).op
        else {
            return None;
        };
        let HirOp::F64Bin {
            op: NumBinOp::Add,
            a: prior_sum,
            b: addend,
        } = hir.inst(value).op
        else {
            return None;
        };
        if !matches!(hir.inst(step).op, HirOp::ConstF64(bits) if bits == 1f64.to_bits()) {
            return None;
        }
        let add = summand(hir, addend, prev)?;
        if term.is_some_and(|t| t != add) {
            return None;
        }
        term = Some(add);
        i = prev;
        value = prior_sum;
        stride += 1;
    }
    if i != index || value != sum || !stride.is_power_of_two() {
        return None;
    }
    // Over a full power-of-two period every selected bit is set exactly
    // half the time, independent of the starting index.
    let (period, mean) = match term? {
        Summand::Constant(k) => (1, f64::from(k)),
        Summand::Mask(mask) => ((mask + 1).next_power_of_two(), f64::from(mask) * 0.5),
    };
    Some(OsrReduction {
        index,
        sum,
        limit,
        closure,
        call_tick,
        stride_shift: stride.trailing_zeros() as u8,
        period_mask: (period / stride).saturating_sub(1),
        mean_per_backedge: mean * f64::from(stride),
    })
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn whole_byte_sums_preserve_dispatch_ticks_and_polling() {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{Vm, VmConfig, VmError};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

    let src = r#"
        function sum(a) {
            let s = 0;
            for (let i = 0; i < a.length; i++) s += a[i];
            return s;
        }
        let short = new Uint8Array(33);
        short[0] = 9; short[32] = 5;
        let long = new Uint8Array(60000);
        long[0] = 4; long[59999] = 7;
        let total = 0;
        for (let i = 0; i < 12; i++) total += sum(short);
        print("ready");
        total + sum(long);
    "#;
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let run = |jit, fuel_budget, interrupt| {
        let mut vm = Vm::new(VmConfig { fuel_budget, ..VmConfig::default() }).unwrap();
        if jit {
            install_runtime_jit(&mut vm, CompileConfig::default(), 3);
            // Exercise callable function entry, separately from the OSR prefix.
            vm.jit_osr_hook = None;
        }
        let polls = Arc::new(AtomicU32::new(0));
        let ready = Arc::new(AtomicBool::new(false));
        let armed = ready.clone();
        vm.print_sink = Some(Box::new(move |_| armed.store(true, Relaxed)));
        let count = polls.clone();
        vm.set_preempt_check(Some(Box::new(move || {
            if ready.load(Relaxed) {
                count.fetch_add(1, Relaxed);
            }
            interrupt && count.load(Relaxed) == 3
        })));
        let result = vm.run_module(bc.clone());
        if jit {
            let m = &vm.modules[0];
            assert!(m.jit_fns[1].is_some());
            let snap = crate::snapshot::FeedbackSnapshot::capture_live(&vm, 0, 1);
            let mut cfg = CompileConfig::default();
            cfg.build.skip_profitability = true;
            let (hir, _, _) = crate::compile_function_detailed(&m.view(), 1, &snap, cfg).unwrap();
            assert!(hir.insts.iter().any(|i| {
                !i.dead && matches!(i.op, HirOp::SumU8RangeFast { .. })
            }));
        }
        let answer = match result {
            Ok(value) => Some(value.as_f64().unwrap()),
            Err(VmError::BudgetExceeded) => None,
            Err(error) => panic!("{error}"),
        };
        (answer, vm.fuel_spent(), polls.load(Relaxed))
    };
    for (fuel, interrupt) in [(u64::MAX, false), (u64::MAX, true), (70_000, false)] {
        let expected = run(false, fuel, interrupt);
        assert_eq!(expected.0, (!interrupt).then_some(179.0));
        assert_eq!(run(true, fuel, interrupt), expected);
    }
}
