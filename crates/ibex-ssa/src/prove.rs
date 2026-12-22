//! Go `cmd/compile`-style dominator-tree `factsTable` + redundant guard/bounds elimination (`prove.rs`)
//! plus GVN and effect-guided LICM (`opt.rs` combined in `prove.rs` for concise cohesion under 1,500 lines).
//!
//! Eliminates:
//! - Dominated duplicate `GuardProtoEpoch`, `GuardInlineAsciiStr`, `GuardObjShape`, `GuardNum`,
//!   `GuardPackedDoubleArr`, `GuardTypedArray`, `GuardClosureFn`
//! - Dominated `GuardBounds(idx, len)` when `0 <= idx < len` is already proved by an enclosing
//!   `F64Cmp(Lt, I32ToF64(idx), I32ToF64(len))` branch or dominating `GuardBounds`
//! - Dominated `InlineStrLen` / `LoadObjSlot` when no intervening write aliases `READ_OBJ`
//! - Loop-invariant guard & pure-expression hoisting into single-preheader loop entry blocks!
//!
//! Abstract domain transfer functions are formally proved in `formal/IbexFormal/JitOpt.lean`.

use crate::hir::{CmpOp, Effect, HirFunction, HirOp, InstId, Terminator, ValId};
use crate::rules::apply_replacements;
use std::collections::{HashMap, HashSet};

/// Compute immediate dominators (Cooper-Harvey-Kennedy iterative algorithm) and dominator tree.
pub fn compute_dom_tree(hir: &HirFunction) -> (Vec<Option<usize>>, Vec<Vec<usize>>) {
    let n = hir.blocks.len();
    let mut idom: Vec<Option<usize>> = vec![None; n];
    if n == 0 {
        return (idom, Vec::new());
    }
    idom[0] = Some(0);

    // Reverse postorder via DFS from block 0.
    let mut visited = vec![false; n];
    let mut postorder = Vec::with_capacity(n);
    fn dfs(hir: &HirFunction, b: usize, visited: &mut [bool], out: &mut Vec<usize>) {
        if visited[b] {
            return;
        }
        visited[b] = true;
        match &hir.blocks[b].term {
            Terminator::Jump { target, .. } => dfs(hir, target.0 as usize, visited, out),
            Terminator::Branch {
                then_bb, else_bb, ..
            } => {
                dfs(hir, then_bb.0 as usize, visited, out);
                dfs(hir, else_bb.0 as usize, visited, out);
            }
            Terminator::Return(_) | Terminator::Deopt { .. } => {}
        }
        out.push(b);
    }
    dfs(hir, 0, &mut visited, &mut postorder);
    postorder.reverse();
    let mut rpo_num = vec![usize::MAX; n];
    for (idx, &b) in postorder.iter().enumerate() {
        rpo_num[b] = idx;
    }

    let intersect = |mut a: usize, mut b: usize, idom: &[Option<usize>]| -> usize {
        while a != b {
            while rpo_num[a] > rpo_num[b] {
                a = idom[a].unwrap_or(0);
            }
            while rpo_num[b] > rpo_num[a] {
                b = idom[b].unwrap_or(0);
            }
        }
        a
    };

    let mut changed = true;
    while changed {
        changed = false;
        for &b in postorder.iter().skip(1) {
            let mut new_idom: Option<usize> = None;
            for &p in &hir.blocks[b].preds {
                let pi = p.0 as usize;
                if idom[pi].is_some() {
                    new_idom = Some(match new_idom {
                        None => pi,
                        Some(cur) => intersect(pi, cur, &idom),
                    });
                }
            }
            if new_idom != idom[b] {
                idom[b] = new_idom;
                changed = true;
            }
        }
    }

    let mut children = vec![Vec::new(); n];
    for (b, &dom) in idom.iter().enumerate().take(n).skip(1) {
        if let Some(p) = dom
            && p != b
        {
            children[p].push(b);
        }
    }
    (idom, children)
}

mod facts;
pub(crate) mod schedule;
pub(crate) use schedule::optimize;
use facts::{Facts, FactsScope};

/// Dominator-tree GVN + redundant guard / bounds elimination pass (no LICM or loop rewrites).
pub fn run_gvn_and_bce_only(hir: &mut HirFunction) {
    schedule::Passes::new(hir, false).gvn(hir);
}

fn run_gvn(hir: &mut HirFunction, children: &[Vec<usize>]) -> bool {
    let inline = cfg!(all(feature = "jit", unix, target_arch = "x86_64"))
        && std::env::var_os("IBEX_JIT_NO_INLINE_FACTS").is_none();
    widen_block_obj_shape_caps(hir, inline);
    let mut replace: Vec<Option<ValId>> = vec![None; hir.val_to_inst.len()];
    let mut to_kill: Vec<InstId> = Vec::new();
    let mut op_rewrites: Vec<(InstId, HirOp)> = Vec::new();
    let mut scope = FactsScope::new(inline);
    walk_dom(hir, 0, children, &mut scope, &mut replace, &mut to_kill, &mut op_rewrites);
    let changed = !to_kill.is_empty() || !op_rewrites.is_empty();
    apply_op_rewrites(hir, op_rewrites);
    for id in to_kill {
        hir.insts[id.0 as usize].dead = true;
    }
    if replace.iter().any(Option::is_some) {
        apply_replacements(hir, &replace);
        return true;
    }
    changed
}

// @ref LLP 0032.003#2.2 — siblings may require different capacities.
// Accumulate the maximum without changing the first check's snapshot.
fn apply_op_rewrites(hir: &mut HirFunction, rewrites: Vec<(InstId, HirOp)>) {
    for (id, new_op) in rewrites {
        let op = &mut hir.insts[id.0 as usize].op;
        if let (
            HirOp::GuardObjShape { min_inline_cap: first, .. },
            HirOp::GuardObjShape { min_inline_cap: next, .. },
        ) = (&mut *op, &new_op)
        {
            *first = (*first).max(*next);
        } else {
            *op = new_op;
        }
    }
}

fn widen_block_obj_shape_caps(hir: &mut HirFunction, inline: bool) {
    for bi in 0..hir.blocks.len() {
        let mut first_guard: Facts<(ValId, u32), InstId> = Facts::new(inline);
        for &iid in &hir.blocks[bi].insts {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            if inst.op.effect().has(Effect::WRITE_OBJ)
                && !matches!(
                    inst.op,
                    HirOp::StoreObjSlot { .. } | HirOp::StoreObjOverflowSlot { .. }
                )
            {
                first_guard.clear();
            }
            if let HirOp::GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } = inst.op
            {
                if let Some(&first_id) = first_guard.get(&(val, shape_id)) {
                    if let HirOp::GuardObjShape {
                        min_inline_cap: ref mut cap0,
                        ..
                    } = hir.insts[first_id.0 as usize].op
                        && min_inline_cap > *cap0
                    {
                        *cap0 = min_inline_cap;
                    }
                } else {
                    first_guard.insert((val, shape_id), iid);
                }
            }
        }
    }
}

/// Run dominator-tree guard elimination, bounds proof, GVN, load-forwarding, and effect-guided LICM.
pub fn run_prove_and_opt(hir: &mut HirFunction) {
    schedule::Passes::new(hir, false).prove(hir);
}

// @ref LLP 0032.003#2.2 — propagate value numbers through dependent
// guards in the same pass. Keep heap effect invalidations unchanged.
fn representative(val: ValId, replace: &[Option<ValId>]) -> ValId {
    match replace[val.0 as usize] {
        Some(prev) if std::env::var_os("IBEX_JIT_NO_LOCAL_GVN").is_none() => prev,
        _ => val,
    }
}

// @ref LLP 0032.003#2.2 — facts at the fork also survive a short-circuit
// branch where one successor is the join itself. Never cross a backedge.
fn read_only_diamond(hir: &HirFunction, join: usize) -> bool {
    let [a, b] = hir.blocks[join].preds[..] else { return false };
    if a == b || a.0 as usize == join || b.0 as usize == join {
        return false;
    }
    let direct = |id: crate::hir::BlockId| {
        matches!(hir.blocks[id.0 as usize].term, Terminator::Branch { .. })
    };
    let (fork, first) = if direct(a) {
        (a, b)
    } else if direct(b) {
        (b, a)
    } else {
        let [fork] = hir.blocks[a.0 as usize].preds[..] else { return false };
        if fork == a || fork == b || fork.0 as usize == join {
            return false;
        }
        (fork, a)
    };
    let short = fork == a || fork == b;
    let second = if short { crate::hir::BlockId(join as u32) } else { b };
    let Terminator::Branch { then_bb, else_bb, then_backedge: false, else_backedge: false, .. }
        = hir.blocks[fork.0 as usize].term else { return false };
    if (then_bb, else_bb) != (first, second) && (then_bb, else_bb) != (second, first) {
        return false;
    }
    let pure_arm = |arm: crate::hir::BlockId| {
        let block = &hir.blocks[arm.0 as usize];
        block.preds == [fork]
            && matches!(block.term, Terminator::Jump { target, is_backedge: false, .. }
                if target.0 as usize == join)
            && block.insts.iter().all(|i| {
                let inst = &hir.insts[i.0 as usize];
                inst.dead || inst.op.effect().is_pure_for_gvn()
            })
    };
    pure_arm(first) && (short || pure_arm(second))
        && std::env::var_os("IBEX_JIT_NO_DIAMOND").is_none()
        && (!short || std::env::var_os("IBEX_JIT_NO_SHORT_CIRCUIT").is_none())
}

fn walk_dom(
    hir: &HirFunction,
    bb: usize,
    children: &[Vec<usize>],
    facts: &mut FactsScope,
    replace: &mut [Option<ValId>],
    to_kill: &mut Vec<InstId>,
    op_rewrites: &mut Vec<(InstId, HirOp)>,
) {
        // A loop backedge or another incoming path may change the heap.
        // Preserve the fork's facts only for a proven read-only diamond.
        if hir.blocks[bb].preds.len() > 1 && !read_only_diamond(hir, bb) {
            facts.global = None;
            facts.obj_slots.clear();
            facts.poly_reads.clear();
            facts.obj_ov_slots.clear();
            facts.proto_method_upvals.clear();
            facts.obj_shapes.clear();
            facts.proto_epochs.clear();
            facts.packed_arrs.clear();
            facts.packed_val_arrs.clear();
            facts.ta_ptrs.clear();
        }
        // Mark any non-negative `i32` block params (`i32_min >= 0`, e.g. loop counters proven `>= 0`!)
        for (&pv, &pty) in hir.blocks[bb].params.iter().zip(hir.blocks[bb].param_types.iter()) {
            if pty.repr == crate::hir::Repr::I32 && pty.i32_min >= 0 {
                facts.non_neg_i32.insert(pv);
            }
        }
    // @ref LLP 0032.001#2.1 — keep this fact local. The backedge can
    // publish a different instance of the same allocation instruction.
    let mut fresh = None;
    let mut cell_read = None;
    for &inst_id in &hir.blocks[bb].insts {
        let inst = &hir.insts[inst_id.0 as usize];
        if inst.dead {
            continue;
        }
        // @ref LLP 0032.003#2.2 — ARM exits before any user hook. Keep the
        // call barrier for register allocation. The x86-64 paired test
        // matcher needs both constructor loads in the instruction stream.
        let eff = if cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))
            && matches!(inst.op, HirOp::TaggedInstanceOf { inline_regs: 0, .. })
        {
            Effect::READ_OBJ.union(Effect::MAY_DEOPT)
        } else {
            inst.op.effect()
        };
        // @ref LLP 0032.003#2.2 — reuse a global receiver until invalidated.
        // Its data properties remain guarded separately.
        if eff.has(Effect::MAY_GC) || eff.has(Effect::WRITE_GLOBAL) {
            facts.global = None;
        } else if matches!(inst.op, HirOp::LoadGlobal) {
            if let Some(prev) = facts.global && std::env::var_os("IBEX_JIT_NO_GVN_GLOBAL").is_none() {
                replace[inst.val.0 as usize] = Some(prev);
                to_kill.push(inst_id);
            } else {
                facts.global = Some(inst.val);
            }
        }
        if inst.op.creates_object() {
            fresh = Some(inst.val);
            cell_read = None;
        } else if let Some(obj) = fresh {
            match inst.op {
                HirOp::LoadCell(_) => cell_read = Some(inst.val),
                HirOp::TaggedStrictEq { a, b } | HirOp::TaggedStrictNeq { a, b }
                    if (a == obj && cell_read == Some(b)) || (b == obj && cell_read == Some(a)) =>
                {
                    let neq = matches!(inst.op, HirOp::TaggedStrictNeq { .. });
                    op_rewrites.push((inst_id, HirOp::ConstBool(neq)));
                    continue;
                }
                // A direct field initializer cannot publish to an upvalue
                // or call a setter. Generic indexed writes can do both.
                HirOp::StoreObjSlot { obj: recv, .. } if recv == obj => {}
                _ if !eff.is_pure_for_gvn() => fresh = None,
                _ => {}
            }
        }
        // @ref LLP 0032.001#2.1 — invalidate every receiver on a possible aliasing write.
        if eff.has(Effect::WRITE_OBJ) || eff.has(Effect::MAY_GC) {
            facts.poly_reads.clear();
        }
        // `StoreObjSlot` writes an EXISTING inline slot (`slot`) on a shape-guarded `ObjectCell`:
        // - It NEVER changes ANY object's `shape_id` or `inline_cap` (so `facts.obj_shapes` stays valid!).
        // - It NEVER modifies any OTHER slot `s != slot` on any object (only invalidates `s == slot`!),
        //   AND its slow path only boxes a double in the nursery (cannot run JS getters/setters or detach TypedArrays)!
        if let HirOp::StoreObjSlot { obj, slot, val, .. } = inst.op {
            facts.obj_slots.retain(|&(_, s), _| s != slot);
            facts.obj_slots.insert((obj, slot), val);
            facts.ta_ptrs.clear();
            continue;
        }
        // `StoreObjOverflowSlot` writes an EXISTING overflow slot (`ov_slot`) on a shape-guarded `ObjectCell`:
        // - It NEVER changes ANY object's `shape_id`, `inline_cap`, or inline slots!
        // - It ONLY mutates overflow slot `ov_slot`, keeping all other `obj_ov_slots` & `obj_slots` live!
        if let HirOp::StoreObjOverflowSlot {
            obj, ov_slot, val, ..
        } = inst.op
        {
            facts.obj_ov_slots.retain(|&(_, s), _| s != ov_slot);
            facts.obj_ov_slots.insert((obj, ov_slot), val);
            facts.ta_ptrs.clear();
            continue;
        }
        if eff.has(Effect::WRITE_OBJ) || (eff.has(Effect::MAY_GC) && !matches!(inst.op, HirOp::LoadStr(_))) {
            facts.obj_slots.clear();
            facts.obj_ov_slots.clear();
        }
        if eff.has(Effect::MAY_GC) && !matches!(inst.op, HirOp::LoadStr(_)) {
            facts.ta_ptrs.clear();
            facts.ta_lens.clear();
            facts.typed_arr_vals.clear();
        }
        if eff.has(Effect::WRITE_GLOBAL) {
            facts.proto_epochs.clear();
            facts.proto_method_upvals.clear();
        }
        if eff.has(Effect::WRITE_OBJ) {
            facts.obj_shapes.clear();
        }
        if eff.has(Effect::WRITE_ARR) {
            facts.packed_arrs.clear();
            facts.packed_val_arrs.clear();
        }

        match inst.op {
            HirOp::ConstF64(bits) => {
                if let Some(&prev) = facts.const_f64.get(&bits) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.const_f64.insert(bits, inst.val);
                }
            }
            HirOp::ConstI32(k) => {
                if k >= 0 {
                    facts.non_neg_i32.insert(inst.val);
                }
                if let Some(&prev) = facts.const_i32.get(&k) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.const_i32.insert(k, inst.val);
                }
            }
            HirOp::GuardProtoEpoch { expected, .. } => {
                if facts.proto_epochs.contains(&expected) {
                    to_kill.push(inst_id);
                } else {
                    facts.proto_epochs.insert(expected);
                }
            }
            HirOp::GuardInlineAsciiStr { val, .. } => {
                if let Some(&prev) = facts.ascii_strs.get(&val) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.ascii_strs.insert(val, inst.val);
                }
            }
            HirOp::GuardNum { val, .. } => {
                // @ref LLP 0032.003#2.2 — a repeated load can already have a number guard.
                let val = representative(val, replace);
                if let Some(&prev) = facts.guarded_nums.get(&val) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.guarded_nums.insert(val, inst.val);
                }
            }
            // @ref LLP 0032.003#2.2 — an exact conversion depends only on the
            // input number. Array bounds and storage still need separate checks.
            HirOp::GuardIndex { val, .. } => {
                if let Some(&prev) = facts.guarded_indices.get(&val) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.guarded_indices.insert(val, inst.val);
                }
            }
            HirOp::GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } => {
                let val = representative(val, replace);
                // @ref LLP 0032.003#2.2 — a later access can require a larger
                // minimum capacity even when it reads the same receiver.
                if let Some(&(cap, prev)) = facts.obj_shapes.get(&(val, shape_id))
                    && (cap >= min_inline_cap || std::env::var_os("IBEX_JIT_NO_DOM_CAP").is_none())
                {
                    if cap < min_inline_cap {
                        op_rewrites.push((hir.inst(prev).id, inst.op.clone()));
                    }
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.obj_shapes.insert((val, shape_id), (min_inline_cap, inst.val));
                }
            }
            HirOp::GuardNativeFn {
                val, builtin_id, ..
            } => {
                let val = representative(val, replace);
                if facts.native_fns.contains(&(val, builtin_id)) {
                    to_kill.push(inst_id);
                } else {
                    facts.native_fns.insert((val, builtin_id));
                }
            }
            HirOp::F64Bin { op, a, b } => {
                if let Some(&prev) = facts.f64_bins.get(&(op, a, b)) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.f64_bins.insert((op, a, b), inst.val);
                }
            }
            HirOp::I32Bin { op, a, b } => {
                if let Some(&prev) = facts.i32_bins.get(&(op, a, b)) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.i32_bins.insert((op, a, b), inst.val);
                }
            }
            HirOp::BoxF64(f) => {
                if let Some(&prev) = facts.box_f64s.get(&f) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.box_f64s.insert(f, inst.val);
                }
            }
            HirOp::GuardPackedDoubleArr { val, .. } => {
                if let Some(&prev) = facts.packed_arrs.get(&val) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.packed_arrs.insert(val, inst.val);
                    facts.packed_arrs.insert(inst.val, inst.val);
                }
            }
            HirOp::GuardPackedValuesArr { val, .. } => {
                if let Some(&prev) = facts.packed_val_arrs.get(&val) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.packed_val_arrs.insert(val, inst.val);
                    facts.packed_val_arrs.insert(inst.val, inst.val);
                }
            }
            HirOp::GuardTypedArray { val, kind, .. } => {
                // Also recognize `val` itself as already being a guarded TypedArray of `kind`
                // (`GuardTypedArray(GuardTypedArray(x, k), k) -> GuardTypedArray(x, k)`!), e.g. when
                // `bb0` eagerly guarded `this._halfedges` and `bb14` emits `GuardTypedArray(v202, 5)`!
                if let HirOp::GuardTypedArray { kind: inner_k, .. } = hir.inst(val).op
                    && inner_k == kind
                    && facts.typed_arr_vals.contains_key(&(val, kind))
                {
                    replace[inst.val.0 as usize] = Some(val);
                    to_kill.push(inst_id);
                } else if let Some(&prev) = facts.typed_arr_vals.get(&(val, kind)) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.typed_arr_vals.insert((val, kind), inst.val);
                    facts.typed_arr_vals.insert((inst.val, kind), inst.val);
                }
            }
            HirOp::LoadTaDataPtr { ta, .. } => {
                if let Some(&prev) = facts.ta_ptrs.get(&ta) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.ta_ptrs.insert(ta, inst.val);
                }
            }
            HirOp::ArrOrTaLen(ta) => {
                facts.non_neg_i32.insert(inst.val);
                if let Some(&prev) = facts.ta_lens.get(&ta) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.ta_lens.insert(ta, inst.val);
                }
            }
            // String contents are immutable. Reuse only a dominating test of
            // the same tagged value, including its non-string sentinel.
            HirOp::SingleUnit { val, .. } => {
                let key = representative(val, replace);
                if let Some(&prev) = facts.single_units.get(&key) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.single_units.insert(key, inst.val);
                }
            }
            HirOp::InlineStrLen(s) => {
                facts.non_neg_i32.insert(inst.val);
                if let Some(&prev) = facts.str_lens.get(&s) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.str_lens.insert(s, inst.val);
                }
            }
            HirOp::InlineStrCharCode { .. } => {
                facts.non_neg_i32.insert(inst.val);
            }
            HirOp::GuardBounds { idx, len, .. } => {
                if facts.proved_bounds.contains(&(idx, len)) {
                    to_kill.push(inst_id);
                } else {
                    facts.proved_bounds.insert((idx, len));
                    facts.non_neg_i32.insert(idx);
                }
            }
            // @ref LLP 0032.001#2.1 — the first successful guard proves an own
            // data read even if the second PIC observed fewer receiver shapes.
            HirOp::LoadObjSlotPoly { obj, .. } => {
                if let Some(&atom) = hir.poly_atoms.get(&inst.val) {
                    let key = (representative(obj, replace), atom);
                    if let Some(&prev) = facts.poly_reads.get(&key) {
                        replace[inst.val.0 as usize] = Some(prev);
                        to_kill.push(inst_id);
                    } else {
                        facts.poly_reads.insert(key, inst.val);
                    }
                }
            }
            HirOp::LoadObjSlot { obj, slot } => {
                let obj = representative(obj, replace);
                if let Some(&prev) = facts.obj_slots.get(&(obj, slot)) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.obj_slots.insert((obj, slot), inst.val);
                }
            }
            HirOp::LoadObjOverflowSlot { obj, ov_slot, .. } => {
                // @ref LLP 0032.003#2.2 — use the same guarded receiver
                // for both inline and overflow loads after a read-only join.
                let obj = representative(obj, replace);
                if let Some(&prev) = facts.obj_ov_slots.get(&(obj, ov_slot)) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.obj_ov_slots.insert((obj, ov_slot), inst.val);
                }
            }
            HirOp::LoadProtoMethodUpval {
                recv,
                callee_fn_id,
                holder_slot,
                holder_is_overflow,
                uv_idx,
                ..
            } => {
                let key = (recv, callee_fn_id, holder_slot, holder_is_overflow, uv_idx);
                if let Some(&prev) = facts.proto_method_upvals.get(&key) {
                    replace[inst.val.0 as usize] = Some(prev);
                    to_kill.push(inst_id);
                } else {
                    facts.proto_method_upvals.insert(key, inst.val);
                }
            }
            HirOp::StoreObjSlot { obj, slot, val, .. } => {
                facts.obj_slots.insert((obj, slot), val);
            }
            HirOp::StoreObjOverflowSlot { obj, ov_slot, val, .. } => {
                facts.obj_ov_slots.insert((obj, ov_slot), val);
            }
            HirOp::TaggedStrictEq { a, b } | HirOp::TaggedStrictNeq { a, b } => {
                // `LLP 0032.003` §2.2.1: if one side is `BoxF64(fa)` and the other has a dominating
                // `GuardNum(b) -> fb` (e.g. `Delaunay._step`: `triangles[e] === i` where `i` is a
                // loop param already guarded by `GuardNum`!), fold directly to `F64Cmp(Eq/Neq, fa, fb)`!
                let cmp_op = if matches!(inst.op, HirOp::TaggedStrictNeq { .. }) {
                    CmpOp::Neq
                } else {
                    CmpOp::Eq
                };
                let unboxed_a = match hir.inst(a).op {
                    HirOp::BoxF64(fa) => Some(fa),
                    _ => facts.guarded_nums.get(&a).copied(),
                };
                let unboxed_b = match hir.inst(b).op {
                    HirOp::BoxF64(fb) => Some(fb),
                    _ => facts.guarded_nums.get(&b).copied(),
                };
                if let (Some(fa), Some(fb)) = (unboxed_a, unboxed_b) {
                    op_rewrites.push((
                        inst_id,
                        HirOp::F64Cmp {
                            op: cmp_op,
                            a: fa,
                            b: fb,
                        },
                    ));
                }
            }
            _ => {}
        }
    }

    // Propagate branch-edge facts to dominated children (`if (i < len)` -> `proved_bounds.insert((i, len))` in then_bb!).
    // @ref LLP 0032.001#2.1 — the final child owns every remaining use of
    // this scope. Share it down linear paths and copy only for siblings.
    for (i, &child) in children[bb].iter().enumerate() {
        let mut branch;
        let child_facts = if i + 1 == children[bb].len() {
            &mut *facts
        } else {
            branch = facts.clone();
            &mut branch
        };
        if let Terminator::Branch {
            cond, then_bb, ..
        } = hir.blocks[bb].term
            && then_bb.0 as usize == child
            && hir.blocks[child].preds.len() == 1
        {
            match hir.inst(cond).op {
                HirOp::I32Cmp {
                    op: CmpOp::Lt,
                    a,
                    b,
                } if child_facts.non_neg_i32.contains(&a) => {
                    child_facts.proved_bounds.insert((a, b));
                }
                HirOp::F64Cmp {
                    op: CmpOp::Lt,
                    a,
                    b,
                } => {
                    if let (&HirOp::I32ToF64(ia), &HirOp::I32ToF64(ib)) =
                        (&hir.inst(a).op, &hir.inst(b).op)
                        && child_facts.non_neg_i32.contains(&ia)
                    {
                        child_facts.proved_bounds.insert((ia, ib));
                    }
                }
                _ => {}
            }
        }
        walk_dom(hir, child, children, child_facts, replace, to_kill, op_rewrites);
    }
}

/// Effect-guided Loop-Invariant Code Motion (LICM):
/// Hoists loop-invariant guards (`GuardProtoEpoch`, `GuardInlineAsciiStr`, `GuardObjShape`,
/// `GuardPackedDoubleArr`, `GuardTypedArray`, `InlineStrLen`, `ConstF64`, `ConstI32`) out of
/// single-preheader natural loops when the loop body contains no conflicting writes and the guard
/// executes unconditionally in the loop header!
fn run_licm(hir: &mut HirFunction, idom: &[Option<usize>]) -> bool {
    let mut changed = false;
    let n = hir.blocks.len();
    for hdr in 1..n {
        // Identify natural loop backedges targeting `hdr`.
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
        // Preheader can be EITHER an unconditional `Jump -> hdr` OR a `Branch` directly into `hdr`
        // (very common in `ibex-compile` bytecode: `JLessN8 i, len -> loop_hdr` where `then_bb == hdr`!).
        let preheader_is_jump = matches!(
            hir.blocks[preheader].term,
            Terminator::Jump { target, .. } if target.0 as usize == hdr
        );
        let hdr_args: Vec<ValId> = match &hir.blocks[preheader].term {
            Terminator::Jump { target, args, .. } if target.0 as usize == hdr => args.clone(),
            Terminator::Branch {
                then_bb,
                then_args,
                else_bb,
                else_args,
                ..
            } => {
                if then_bb.0 as usize == hdr && else_bb.0 as usize != hdr {
                    then_args.clone()
                } else if else_bb.0 as usize == hdr && then_bb.0 as usize != hdr {
                    else_args.clone()
                } else {
                    continue;
                }
            }
            _ => continue,
        };

        // Collect all blocks in the natural loop.
        let mut loop_blocks = HashSet::new();
        loop_blocks.insert(hdr);
        let latch = match back_preds.as_slice() {
            &[b] if matches!(hir.blocks[b].term, Terminator::Jump { is_backedge: true, .. }) => Some(b),
            _ => None,
        };
        let mut stack = back_preds;
        while let Some(b) = stack.pop() {
            if loop_blocks.insert(b) {
                for &p in &hir.blocks[b].preds {
                    stack.push(p.0 as usize);
                }
            }
        }

        // Rewriting invariant inputs below changes uses only. Keep this
        // dense definition set through snapshot validation and hoisting.
        let mut loop_defs = vec![false; hir.val_to_inst.len()];
        for &lb in &loop_blocks {
            for &p in &hir.blocks[lb].params {
                loop_defs[p.0 as usize] = true;
            }
            for &id in &hir.blocks[lb].insts {
                let inst = &hir.insts[id.0 as usize];
                if !inst.dead {
                    loop_defs[inst.val.0 as usize] = true;
                }
            }
        }

        // Check if `hdr` has a single unconditionally-entered loop body block `tb` (`preds == [hdr]`)
        // whose params mirror `hdr.params` (e.g. `while (pos < len)` where `bb14` branches backward to
        // `bb1` with `then_args = [bb14.p0, bb14.p1, ...]`, and `bb2` jumps back to `bb14` passing
        // `[bb1.p0, bb1.p1, ...]`). Build the paired `(hdr_param -> tb_param)` map so `param_to_preheader`
        // recognizes 2-block invariant cycles `hdr.p -> tb.p -> hdr.p` as strictly loop-invariant!
        let single_body_tb: Option<(usize, Vec<ValId>)> = if let Terminator::Branch {
            then_bb,
            ref then_args,
            else_bb,
            ref else_args,
            ..
        } = hir.blocks[hdr].term
        {
            if loop_blocks.contains(&(then_bb.0 as usize))
                && !loop_blocks.contains(&(else_bb.0 as usize))
                && hir.blocks[then_bb.0 as usize].preds.len() == 1
            {
                Some((then_bb.0 as usize, then_args.clone()))
            } else if loop_blocks.contains(&(else_bb.0 as usize))
                && !loop_blocks.contains(&(then_bb.0 as usize))
                && hir.blocks[else_bb.0 as usize].preds.len() == 1
            {
                Some((else_bb.0 as usize, else_args.clone()))
            } else {
                None
            }
        } else {
            None
        };
        let mut hdr_param_tb_alias: HashMap<ValId, ValId> = HashMap::new();
        if let Some((tb, ref tb_args)) = single_body_tb {
            for (&tb_p, &tb_a) in hir.blocks[tb].params.iter().zip(tb_args.iter()) {
                hdr_param_tb_alias.insert(tb_a, tb_p);
            }
        }

        // Detect loop-invariant values even when passed through a loop-header block parameter
        // (`hdr.params[pi]` whose backedge arg equals `hdr.params[pi]` or its single-body mirror `tb.p`!).
        let mut param_to_preheader: HashMap<ValId, ValId> = HashMap::new();
        for (pi, &param_v) in hir.blocks[hdr].params.iter().enumerate() {
            let Some(&init_v) = hdr_args.get(pi) else {
                continue;
            };
            if loop_defs[init_v.0 as usize] {
                continue;
            }
            let tb_alias = hdr_param_tb_alias.get(&param_v).copied();
            // Check every backedge into `hdr`: if it passes `param_v` unchanged (or `init_v`, or `tb_alias`),
            // then `param_v` (and `tb_alias`) is strictly loop-invariant and equal to `init_v`!
            let mut unchanged = true;
            for &pred_id in &hir.blocks[hdr].preds {
                let p = pred_id.0 as usize;
                if p == preheader {
                    continue;
                }
                let check_args = |args: &[ValId]| -> bool {
                    args.get(pi)
                        .copied()
                        .is_some_and(|a| a == param_v || a == init_v || tb_alias == Some(a))
                };
                match &hir.blocks[p].term {
                    Terminator::Jump { target, args, .. } if target.0 as usize == hdr => {
                        if !check_args(args) {
                            unchanged = false;
                        }
                    }
                    Terminator::Branch {
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        ..
                    } => {
                        if then_bb.0 as usize == hdr && !check_args(then_args) {
                            unchanged = false;
                        }
                        if else_bb.0 as usize == hdr && !check_args(else_args) {
                            unchanged = false;
                        }
                    }
                    _ => unchanged = false,
                }
            }
            if unchanged {
                param_to_preheader.insert(param_v, init_v);
                if let Some(tbp) = tb_alias {
                    param_to_preheader.insert(tbp, init_v);
                }
            }
        }
        // Rewrite invariant loop-header & single-body block params directly to their preheader `init_v`!
        if !param_to_preheader.is_empty() {
            changed = true;
            let mut rep: Vec<Option<ValId>> = vec![None; hir.val_to_inst.len()];
            for (&p, &init_v) in &param_to_preheader {
                rep[p.0 as usize] = Some(init_v);
            }
            apply_replacements(hir, &rep);
        }

        // Summarize all write effects inside the loop body.
        // Note: `GetLength` on strings/arrays/TypedArrays is pure (its slow path only fires on
        // getters/proxies), and `GetByVal` on a proven-string (`str[j]`, e.g. MiniSearch `query[j]`)
        // only reads immutable string bytes / `vm->ascii_chars` and can NEVER mutate objects/globals/arrays!
        let mut str_guarded_vals: HashMap<ValId, ValId> = HashMap::new();
        for &lb in &loop_blocks {
            for &id in &hir.blocks[lb].insts {
                let inst = &hir.insts[id.0 as usize];
                if !inst.dead
                    && let HirOp::GuardInlineAsciiStr { val, .. } = inst.op
                {
                    str_guarded_vals.insert(val, inst.val);
                }
            }
        }
        // Check if `loop_has_call_or_gc` is true, and also track `loop_has_obj_write`:
        // specifically, `GetByVal` on a non-mutated loop-invariant receiver (when no `PutById`/
        // `PutByVal`/`Call` exists in the loop) CANNOT write `global_obj`/`Math` if the receiver
        // is a plain String (checked at runtime by `GuardInlineAsciiStr` or `GetLength`? Even
        // simpler: check if the ONLY `CALL_ALL` op in the loop is `GetByVal` on an entry param
        // or string — wait: `GetByVal` on a Proxy COULD run a trap! So stay 100% sound!).
        // Wait: for `Math.min` (`LoadGlobal -> GuardObjShape(894) -> LoadObjSlot(36) -> GuardObjShape(616) -> LoadObjSlot(5)`),
        // notice `v753 = LoadGlobal`, `v754..v758` in MiniSearch `bb19` are IDENTICAL to `v701..v705` in `bb16`!
        // Why didn't `walk_dom` GVN eliminate `v754..v758` using `bb16`'s `v701..v705`?!
        // BECAUSE `bb17` (preds=[bb16, bb22]) cleared `facts.obj_slots` & `facts.obj_shapes` at line 184
        // blindly even when `loop_writes` has NO `WRITE_OBJ`!
        let mut loop_has_call_or_gc = false;
        let mut loop_has_mut_arr_len = false;
        let mut loop_changes_shape = false;
        let mut loop_mutated_slots: HashSet<u16> = HashSet::new();
        let mut loop_mutated_ov_slots: HashSet<u16> = HashSet::new();
        let mut loop_arbitrary_obj_write = false;
        for &lb in &loop_blocks {
            for &id in &hir.blocks[lb].insts {
                let inst = &hir.insts[id.0 as usize];
                if inst.dead {
                    continue;
                }
                match inst.op {
                    HirOp::Call { .. }
                    | HirOp::CallProp { .. }
                    | HirOp::Construct { .. }
                    | HirOp::ArrayPush { .. }
                    | HirOp::ArrayPushRet { .. }
                    | HirOp::CallBuiltinOp { .. }
                    | HirOp::PutById { .. } => {
                        loop_has_call_or_gc = true;
                        loop_has_mut_arr_len = true;
                        loop_changes_shape = true;
                        loop_arbitrary_obj_write = true;
                    }
                    HirOp::StoreObjSlot { slot, .. } => {
                        // `StoreObjSlot` writes ONLY `slot` and NEVER transitions any object shape or array length!
                        loop_mutated_slots.insert(slot);
                    }
                    HirOp::StoreObjOverflowSlot { ov_slot, .. } => {
                        // `StoreObjOverflowSlot` writes ONLY overflow `ov_slot` and NEVER transitions any object shape!
                        loop_mutated_ov_slots.insert(ov_slot);
                    }
                    HirOp::PutByVal { .. } => {
                        // Writing arr[i] = v could extend a JS Array's length when i >= arr.length;
                        // TypedArray lengths are immutable, but be sound for generic GetLength!
                        loop_has_mut_arr_len = true;
                        loop_changes_shape = true;
                        loop_arbitrary_obj_write = true;
                    }
                    _ => {
                        if inst.op.effect().has(Effect::WRITE_OBJ) {
                            loop_changes_shape = true;
                            loop_arbitrary_obj_write = true;
                        }
                    }
                }
            }
        }
        let mut mutates_layout = false;
        let mut loop_writes = Effect::PURE;
        for &lb in &loop_blocks {
            for &id in &hir.blocks[lb].insts {
                let inst = &hir.insts[id.0 as usize];
                if !inst.dead {
                    // A `GetLength(x)` whose `x` is proven to be a 1-byte string (`GuardInlineAsciiStr`)
                    // never invokes JS getters and cannot mutate objects or globals!
                    let eff = match inst.op {
                        HirOp::GetLength { obj, .. } if str_guarded_vals.contains_key(&obj) => {
                            Effect::MAY_DEOPT
                        }
                        _ => inst.op.effect(),
                    };
                    // @ref LLP 0032.003#2.2 — an in-bounds double overwrite cannot change the layout.
                    if eff.has(Effect::WRITE_ARR) && !matches!(inst.op, HirOp::StorePackedDoubleElem { .. }) {
                        mutates_layout = true;
                    }
                    loop_writes = loop_writes.union(eff);
                }
            }
        }

        // Hoist pure or non-conflicting invariant guards from ALL loop blocks that execute
        // unconditionally (specifically `hdr` and any single-body block dominated by `hdr` that
        // is entered unconditionally when the loop iterates — e.g. `if (i < len) { body }` where
        // `body` is the ONLY loop body block!).
        let mut hoist_blocks = vec![hdr];
        if let Terminator::Branch {
            then_bb, else_bb, ..
        } = hir.blocks[hdr].term
        {
            let tb = then_bb.0 as usize;
            let eb = else_bb.0 as usize;
            if loop_blocks.contains(&tb) && !loop_blocks.contains(&eb) && hir.blocks[tb].preds.len() == 1 {
                hoist_blocks.push(tb);
            } else if loop_blocks.contains(&eb) && !loop_blocks.contains(&tb) && hir.blocks[eb].preds.len() == 1 {
                hoist_blocks.push(eb);
            }
        }
        let preheader_deopt: Option<u32> = if !preheader_is_jump {
            // @ref LLP 0032.003#2.2 — a conditional entry can still skip the
            // loop. Replay from a preheader snapshot only if the entire suffix
            // is repeatable, including the first operation using that snapshot.
            // A constructor's own snapshot would execute the constructor twice.
            let live = || {
                hir.blocks[preheader]
                    .insts
                    .iter()
                    .map(|id| &hir.insts[id.0 as usize])
                    .filter(|i| !i.dead)
            };
            live().rev().find_map(|i| crate::rules::inst_deopt_id(&i.op)).filter(|&did| {
                live().skip_while(|i| crate::rules::inst_deopt_id(&i.op) != Some(did))
                    .all(|i| i.op.effect().is_pure_for_gvn())
            })
        } else {
            // An unconditional entry can replay the header after remapping its parameters.
            let hdr_pc = hir.blocks[hdr].bc_pc;
            let hdr_deopt_id = hir.blocks[hdr]
                .insts
                .iter()
                .filter_map(|&id| crate::rules::inst_deopt_id(&hir.insts[id.0 as usize].op))
                .find(|&did| hir.deopts[did as usize].bc_pc == hdr_pc)
                .or_else(|| {
                    // @ref LLP 0032.003#2.2 — jumps have a full live-in map on
                    // the fuel check. Invariant register arguments may already have
                    // been removed, so the remaining block parameters alone cannot
                    // reconstruct the frame. Conditional backedges retain every input.
                    let regs = hir.block_param_bc_regs.get(hdr)?;
                    let mut reg_map: Vec<_> = regs.iter().copied().zip(hdr_args.iter().copied()).collect();
                    for &back in &hir.blocks[hdr].preds {
                        let b = &hir.blocks[back.0 as usize];
                        if !matches!(b.term, Terminator::Jump { is_backedge: true, .. }) {
                            continue;
                        }
                        let snapshot = b.insts.iter().rev().find_map(|id| {
                            match hir.insts[id.0 as usize].op {
                                HirOp::FuelCheck { target_pc, deopt } if target_pc == hdr_pc => Some(deopt),
                                _ => None,
                            }
                        })?;
                        for &(r, v) in &hir.deopts[snapshot as usize].reg_map {
                            if !regs.contains(&r) {
                                if loop_defs[v.0 as usize] || hir.inst(v).dead {
                                    return None;
                                }
                                reg_map.push((r, v));
                            }
                        }
                        break;
                    }
                    if reg_map.is_empty() { return None; }
                    Some(hir.add_deopt(crate::hir::DeoptState { bc_pc: hdr_pc, reg_map }))
                });
            hdr_deopt_id.and_then(|did| {
                let mut d = hir.deopts[did as usize].clone();
                let params = &hir.blocks[hdr].params;
                for &mut (_, ref mut v) in &mut d.reg_map {
                    if let Some(pi) = params.iter().position(|&p| p == *v)
                        && let Some(&arg) = hdr_args.get(pi)
                    {
                        *v = arg;
                    }
                }
                if d.reg_map.iter().all(|&(_, v)| !loop_defs[v.0 as usize]) {
                    Some(hir.add_deopt(d))
                } else {
                    None
                }
            })
        };

        // @ref LLP 0032.003#2.2 — at a join after conditional arithmetic,
        // speculate only invariant packed guards that replay from the header.
        let extra = latch.filter(|b| preheader_is_jump && preheader_deopt.is_some()
            && !hoist_blocks.contains(b) && !mutates_layout && !loop_has_call_or_gc
            && !loop_writes.has(Effect::MAY_GC.union(Effect::WRITE_OBJ))
            && std::env::var_os("IBEX_JIT_NO_LATCH_STORAGE").is_none());
        hoist_blocks.extend(extra);
        let mut hoisted = Vec::new();
        for &hb in &hoist_blocks {
            let allow_deopt_hoist = preheader_deopt.is_some();
            let mut hb_hoisted = Vec::new();
            for &id in &hir.blocks[hb].insts {
                let inst = &hir.insts[id.0 as usize];
                if inst.dead {
                    continue;
                }
                if Some(hb) == extra && !matches!(inst.op, HirOp::GuardPackedDoubleArr { .. }) {
                    continue;
                }
                let can_hoist = match inst.op {
                    HirOp::ConstF64(_)
                    | HirOp::ConstI32(_)
                    | HirOp::ConstTagged(_)
                    | HirOp::LoadGlobal
                    | HirOp::LoadThis
                    | HirOp::GetUpval(_)
                    | HirOp::InlineStrLen(_) => true,
                    // @ref LLP 0032.003#2.2 — the loop always reads this capture on entry.
                    HirOp::LoadCell(cell) => {
                        hb == hdr && preheader_is_jump
                            && matches!(hir.inst(cell).op, HirOp::GetUpval(_))
                            && !loop_writes.has(Effect::WRITE_UPVAL.union(Effect::MAY_GC))
                            && std::env::var_os("IBEX_JIT_NO_CELL_HOIST").is_none()
                    }
                    HirOp::LoadStr(_) => allow_deopt_hoist,
                    HirOp::GuardProtoEpoch { .. } | HirOp::LoadProtoMethodUpval { .. } => {
                        allow_deopt_hoist && !loop_writes.has(Effect::WRITE_GLOBAL)
                    }
                    HirOp::GuardInlineAsciiStr { .. }
                    | HirOp::GuardNum { .. }
                    | HirOp::GuardIndex { .. }
                    | HirOp::GuardNativeFn { .. } => allow_deopt_hoist,
                    HirOp::GuardObjShape { .. } => {
                        allow_deopt_hoist && !loop_changes_shape
                    }
                    HirOp::LoadObjOverflowSlot { ov_slot, .. } => {
                        allow_deopt_hoist
                            && !loop_arbitrary_obj_write
                            && !loop_mutated_ov_slots.contains(&ov_slot)
                    }
                    HirOp::LoadObjSlot { slot, .. } => {
                        !loop_arbitrary_obj_write && !loop_mutated_slots.contains(&slot)
                    }
                    HirOp::LoadObjSlotF64 { slot, .. } => {
                        allow_deopt_hoist && !loop_arbitrary_obj_write && !loop_mutated_slots.contains(&slot)
                    }
                    HirOp::LoadObjSlotPoly { slots, .. } => {
                        allow_deopt_hoist
                            && !loop_changes_shape
                            && !loop_arbitrary_obj_write
                            && slots.entries().iter().all(|(_, slot)| !loop_mutated_slots.contains(slot))
                    }
                    HirOp::GetLength { obj, .. } => {
                        // NEVER hoist `GetLength` on an unguarded arbitrary object (it may invoke a
                        // user `get length()` getter with observable side effects & call-entry fuel!).
                        // Only hoist when `obj` is provably a String, TypedArray, or PackedDouble Array!
                        let known_builtin_len = str_guarded_vals.contains_key(&obj)
                            || matches!(
                                hir.inst(obj).op,
                                HirOp::GuardInlineAsciiStr { .. }
                                    | HirOp::GuardTypedArray { .. }
                                    | HirOp::GuardPackedDoubleArr { .. }
                                    | HirOp::GuardPackedValuesArr { .. }
                                    | HirOp::AllocArr { .. }
                                    | HirOp::AllocArrBuf { .. }
                            );
                        allow_deopt_hoist
                            && known_builtin_len
                            && (str_guarded_vals.contains_key(&obj)
                                || (!loop_has_call_or_gc && !loop_has_mut_arr_len))
                    }
                    HirOp::GuardPackedDoubleArr { .. } | HirOp::GuardPackedValuesArr { .. } => {
                        allow_deopt_hoist && !mutates_layout && !loop_has_call_or_gc
                    }
                    HirOp::GuardTypedArray { .. } | HirOp::LoadTaDataPtr { .. } => {
                        allow_deopt_hoist && !loop_writes.has(Effect::MAY_GC) && !loop_has_call_or_gc
                    }
                    HirOp::ArrOrTaLen(_) => !loop_writes.has(Effect::MAY_GC) && !loop_has_mut_arr_len,
                    _ => false,
                };
                if !can_hoist {
                    continue;
                }
                let mut invariant = true;
                inst.op.for_each_use(|u| {
                    if loop_defs[u.0 as usize] {
                        invariant = false;
                    }
                });
                if invariant {
                    hb_hoisted.push(id);
                    loop_defs[inst.val.0 as usize] = false;
                }
            }
            if !hb_hoisted.is_empty() {
                // Rewrite `deopt` ID on ANY hoisted guard (from `hdr` OR `tb`) to `preheader_deopt`
                // so deopt from `preheader` never references loop-header block params (`v` defined in `hdr`)!
                if let Some(pdid) = preheader_deopt {
                    for &id in &hb_hoisted {
                        rewrite_op_deopt(&mut hir.insts[id.0 as usize].op, pdid);
                    }
                }
                let set: HashSet<InstId> = hb_hoisted.iter().copied().collect();
                hir.blocks[hb].insts.retain(|id| !set.contains(id));
                hoisted.extend(hb_hoisted);
            }
        }
        if !hoisted.is_empty() {
            changed = true;
            hir.blocks[preheader].insts.extend(hoisted);
        }
        // @ref LLP 0032.003#2.2 — no collection or layout change while a backing is live.
        if (cfg!(target_arch = "x86_64") || crate::arch::aarch64::packed_doubles())
            && preheader_is_jump && let Some(deopt) = preheader_deopt
            && !mutates_layout && !loop_has_call_or_gc
            && !loop_writes.has(Effect::MAY_GC.union(Effect::WRITE_OBJ))
        {
            crate::slots::bind_double_storage(hir, preheader, deopt, &loop_blocks, &loop_defs);
        }
    }
    changed
}

fn rewrite_op_deopt(op: &mut HirOp, new_deopt: u32) {
    match op {
        HirOp::GuardProtoEpoch { deopt, .. }
        | HirOp::GuardInlineAsciiStr { deopt, .. }
        | HirOp::GuardNum { deopt, .. }
        | HirOp::GuardIndex { deopt, .. }
        | HirOp::GuardNativeFn { deopt, .. }
        | HirOp::GuardObjShape { deopt, .. }
        | HirOp::LoadObjSlotF64 { deopt, .. }
        | HirOp::LoadObjOverflowSlot { deopt, .. }
        | HirOp::LoadObjSlotPoly { deopt, .. }
        | HirOp::LoadProtoMethodUpval { deopt, .. }
        | HirOp::GetLength { deopt, .. }
        | HirOp::GuardPackedDoubleArr { deopt, .. }
        | HirOp::GuardPackedValuesArr { deopt, .. }
        | HirOp::GuardTypedArray { deopt, .. }
        | HirOp::LoadTaDataPtr { deopt, .. }
        | HirOp::StoreTaElemFast { deopt, .. } => *deopt = new_deopt,
        _ => {}
    }
}

pub(crate) fn dominates(idom: &[Option<usize>], a: usize, mut b: usize) -> bool {
    loop {
        if b == a {
            return true;
        }
        match idom[b] {
            Some(p) if p != b => b = p,
            _ => return false,
        }
    }
}

#[test]
fn dependent_guards_share_a_slot_until_a_write() {
    use crate::hir::{DeoptState, ValueType};
    let mut h = HirFunction::new(0, 2, 0);
    let b = h.new_block(0);
    let recv = h.emit(b, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
    let val = h.emit(b, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(1));
    let deopt = h.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, recv), (1, val)] });
    let check = |h: &mut HirFunction| {
        let obj = h.emit(b, 0, ValueType::TAGGED_OBJECT, HirOp::GuardObjShape {
            val: recv, shape_id: 1, min_inline_cap: 1, deopt,
        });
        let value = h.emit(b, 0, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj, slot: 0 });
        let guard = h.emit(b, 0, ValueType::VOID, HirOp::GuardNativeFn {
            val: value, builtin_id: ibex_vm::builtin_ids::BuiltinId::MathMin as u32, deopt,
        });
        (obj, guard)
    };
    let (obj, first) = check(&mut h);
    let (_, duplicate) = check(&mut h);
    h.emit(b, 0, ValueType::VOID, HirOp::StoreObjSlot { obj, slot: 0, val, deopt });
    let (_, after_write) = check(&mut h);
    h.blocks[0].term = Terminator::Return(val);
    run_gvn_and_bce_only(&mut h);
    assert!(!h.inst(first).dead);
    assert!(h.inst(duplicate).dead);
    assert!(!h.inst(after_write).dead);
}

#[test]
fn repeated_numeric_guards_reuse_the_dominating_load_only_until_a_store() {
    use crate::hir::{DeoptState, ValueType};
    let mut h = HirFunction::new(0, 2, 0);
    let b = h.new_block(0);
    let obj = h.emit(b, 0, ValueType::TAGGED_OBJECT, HirOp::EntryReg(0));
    let val = h.emit(b, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(1));
    let deopt = h.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, obj), (1, val)] });
    let check = |h: &mut HirFunction| {
        let v = h.emit(b, 0, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj, slot: 0 });
        h.emit(b, 0, ValueType::UNBOXED_F64, HirOp::GuardNum { val: v, deopt })
    };
    let first = check(&mut h);
    let repeat = check(&mut h);
    h.emit(b, 0, ValueType::VOID, HirOp::StoreObjSlot { obj, slot: 0, val, deopt });
    let after_write = check(&mut h);
    h.blocks[0].term = Terminator::Return(val);
    run_gvn_and_bce_only(&mut h);
    assert!(!h.inst(first).dead && h.inst(repeat).dead && !h.inst(after_write).dead);
}

#[test]
fn captured_loop_limit_moves_only_across_stable_iterations() {
    use crate::hir::{DeoptState, ValueType};
    for effect in 0..4 {
        let mut h = HirFunction::new(0, 1, 0);
        let pre = h.new_block(0);
        let header = h.new_block(1);
        let body = h.new_block(2);
        let exit = h.new_block(3);
        let cell = h.emit(pre, 0, ValueType::ANY_TAGGED, HirOp::GetUpval(0));
        let deopt = h.add_deopt(DeoptState { bc_pc: 1, reg_map: vec![(0, cell)] });
        let value = h.emit(header, 1, ValueType::ANY_TAGGED, HirOp::LoadCell(cell));
        let n = h.emit(header, 1, ValueType::UNBOXED_F64, HirOp::GuardNum { val: value, deopt });
        let zero = h.emit(pre, 0, ValueType::UNBOXED_F64, HirOp::ConstF64(0));
        let cond = h.emit(header, 1, ValueType::UNBOXED_BOOL, HirOp::F64Cmp { op: CmpOp::Lt, a: zero, b: n });
        h.blocks[1].term = Terminator::Branch {
            cond, then_bb: body, then_args: vec![], else_bb: exit, else_args: vec![],
            then_backedge: false, else_backedge: false,
        };
        h.blocks[0].term = Terminator::Jump { target: header, args: vec![], is_backedge: false };
        h.blocks[2].term = Terminator::Jump { target: header, args: vec![], is_backedge: true };
        h.blocks[3].term = Terminator::Return(value);
        match effect {
            0 => {}
            1 => { h.emit(body, 2, ValueType::VOID, HirOp::StoreCell { cell, val: value, deopt }); }
            2 => { h.emit(body, 2, ValueType::ANY_TAGGED, HirOp::GetLength { obj: value, deopt }); }
            _ => { h.emit(body, 2, ValueType::ANY_TAGGED, HirOp::AllocCell { val: value, deopt }); }
        }
        h.recompute_preds();
        let (idom, _) = compute_dom_tree(&h);
        run_licm(&mut h, &idom);
        for v in [value, n] {
            assert!(h.blocks[usize::from(effect != 0)].insts.contains(&h.val_to_inst[v.0 as usize]));
        }
    }
}

#[test]
fn reuse_instance_constructor_only_on_the_read_only_continuation() {
    use crate::hir::{DeoptState, ValueType};
    let arm = cfg!(all(feature = "jit", target_os = "macos", target_arch = "aarch64"));
    for (inline_regs, getter) in [(0, false), (1, false), (0, true)] {
        let mut h = HirFunction::new(0, 1, 0);
        let b = h.new_block(0);
        let lhs = h.emit(b, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
        let deopt = h.add_deopt(DeoptState::default());
        let read = |h: &mut HirFunction| {
            let val = h.emit(b, 0, ValueType::TAGGED_OBJECT, HirOp::LoadGlobal);
            let obj = h.emit(b, 0, ValueType::TAGGED_OBJECT, HirOp::GuardObjShape {
                val, shape_id: 1, min_inline_cap: 0, deopt,
            });
            h.emit(b, 0, ValueType::ANY_TAGGED, HirOp::LoadObjOverflowSlot { obj, ov_slot: 0, deopt })
        };
        let rhs = read(&mut h);
        let test = h.emit(b, 0, ValueType::UNBOXED_BOOL, HirOp::TaggedInstanceOf {
            lhs, rhs, inline_regs, deopt,
        });
        if getter {
            h.emit(b, 1, ValueType::ANY_TAGGED, HirOp::GetLength { obj: lhs, deopt });
        }
        let second = read(&mut h);
        h.blocks[0].term = Terminator::Return(second);
        run_gvn_and_bce_only(&mut h);
        assert!(h.inst(test).op.effect().has(Effect::MAY_GC));
        assert!(!h.inst(test).dead && !h.inst(rhs).dead);
        assert_eq!(h.inst(second).dead, arm && inline_regs == 0 && !getter);
    }
}

#[test]
fn reuse_global_fields_only_across_read_only_branches() {
    use crate::hir::{DeoptState, ValueType};
    for case in 0..20 {
        let overflow = case >= 10;
        let short = case % 10 >= 5;
        let effect = case % 5;
        let mut h = HirFunction::new(0, 1, 0);
        let fork = h.new_block(0);
        let left = h.new_block(1);
        let right = h.new_block(2);
        let join = h.new_block(3);
        let deopt = h.add_deopt(DeoptState::default());
        let read = |h: &mut HirFunction, block| {
            let g = h.emit(block, 0, ValueType::TAGGED_OBJECT, HirOp::LoadGlobal);
            let obj = h.emit(block, 0, ValueType::TAGGED_OBJECT, HirOp::GuardObjShape {
                val: g, shape_id: 1, min_inline_cap: 1, deopt,
            });
            let load = if overflow {
                HirOp::LoadObjOverflowSlot { obj, ov_slot: 0, deopt }
            } else {
                HirOp::LoadObjSlot { obj, slot: 0 }
            };
            let value = h.emit(block, 0, ValueType::ANY_TAGGED, load);
            (obj, value)
        };
        let (obj, val) = read(&mut h, fork);
        let n = h.emit(fork, 0, ValueType::UNBOXED_F64, HirOp::GuardNum { val, deopt });
        let zero = h.emit(fork, 0, ValueType::UNBOXED_F64, HirOp::ConstF64(0));
        let cond = h.emit(fork, 0, ValueType::UNBOXED_BOOL, HirOp::F64Cmp { op: CmpOp::Lt, a: zero, b: n });
        h.blocks[0].term = Terminator::Branch {
            cond, then_bb: left, then_args: vec![], else_bb: if short { join } else { right }, else_args: vec![],
            then_backedge: false, else_backedge: false,
        };
        let affected = if short { left } else { right };
        for arm in [left, right].into_iter().take(if short { 1 } else { 2 }) {
            h.blocks[arm.0 as usize].term = Terminator::Jump {
                target: join, args: vec![], is_backedge: effect == 4 && arm == affected,
            };
        }
        match effect {
            1 => {
                let store = if overflow {
                    HirOp::StoreObjOverflowSlot { obj, ov_slot: 0, val, deopt }
                } else {
                    HirOp::StoreObjSlot { obj, slot: 0, val, deopt }
                };
                h.emit(left, 1, ValueType::VOID, store);
            }
            2 => { h.emit(affected, 2, ValueType::ANY_TAGGED, HirOp::GetLength { obj: val, deopt }); }
            3 => { h.emit(affected, 2, ValueType::ANY_TAGGED, HirOp::AllocCell { val, deopt }); }
            _ => {}
        }
        let (_, second) = read(&mut h, join);
        h.blocks[3].term = Terminator::Return(second);
        run_gvn_and_bce_only(&mut h);
        assert_eq!(h.inst(second).dead, effect == 0);
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn packed_guards_after_a_join_replay_empty_loops_and_accessors() {
    let src = r#"
        function clamp(src,out,n,bound) {
            for(let i=0;i<=n-1;i++) {
                let j=i;
                if(j>bound) j=bound;
                else if(j<1) j=1;
                out[i]=src[j];
            }
        }
        let a=[1.25,2.25,3.75,4.5,5.25], b=a.slice();
        for(let r=0;r<32;r++) clamp(a,b,5,3);
        let total=b[0]+b[3]+b[4];
        clamp(a,a,5,3);
        clamp(null,null,0,3);
        let hits=0;
        Object.defineProperty(a,1,{get(){ hits++; return 7.25; }});
        clamp(a,b,5,3);
        globalThis.result=total+b[0]+b[1]+hits*100;
    "#;
    crate::slots::check_storage_case(src, 225.75, |h| {
        h.insts.iter().filter(|i| !i.dead && matches!(i.op, HirOp::GuardDoubleStorage { .. })).count() == 2
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn guarded_reads_stop_at_aliasing_stores_and_replay_getters() {
    let src = r#"
        function read(a, b) {
            let total = 0;
            for (let i = 0; i < 40; ++i) {
                const o = i % 2 ? a : b;
                const x = o.x ? o.x : 0;
                const alias = i % 2 ? a : b;
                alias.x = 7;
                total += x + o.x;
            }
            return total;
        }
        let total = 0, hits = 0;
        for (let j = 0; j < 20; ++j) total += read({x:1}, {padding: 0, x:2});
        const g = {get x() { return ++hits; }, set x(v) {}};
        globalThis.result = total + read(g, g) + hits * 100;
    "#;
    crate::slots::check_storage_case(src, 27860.0, |h| {
        if std::env::var_os("IBEX_JIT_NO_POLY_LOAD_GVN").is_some() { h.poly_atoms.is_empty() }
        else { h.poly_atoms.len() == 3 && h.poly_atoms.keys().filter(|&&v| h.inst(v).dead).count() == 1 }
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn conditional_loop_miss_does_not_repeat_the_constructor() {
    let source = r#"
        let calls=0;
        function First(){++calls;this.value=0}
        function Other(){++calls;this.extra=1;this.value=77}
        function read(C){
            let out=new C(), sum=0;
            for(let i=0;i<2;++i) sum+=out.value*i;
            return sum;
        }
        for(let i=0;i<28;++i) read(First);
        globalThis.result=read(Other)+100*calls;
    "#;
    crate::slots::check_storage_case(source, 2977., |h| {
        h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::Construct { .. }))
            && h.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::GuardObjShape { .. }))
    });
}
