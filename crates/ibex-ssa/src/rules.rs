//! Declarative algebraic, NaN-box cancellation, constant-folding, and `i32` narrowing rules
//! (`LLP 0029` §4/§5 — every rule below corresponds 1-to-1 with a theorem in
//! `formal/IbexFormal/JitOpt.lean` and an SMT-LIB2 obligation in `formal/z3/jit_rules.smt2`).
//!
//! @ref LLP 0029#5-verification-along-the-way-honest-tcb--continuous-formalsymbolic-checks — declarative rewrite rules

use crate::prove::schedule::{self, Cleanup, Dominators};
use crate::hir::{BlockId, HirFunction, HirOp, IntBinOp, NumBinOp, Repr, Terminator, ValId, ValueType};

/// Visit dominators first, including definitions in later-numbered blocks. This
/// resolves most chains before the shared rewrite in `apply_replacements`.
/// @ref LLP 0032.001#21-linear-time-compiler-passes-lirrs-rulesrs-librs-x86_64rs--benefits-both-arm-a--arm-b — batch SSA substitutions
fn simplify_single_pred_params(hir: &mut HirFunction, children: &[Vec<usize>]) -> bool {
    let mut replace = vec![None; hir.val_to_inst.len()];
    let mut changed = false;
    let mut pending = children[0].clone();
    while let Some(bi) = pending.pop() {
        pending.extend_from_slice(&children[bi]);
        let (before, rest) = hir.blocks.split_at_mut(bi);
        let b = &mut rest[0];
        let &[pred] = b.preds.as_slice() else { continue };
        // Backward edges need the target parameters for fuel pause materialization.
        if b.params.is_empty() || pred.0 as usize >= bi {
            continue;
        }
        let args = match &mut before[pred.0 as usize].term {
            Terminator::Jump { args, .. } => args,
            // A branch can pass two different argument lists from the same predecessor.
            Terminator::Branch { then_bb, else_bb, then_args, else_args, .. }
                if then_bb != else_bb =>
            {
                if *then_bb == b.id { then_args } else { else_args }
            }
            _ => continue,
        };
        for (&pv, &av) in b.params.iter().zip(args.iter()) {
            replace[pv.0 as usize] = Some(replace[av.0 as usize].unwrap_or(av));
            hir.insts[hir.val_to_inst[pv.0 as usize].0 as usize].dead = true;
        }
        b.params.clear();
        b.param_types.clear();
        if let Some(regs) = hir.block_param_bc_regs.get_mut(bi) {
            regs.clear();
        }
        args.clear();
        changed = true;
    }
    if changed {
        apply_replacements(hir, &replace);
    }
    changed
}

/// Predecessors are unique by block, but each arm contributes its own phi inputs.
pub(crate) fn incoming_args(hir: &HirFunction, target: BlockId) -> impl Iterator<Item = &[ValId]> {
    hir.blocks[target.0 as usize].preds.iter().flat_map(move |pred| {
        match &hir.blocks[pred.0 as usize].term {
            Terminator::Jump { args, .. } => [Some(args.as_slice()), None],
            Terminator::Branch { then_bb, then_args, else_bb, else_args, .. } => [
                (*then_bb == target).then_some(then_args.as_slice()),
                (*else_bb == target).then_some(else_args.as_slice()),
            ],
            _ => unreachable!(),
        }.into_iter().flatten()
    })
}

fn definition_blocks(hir: &HirFunction) -> Vec<Option<usize>> {
    let nvals = hir.val_to_inst.len();
    // Map each ValId -> defining block index.
    let mut def_bb: Vec<Option<usize>> = vec![None; nvals];
    for (bi, b) in hir.blocks.iter().enumerate() {
        for &p in &b.params {
            def_bb[p.0 as usize] = Some(bi);
        }
        for &iid in &b.insts {
            let inst = &hir.insts[iid.0 as usize];
            if !inst.dead {
                def_bb[inst.val.0 as usize] = Some(bi);
            }
        }
    }
    def_bb
}

// Eliminate ANY `BlockParam` across ANY merge block (not just single-predecessor!) whose incoming
// arguments on all predecessor edges are identical to a single dominating value `v` (ignoring
// self-references `arg == param_v` on loop backedges!).
//
// This is the classic Braun-et-al. trivial-phi elimination: collapses invariant pass-through phis
// across nested `if/else` diamonds inside loops (e.g. Delaunator `_step` and `_legalize`, where
// `triangles`, `halfedges`, `points`, `pow` previously copied through 14 block params per merge,
// preventing LICM & `promote_gc_free_ta_loops` from seeing they were loop-invariant!).
fn simplify_trivial_block_params(hir: &mut HirFunction, idom: &[Option<usize>], lazy: bool, cycles: bool) -> bool {
    let nvals = hir.val_to_inst.len();
    // Most later passes have no identical incoming arguments. Wait for a
    // candidate before indexing the live definitions in every block.
    let mut defs = (!lazy).then(|| definition_blocks(hir));
    let mut changed = false;
    // Branch backedges materialize the target's bytecode registers on a fuel pause.
    let mut is_branch_backedge_target = vec![false; hir.blocks.len()];
    for b in &hir.blocks {
        if let Terminator::Branch {
            then_bb,
            else_bb,
            then_backedge,
            else_backedge,
            ..
        } = b.term
        {
            if then_backedge {
                is_branch_backedge_target[then_bb.0 as usize] = true;
            }
            if else_backedge {
                is_branch_backedge_target[else_bb.0 as usize] = true;
            }
        }
    }
    let mut replace = vec![None; nvals];
    for (bi, b) in hir.blocks.iter().enumerate().skip(1) {
        if b.params.is_empty() || idom[bi].is_none() || is_branch_backedge_target[bi] {
            continue;
        }
        for (pi, &pv) in b.params.iter().enumerate() {
            // Earlier merges may already have collapsed. Read their canonical inputs
            // now so a whole chain of diamonds needs only one global rewrite.
            let mut args = incoming_args(hir, b.id)
                .map(|args| replace[args[pi].0 as usize].unwrap_or(args[pi]))
                .filter(|&v| v != pv);
            if let Some(u) = args.next()
                && args.all(|v| v == u)
                && let Some(db) = defs.get_or_insert_with(|| definition_blocks(hir))[u.0 as usize]
                && db < bi
                && crate::prove::dominates(idom, db, bi)
            {
                replace[pv.0 as usize] = Some(u);
                changed = true;
            }
        }
    }
    if cycles && hir.blocks.iter().any(|b| {
        let Terminator::Jump { target, args, is_backedge: true } = &b.term else { return false };
        args.iter().zip(&hir.blocks[target.0 as usize].params).any(|(&arg, &p)| {
            arg != p && matches!(hir.inst(arg).op, HirOp::BlockParam { .. })
        })
    }) {
        let defs = defs.get_or_insert_with(|| definition_blocks(hir));
        changed |= crate::rules_phi::fold_cycles(hir, idom, &is_branch_backedge_target, defs, &mut replace);
    }
    if changed {
        apply_replacements(hir, &replace);
    }
    changed
}

/// Apply declarative SSA rewrite rules until fixpoint (bounded at 6 iterations).
///
/// Proved sound in `formal/IbexFormal/JitOpt.lean` & `formal/z3/jit_rules.smt2`:
/// 1. `GuardNum(BoxF64(x)) -> x` (IEEE-754 canonical NaN / `-0.0` preserving: `BoxF64` produces `< FIRST_TAG_BITS`)
/// 2. `F64ToI32(I32ToF64(x)) -> x` (every `i32` embeds losslessly in `f64` and round-trips through `ToInt32`)
/// 3. `I32Bin(BitOr, x, ConstI32(0)) -> x` (`x | 0 == x` on `i32`)
/// 4. `I32Bin(BitXor, x, ConstI32(0)) -> x` (`x ^ 0 == x` on `i32`)
/// 5. `I32Bin(BitAnd, x, ConstI32(-1)) -> x` (`x & -1 == x` on `i32`)
/// 6. `I32Bin(Add, x, ConstI32(0)) -> x` (`x + 0 == x` on `i32`)
/// 7. `I32Bin(Mul, x, ConstI32(1)) -> x` (`Math.imul(x, 1) == x` on `i32`)
/// 8. `I32Bin(Mul, _, ConstI32(0)) -> ConstI32(0)` (`Math.imul(x, 0) == 0` on `i32`)
/// 9. `I32Bin(op, ConstI32(a), ConstI32(b)) -> ConstI32(eval_i32(op, a, b))`
/// 10. `F64Bin(op, ConstF64(a), ConstF64(b)) -> ConstF64(eval_f64(op, a, b))`
/// 11. `F64ToI32(ConstF64(a)) -> ConstI32(js_to_i32_const(a))`
///     `GuardIndex` also folds on an exact i32 round trip, including -0 as index 0.
/// 12. `I32ToF64(ConstI32(a)) -> ConstF64((a as f64).to_bits())`
/// 13. `F64Neg(F64Neg(x)) -> x` (IEEE-754 bit-exact involution, including `-0.0` and NaN)
/// 14. `ToTruthy(BoxBool(b)) -> b` (`ETAG_BOOL | b` truthiness equals `b`)
/// 15. Cross-block phi unboxing: if all incoming arguments to a `BlockParam` are `BoxF64(v_k)` (or `BoxF64`/`BlockParam` self-loop),
///     promote the `BlockParam` directly to `Repr::F64` (eliminating per-iteration box/unbox across loops!).
pub fn run_rules(hir: &mut HirFunction) {
    // Rewrites change arguments and instructions, never control-flow edges.
    hir.recompute_preds();
    let has_params = hir.blocks.iter().skip(1).any(|b| !b.params.is_empty());
    let dom = has_params.then(|| crate::prove::compute_dom_tree(hir));
    run_with_dominators(hir, dom.as_ref(), &mut Cleanup::new(schedule::enabled()));
}

// @ref LLP 0032.001#2.1 — the rule set preserves all control-flow edges.
pub(crate) fn run_with_dominators(
    hir: &mut HirFunction,
    dom: Option<&Dominators>,
    sweep: &mut Cleanup,
) {
    let single = dom.is_some_and(|(_, children)| simplify_single_pred_params(hir, children));
    for pass in 0..6 {
        let mut changed = pass == 0 && single;
        if let Some((idom, _)) = dom {
            changed |= simplify_trivial_block_params(hir, idom, sweep.reuse(), pass == 0);
            // Only tagged parameters are candidates for numeric or boolean promotion.
            if !sweep.reuse() || hir.blocks.iter().skip(1)
                .any(|b| b.param_types.iter().any(|ty| ty.repr == Repr::Tagged))
            {
                changed |= unbox_block_params(hir, Repr::F64);
                if pass == 0 {
                    changed |= unbox_block_params(hir, Repr::Bool);
                }
            }
            changed |= unbox_i32_block_params(hir);
        }
        let mut replace: Vec<Option<ValId>> = vec![None; hir.val_to_inst.len()];

        for idx in 0..hir.insts.len() {
            if hir.insts[idx].dead {
                continue;
            }
            let val = hir.insts[idx].val;
            // Bind just the Copy operands each rule uses. Cloning the
            // operation allocates argument vectors even for unmatched calls.
            match hir.insts[idx].op {
                HirOp::TaggedAdd { a, b, deopt, can_speculate: true } => {
                    // When BOTH operands are `BoxF64(fa)` / `BoxF64(fb)`, `TaggedAdd` is provably
                    // pure IEEE-754 f64 addition (`BoxF64(F64Bin(Add, fa, fb))`) — zero GC, zero
                    // slow path, unlocks loop-accumulator unboxing & LICM!
                    if let (&HirOp::BoxF64(fa), &HirOp::BoxF64(fb)) =
                        (&hir.inst(a).op, &hir.inst(b).op)
                    {
                        let bc_pc = hir.insts[idx].bc_pc;
                        let sum_id = crate::hir::InstId(hir.insts.len() as u32);
                        let sum_v = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(sum_id);
                        hir.insts.push(crate::hir::HirInst {
                            id: sum_id,
                            val: sum_v,
                            ty: ValueType::UNBOXED_F64,
                            op: HirOp::F64Bin { op: NumBinOp::Add, a: fa, b: fb },
                            bc_pc,
                            dead: false,
                        });
                        let target_iid = crate::hir::InstId(idx as u32);
                        for bl in &mut hir.blocks {
                            if let Some(pos) = bl.insts.iter().position(|&id| id == target_iid) {
                                bl.insts.insert(pos, sum_id);
                                break;
                            }
                        }
                        hir.insts[idx].op = HirOp::BoxF64(sum_v);
                        hir.insts[idx].ty = ValueType::TAGGED_NUMBER;
                        changed = true;
                    } else if let HirOp::BoxF64(fb) = hir.inst(b).op
                        && !hir.val_ty(a).is_known_string()
                    {
                        // One operand is ALREADY a known `BoxF64(fb)` (e.g. `s += c.step()` after
                        // inlining `c.step()` which returns `BoxF64(...)`!): speculate numeric `a`
                        // via `GuardNum(a) + F64Bin(Add)` so `s` unboxes across the entire loop!
                        let bc_pc = hir.insts[idx].bc_pc;
                        let ga_id = crate::hir::InstId(hir.insts.len() as u32);
                        let ga_v = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(ga_id);
                        hir.insts.push(crate::hir::HirInst {
                            id: ga_id,
                            val: ga_v,
                            ty: ValueType::UNBOXED_F64,
                            op: HirOp::GuardNum { val: a, deopt },
                            bc_pc,
                            dead: false,
                        });
                        let sum_id = crate::hir::InstId(hir.insts.len() as u32);
                        let sum_v = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(sum_id);
                        hir.insts.push(crate::hir::HirInst {
                            id: sum_id,
                            val: sum_v,
                            ty: ValueType::UNBOXED_F64,
                            op: HirOp::F64Bin { op: NumBinOp::Add, a: ga_v, b: fb },
                            bc_pc,
                            dead: false,
                        });
                        let target_iid = crate::hir::InstId(idx as u32);
                        for bl in &mut hir.blocks {
                            if let Some(pos) = bl.insts.iter().position(|&id| id == target_iid) {
                                bl.insts.insert(pos, sum_id);
                                bl.insts.insert(pos, ga_id);
                                break;
                            }
                        }
                        hir.insts[idx].op = HirOp::BoxF64(sum_v);
                        hir.insts[idx].ty = ValueType::TAGGED_NUMBER;
                        changed = true;
                    } else if let HirOp::BlockParam { block: pbb, idx: ppi } = hir.inst(b).op
                        && hir.blocks[pbb.0 as usize].preds.len() == 1
                        && !hir.val_ty(a).is_known_string()
                    {
                        // Also catch single-predecessor `post_bb` return param (`bb9 params=[(57)]`
                        // fed by `bb10: Jump bb9 [BoxF64(v65)]`!) so `s += c.inc(1)` unboxes!
                        let pred = hir.blocks[pbb.0 as usize].preds[0].0 as usize;
                        let incoming = match &hir.blocks[pred].term {
                            Terminator::Jump { target, args, .. } if *target == pbb => {
                                args.get(ppi as usize).copied()
                            }
                            Terminator::Branch { then_bb, then_args, else_bb, else_args, .. } => {
                                if *then_bb == pbb && *else_bb != pbb {
                                    then_args.get(ppi as usize).copied()
                                } else if *else_bb == pbb && *then_bb != pbb {
                                    else_args.get(ppi as usize).copied()
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(inc_v) = incoming
                            && matches!(hir.inst(inc_v).op, HirOp::BoxF64(_))
                        {
                            let bc_pc = hir.insts[idx].bc_pc;
                            let ga_id = crate::hir::InstId(hir.insts.len() as u32);
                            let ga_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(ga_id);
                            hir.insts.push(crate::hir::HirInst {
                                id: ga_id,
                                val: ga_v,
                                ty: ValueType::UNBOXED_F64,
                                op: HirOp::GuardNum { val: a, deopt },
                                bc_pc,
                                dead: false,
                            });
                            let gb_id = crate::hir::InstId(hir.insts.len() as u32);
                            let gb_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(gb_id);
                            hir.insts.push(crate::hir::HirInst {
                                id: gb_id,
                                val: gb_v,
                                ty: ValueType::UNBOXED_F64,
                                op: HirOp::GuardNum { val: b, deopt },
                                bc_pc,
                                dead: false,
                            });
                            let sum_id = crate::hir::InstId(hir.insts.len() as u32);
                            let sum_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(sum_id);
                            hir.insts.push(crate::hir::HirInst {
                                id: sum_id,
                                val: sum_v,
                                ty: ValueType::UNBOXED_F64,
                                op: HirOp::F64Bin { op: NumBinOp::Add, a: ga_v, b: gb_v },
                                bc_pc,
                                dead: false,
                            });
                            let target_iid = crate::hir::InstId(idx as u32);
                            for bl in &mut hir.blocks {
                                if let Some(pos) = bl.insts.iter().position(|&id| id == target_iid) {
                                    bl.insts.insert(pos, sum_id);
                                    bl.insts.insert(pos, gb_id);
                                    bl.insts.insert(pos, ga_id);
                                    break;
                                }
                            }
                            hir.insts[idx].op = HirOp::BoxF64(sum_v);
                            hir.insts[idx].ty = ValueType::TAGGED_NUMBER;
                            changed = true;
                        }
                    }
                }
                // @ref LLP 0032.003#2.2 — ToPropertyKey leaves primitive key
                // registers untouched. Keep the helper for any possible object.
                HirOp::CallBuiltinOp { bid, ref args, .. }
                    if bid == ibex_vm::builtin_ids::BuiltinId::ToPropertyKey as u16
                        && args.len() == 1
                        && matches!(hir.inst(args[0]).op, HirOp::BoxF64(_))
                        && std::env::var_os("IBEX_JIT_NO_NUMERIC_KEY").is_none() =>
                {
                    replace[val.0 as usize] = Some(args[0]);
                    hir.insts[idx].dead = true;
                    changed = true;
                }
                HirOp::GuardNum { val: inner, .. } => {
                    if let HirOp::BoxF64(x) = hir.inst(inner).op {
                        replace[val.0 as usize] = Some(x);
                        hir.insts[idx].dead = true;
                        changed = true;
                    }
                }
                HirOp::GuardIndex { val: inner, .. } | HirOp::F64ToI32(inner) => match hir.inst(inner).op {
                    HirOp::I32ToF64(x) => {
                        replace[val.0 as usize] = Some(x);
                        hir.insts[idx].dead = true;
                        changed = true;
                    }
                    HirOp::ConstF64(bits) => {
                        let d = f64::from_bits(bits);
                        let iv = if matches!(hir.insts[idx].op, HirOp::GuardIndex { .. }) {
                            if (d as i32) as f64 != d {
                                continue;
                            }
                            d as i32
                        } else {
                            js_to_i32_const(d)
                        };
                        hir.insts[idx].op = HirOp::ConstI32(iv);
                        hir.insts[idx].ty = ValueType::i32_range(iv, iv);
                        changed = true;
                    }
                    _ => {}
                },
                HirOp::TaggedStrictEq { a, b } | HirOp::TaggedStrictNeq { a, b } => {
                    let is_neq = matches!(hir.insts[idx].op, HirOp::TaggedStrictNeq { .. });
                    if let (&HirOp::BoxF64(fa), &HirOp::BoxF64(fb)) =
                        (&hir.inst(a).op, &hir.inst(b).op)
                    {
                        // If both `fa` and `fb` are `I32ToF64(ia)` / `ConstF64(exact i32)`, emit
                        // a 2-byte `I32Cmp` instead of 100 bytes of `TaggedStrictEq` + `SlowStrictEq`!
                        let as_i32 = |v: ValId| -> Option<ValId> {
                            match hir.inst(v).op {
                                HirOp::I32ToF64(iv) => Some(iv),
                                _ => None,
                            }
                        };
                        let const_exact_i32 = |v: ValId| -> Option<i32> {
                            if let HirOp::ConstF64(bits) = hir.inst(v).op {
                                let d = f64::from_bits(bits);
                                let i = d as i32;
                                if d.is_finite() && (i as f64) == d && bits != (1u64 << 63) {
                                    return Some(i);
                                }
                            }
                            None
                        };
                        let cmp_op = if is_neq {
                            crate::hir::CmpOp::Neq
                        } else {
                            crate::hir::CmpOp::Eq
                        };
                        if let (Some(ia), Some(ib)) = (as_i32(fa), as_i32(fb)) {
                            hir.insts[idx].op = HirOp::I32Cmp {
                                op: cmp_op,
                                a: ia,
                                b: ib,
                            };
                            changed = true;
                        } else if let (Some(ia), Some(ci)) = (as_i32(fa), const_exact_i32(fb)) {
                            let bc_pc = hir.insts[idx].bc_pc;
                            let cid = crate::hir::InstId(hir.insts.len() as u32);
                            let cv = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(cid);
                            hir.insts.push(crate::hir::HirInst {
                                id: cid,
                                val: cv,
                                ty: ValueType::i32_range(ci, ci),
                                op: HirOp::ConstI32(ci),
                                bc_pc,
                                dead: false,
                            });
                            let target_iid = crate::hir::InstId(idx as u32);
                            for bl in &mut hir.blocks {
                                if let Some(pos) = bl.insts.iter().position(|&id| id == target_iid) {
                                    bl.insts.insert(pos, cid);
                                    break;
                                }
                            }
                            hir.insts[idx].op = HirOp::I32Cmp {
                                op: cmp_op,
                                a: ia,
                                b: cv,
                            };
                            changed = true;
                        } else if let (Some(ci), Some(ib)) = (const_exact_i32(fa), as_i32(fb)) {
                            let bc_pc = hir.insts[idx].bc_pc;
                            let cid = crate::hir::InstId(hir.insts.len() as u32);
                            let cv = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(cid);
                            hir.insts.push(crate::hir::HirInst {
                                id: cid,
                                val: cv,
                                ty: ValueType::i32_range(ci, ci),
                                op: HirOp::ConstI32(ci),
                                bc_pc,
                                dead: false,
                            });
                            let target_iid = crate::hir::InstId(idx as u32);
                            for bl in &mut hir.blocks {
                                if let Some(pos) = bl.insts.iter().position(|&id| id == target_iid) {
                                    bl.insts.insert(pos, cid);
                                    break;
                                }
                            }
                            hir.insts[idx].op = HirOp::I32Cmp {
                                op: cmp_op,
                                a: cv,
                                b: ib,
                            };
                            changed = true;
                        } else {
                            // General boxed-f64 strict equality -> `F64Cmp(Eq/Ne, fa, fb)`!
                            hir.insts[idx].op = HirOp::F64Cmp {
                                op: cmp_op,
                                a: fa,
                                b: fb,
                            };
                            changed = true;
                        }
                    }
                }
                HirOp::GetByVal { obj, key, deopt, can_speculate: true } => {
                    // Fold `GetByVal(GuardTypedArray(kind), BoxF64(f))` -> `BoxF64(LoadTypedArrayElem(obj, GuardIndex(f), kind))`!
                    // Unlocks GC-free `LoadTaDataPtr` + `LoadTaElemFast` + `F64Cmp` in `CachedKeyDecoder.find`
                    // (where `record.bytes` enters the inner byte loop via a block param simplified to `GuardTypedArray`!).
                    if let HirOp::GuardTypedArray { kind, .. } = hir.inst(obj).op {
                        let idx_f64 = match hir.inst(key).op {
                            HirOp::BoxF64(inner) => Some(inner),
                            _ => None,
                        };
                        if let Some(fv) = idx_f64 {
                            let bc_pc = hir.insts[idx].bc_pc;
                            let i_iid = crate::hir::InstId(hir.insts.len() as u32);
                            let i_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(i_iid);
                            hir.insts.push(crate::hir::HirInst {
                                id: i_iid,
                                val: i_v,
                                ty: ValueType::UNBOXED_I32,
                                op: HirOp::GuardIndex { val: fv, deopt },
                                bc_pc,
                                dead: false,
                            });
                            let ld_iid = crate::hir::InstId(hir.insts.len() as u32);
                            let ld_v = ValId(hir.val_to_inst.len() as u32);
                            hir.val_to_inst.push(ld_iid);
                            hir.insts.push(crate::hir::HirInst {
                                id: ld_iid,
                                val: ld_v,
                                ty: ValueType::UNBOXED_F64,
                                op: HirOp::LoadTypedArrayElem {
                                    ta: obj,
                                    idx: i_v,
                                    kind,
                                    deopt,
                                },
                                bc_pc,
                                dead: false,
                            });
                            let target_iid = crate::hir::InstId(idx as u32);
                            for bl in &mut hir.blocks {
                                if let Some(pos) = bl.insts.iter().position(|&id| id == target_iid) {
                                    bl.insts.insert(pos, ld_iid);
                                    bl.insts.insert(pos, i_iid);
                                    break;
                                }
                            }
                            hir.insts[idx].op = HirOp::BoxF64(ld_v);
                            hir.insts[idx].ty = ValueType::TAGGED_NUMBER;
                            changed = true;
                        }
                    }
                }
                HirOp::GetLength { obj, .. } => {
                    // `GetLength` on a `GuardTypedArray` (or `GuardPackedDoubleArr`) is a pure
                    // `I32ToF64(ArrOrTaLen(obj))` — zero `MAY_GC` / `CALL_ALL`!
                    if matches!(
                        hir.inst(obj).op,
                        HirOp::GuardTypedArray { .. }
                            | HirOp::GuardPackedDoubleArr { .. }
                            | HirOp::GuardPackedValuesArr { .. }
                    ) {
                        let bc_pc = hir.insts[idx].bc_pc;
                        let len_iid = crate::hir::InstId(hir.insts.len() as u32);
                        let len_v = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(len_iid);
                        hir.insts.push(crate::hir::HirInst {
                            id: len_iid,
                            val: len_v,
                            ty: ValueType::i32_range(0, i32::MAX),
                            op: HirOp::ArrOrTaLen(obj),
                            bc_pc,
                            dead: false,
                        });
                        let f_iid = crate::hir::InstId(hir.insts.len() as u32);
                        let f_v = ValId(hir.val_to_inst.len() as u32);
                        hir.val_to_inst.push(f_iid);
                        hir.insts.push(crate::hir::HirInst {
                            id: f_iid,
                            val: f_v,
                            ty: ValueType::UNBOXED_F64,
                            op: HirOp::I32ToF64(len_v),
                            bc_pc,
                            dead: false,
                        });
                        let target_iid = crate::hir::InstId(idx as u32);
                        for bl in &mut hir.blocks {
                            if let Some(pos) = bl.insts.iter().position(|&id| id == target_iid) {
                                bl.insts.insert(pos, f_iid);
                                bl.insts.insert(pos, len_iid);
                                break;
                            }
                        }
                        hir.insts[idx].op = HirOp::BoxF64(f_v);
                        hir.insts[idx].ty = ValueType::TAGGED_NUMBER;
                        changed = true;
                    }
                }
                HirOp::I32ToF64(inner) => {
                    if let HirOp::ConstI32(iv) = hir.inst(inner).op {
                        hir.insts[idx].op = HirOp::ConstF64((iv as f64).to_bits());
                        hir.insts[idx].ty = ValueType::UNBOXED_F64;
                        changed = true;
                    }
                }
                HirOp::F64Neg(inner) => match hir.inst(inner).op {
                    HirOp::F64Neg(x) => {
                        replace[val.0 as usize] = Some(x);
                        changed = true;
                    }
                    HirOp::ConstF64(bits) => {
                        hir.insts[idx].op = HirOp::ConstF64((-f64::from_bits(bits)).to_bits());
                        changed = true;
                    }
                    _ => {}
                },
                HirOp::ToTruthy(inner) => {
                    if let HirOp::BoxBool(b) = hir.inst(inner).op {
                        replace[val.0 as usize] = Some(b);
                        changed = true;
                    }
                }
                HirOp::I32Bin { op: iop, a, b } => {
                    let ca = const_i32(hir, a);
                    let cb = const_i32(hir, b);
                    if let (Some(va), Some(vb)) = (ca, cb) {
                        let r = eval_i32(iop, va, vb);
                        hir.insts[idx].op = HirOp::ConstI32(r);
                        hir.insts[idx].ty = ValueType::i32_range(r, r);
                        changed = true;
                    } else if let Some(vb) = cb {
                        match (iop, vb) {
                            (IntBinOp::BitOr | IntBinOp::BitXor | IntBinOp::Add | IntBinOp::Sub | IntBinOp::Shl | IntBinOp::Shr, 0) => {
                                replace[val.0 as usize] = Some(a);
                                changed = true;
                            }
                            (IntBinOp::BitAnd, -1) | (IntBinOp::Mul, 1) => {
                                replace[val.0 as usize] = Some(a);
                                changed = true;
                            }
                            (IntBinOp::BitAnd | IntBinOp::Mul, 0) => {
                                hir.insts[idx].op = HirOp::ConstI32(0);
                                hir.insts[idx].ty = ValueType::i32_range(0, 0);
                                changed = true;
                            }
                            _ => {}
                        }
                    }
                }
                HirOp::F64Bin { op: fop, a, b } => {
                    if let (&HirOp::ConstF64(ba), &HirOp::ConstF64(bb)) = (&hir.inst(a).op, &hir.inst(b).op) {
                        let da = f64::from_bits(ba);
                        let db = f64::from_bits(bb);
                        let dr = match fop {
                            NumBinOp::Add => da + db,
                            NumBinOp::Sub => da - db,
                            NumBinOp::Mul => da * db,
                            NumBinOp::Div => da / db,
                            NumBinOp::Mod => da % db,
                        };
                        let out_bits = if dr.is_nan() {
                            crate::abi::VAL_CANONICAL_NAN
                        } else {
                            dr.to_bits()
                        };
                        hir.insts[idx].op = HirOp::ConstF64(out_bits);
                        changed = true;
                    } else if fop == NumBinOp::Sub
                        && matches!(hir.inst(b).op, HirOp::ConstF64(0))
                        && matches!(hir.inst(a).op, HirOp::I32ToF64(_))
                    {
                        // `I32ToF64(x) - +0.0 === I32ToF64(x)` (IEEE-754 exact because `I32ToF64` NEVER
                        // produces `-0.0` or `NaN`! Eliminates redundant `subsd` in MiniSearch `+different`!).
                        replace[val.0 as usize] = Some(a);
                        changed = true;
                    }
                }
                _ => {}
            }
        }

        if replace.iter().any(Option::is_some) {
            apply_replacements(hir, &replace);
        }
        // Unwrap `BoxF64(x)` / `I32ToF64(x)` inside `DeoptState` maps AND `Terminator::Return(v)`!
        // Both `emit_all_deopt_stubs` and `Terminator::Return` call `materialize_val_to_scr0`
        // lazily at exit/deopt, eliminating dead `BoxF64`/`I32ToF64` from hot loop headers!
        for b in &mut hir.blocks {
            if let Terminator::Return(ref mut v) = b.term {
                for _ in 0..4 {
                    let iid = hir.val_to_inst[v.0 as usize];
                    match hir.insts[iid.0 as usize].op {
                        HirOp::BoxF64(inner) | HirOp::I32ToF64(inner) | HirOp::BoxBool(inner) => {
                            *v = inner;
                            changed = true;
                        }
                        _ => break,
                    }
                }
            }
        }
        for d in &mut hir.deopts {
            for (_, v) in &mut d.reg_map {
                let mut cur = *v;
                for _ in 0..4 {
                    let iid = hir.val_to_inst[cur.0 as usize];
                    match hir.insts[iid.0 as usize].op {
                        HirOp::BoxF64(inner) | HirOp::I32ToF64(inner) | HirOp::BoxBool(inner) => {
                            cur = inner;
                            changed = true;
                        }
                        _ => break,
                    }
                }
                *v = cur;
            }
        }
        changed |= sweep.run(hir, changed);
        if !changed {
            break;
        }
    }
}

/// @ref LLP 0032.001#21-linear-time-compiler-passes-lirrs-rulesrs-librs-x86_64rs--benefits-both-arm-a--arm-b — fuse numeric loads after value numbering
pub(crate) fn fuse_numeric_slot_loads(hir: &mut HirFunction) {
    if !hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::LoadObjSlot { .. })) {
        return;
    }
    let (uses, term_uses) = hir.value_use_counts();
    let mut replace = vec![None; hir.val_to_inst.len()];
    let mut changed = false;
    for block in &mut hir.blocks {
        // A nonnumeric slot can replay from the receiver's shape check only
        // while all intervening instructions are free of observable effects.
        // Alternating field reads on two receivers may share one pure
        // region. Each shape guard retains its own recovery map.
        let mut shapes = [None; 2];
        for &id in &block.insts {
            let idx = id.0 as usize;
            let inst = &hir.insts[idx];
            if inst.dead {
                continue;
            }
            match inst.op {
                HirOp::GuardObjShape { deopt, .. } => {
                    shapes = [Some((inst.val, deopt)), shapes[0]];
                }
                HirOp::GuardNum { val, .. } => {
                    let v = val.0 as usize;
                    let load = hir.val_to_inst[v].0 as usize;
                    if uses[v] == 1 && term_uses[v] == 0
                        && let HirOp::LoadObjSlot { obj, slot } = hir.insts[load].op
                        && let Some(&(_, deopt)) = shapes.iter().flatten().find(|&&(v, _)| v == obj)
                    {
                        // Deopt maps may still refer to the slot. The exit
                        // materializer reboxes unboxed doubles on demand.
                        replace[inst.val.0 as usize] = Some(val);
                        hir.insts[load].ty = ValueType::UNBOXED_F64;
                        hir.insts[load].op = HirOp::LoadObjSlotF64 { obj, slot, deopt };
                        hir.insts[idx].dead = true;
                        changed = true;
                    }
                }
                _ if !inst.op.effect().is_pure_for_gvn() => shapes = [None; 2],
                _ => {}
            }
        }
        block.insts.retain(|id| !hir.insts[id.0 as usize].dead);
    }
    if changed {
        apply_replacements(hir, &replace);
    }
}

/// Check numeric loop inputs once at OSR entry so the normal phi unboxer
/// can keep the accumulator and induction variable in FP registers.
/// @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — guarded OSR inputs
pub(crate) fn guard_numeric_osr_inputs(hir: &mut HirFunction) {
    guard_numeric_entry_inputs(hir, None);
}

/// @ref LLP 0032.003#2.2 — a checked preheader can supply its own replay point.
/// A synthetic OSR entry instead records the original header registers.
pub(crate) fn guard_numeric_entry_inputs(hir: &mut HirFunction, resume: Option<u32>) {
    let Terminator::Jump { target, ref args, .. } = hir.blocks[0].term else {
        return;
    };
    let header = &hir.blocks[target.0 as usize];
    let mut numeric = vec![false; header.params.len()];
    for (bb, pi) in promotable_params(hir, Repr::F64, Some((target, args))) {
        if bb == target {
            numeric[pi] = true;
        }
    }
    if !numeric.contains(&true) {
        return;
    }
    let mut inputs = args.clone();
    let deopt = resume.unwrap_or_else(|| {
        let regs = &hir.block_param_bc_regs[target.0 as usize];
        let reg_map = regs.iter().copied().zip(inputs.iter().copied()).collect();
        hir.add_deopt(crate::hir::DeoptState { bc_pc: hir.entry_bc_pc, reg_map })
    });
    let pc = hir.deopts[deopt as usize].bc_pc;
    for (v, guard) in inputs.iter_mut().zip(numeric) {
        if guard {
            let op = HirOp::GuardNum { val: *v, deopt };
            let num = hir.emit(BlockId(0), pc, ValueType::UNBOXED_F64, op);
            *v = hir.emit(BlockId(0), pc, ValueType::TAGGED_NUMBER, HirOp::BoxF64(num));
        }
    }
    if let Terminator::Jump { args, .. } = &mut hir.blocks[0].term {
        *args = inputs;
    }
}

/// Find the tagged parameters consumed by numeric or truth tests through
/// cycles and conditional merges. An entry with a complete recovery map can
/// turn unknown sources into numbers by checking them before its first jump.
/// @ref LLP 0032.001#21-linear-time-compiler-passes-lirrs-rulesrs-librs-x86_64rs--benefits-both-arm-a--arm-b — promote numeric and boolean parameters in batches
fn promotable_params(
    hir: &HirFunction,
    repr: Repr,
    osr: Option<(BlockId, &[ValId])>,
) -> Vec<(BlockId, usize)> {
    let mut pending = Vec::new();
    let mut consider = |inst: &crate::hir::HirInst| {
        let val = match (repr, &inst.op) {
            (Repr::F64, HirOp::GuardNum { val, .. }) | (Repr::Bool, HirOp::ToTruthy(val)) => *val,
            _ => return,
        };
        if !inst.dead && matches!(hir.inst(val).op, HirOp::BlockParam { .. }) {
            pending.push(val);
        }
    };
    if let Some((header, _)) = osr {
        // Retargeting already pruned unreachable blocks. Visit only blocks
        // that can return to the header, skipping checks on exit paths.
        let mut seen = vec![false; hir.blocks.len()];
        let mut work = vec![header];
        while let Some(bb) = work.pop() {
            let bi = bb.0 as usize;
            if bi != 0 && !seen[bi] {
                seen[bi] = true;
                for &iid in &hir.blocks[bi].insts {
                    consider(&hir.insts[iid.0 as usize]);
                }
                work.extend_from_slice(&hir.blocks[bi].preds);
            }
        }
    } else {
        hir.insts.iter().for_each(consider);
    }
    if pending.is_empty() {
        return Vec::new();
    }

    // Index the current parameter lists. Pruning can change their original
    // positions, and two arms of the same branch can have different inputs.
    let n = hir.val_to_inst.len();
    let mut positions = vec![None; n];
    for bb in hir.blocks.iter().skip(1) {
        for (pi, (&pv, ty)) in bb.params.iter().zip(&bb.param_types).enumerate() {
            if ty.repr == Repr::Tagged && !bb.preds.is_empty() {
                positions[pv.0 as usize] = Some((bb.id, pi));
            }
        }
    }
    let roots = osr.map(|_| pending.clone());
    let mut users = vec![Vec::new(); n];
    let mut promote = vec![false; n];
    let mut rejected = Vec::new();
    while let Some(p) = pending.pop() {
        let v = p.0 as usize;
        let Some((bb, pi)) = positions[v] else { continue };
        if promote[v] {
            continue;
        }
        promote[v] = true;
        for args in incoming_args(hir, bb) {
            let input = args[pi];
            if positions[input.0 as usize].is_some() {
                users[input.0 as usize].push(v);
                pending.push(input);
            } else if !matches!((repr, &hir.inst(input).op),
                (Repr::F64, HirOp::BoxF64(_)) | (Repr::Bool, HirOp::BoxBool(_)))
                && !osr.is_some_and(|(header, entry)| bb == header && input == entry[pi])
            {
                rejected.push(v);
            }
        }
    }
    // One unknown source poisons all parameters it can reach.
    while let Some(v) = rejected.pop() {
        if promote[v] {
            promote[v] = false;
            rejected.extend_from_slice(&users[v]);
        }
    }
    if let Some(mut pending) = roots {
        // Trace only surviving guard uses again. A rejected merge alone
        // must never trigger a speculative entry check on another input.
        let mut guards = Vec::new();
        while let Some(p) = pending.pop() {
            let v = p.0 as usize;
            if promote[v] {
                promote[v] = false;
                let (bb, pi) = positions[v].unwrap();
                guards.push((bb, pi));
                pending.extend(incoming_args(hir, bb).map(|args| args[pi]));
            }
        }
        return guards;
    }
    positions.into_iter().zip(promote)
        .filter_map(|(pos, yes)| if yes { pos } else { None })
        .collect()
}

fn unbox_block_params(hir: &mut HirFunction, repr: Repr) -> bool {
    let promote = promotable_params(hir, repr, None);
    if promote.is_empty() {
        return false;
    }

    // Keep deopt maps and promoted edges unboxed. All other uses get
    // an explicit box, which cancels with GuardNum or ToTruthy.
    let old_len = hir.insts.len();
    let mut tagged = vec![None; hir.val_to_inst.len()];
    for (block, pi) in promote {
        let bb = &mut hir.blocks[block.0 as usize];
        let pv = bb.params[pi];
        let (ty, boxed_ty, op) = match repr {
            Repr::Bool => (ValueType::UNBOXED_BOOL, ValueType::TAGGED_BOOL, HirOp::BoxBool(pv)),
            Repr::F64 => (ValueType::UNBOXED_F64, ValueType::TAGGED_NUMBER, HirOp::BoxF64(pv)),
            _ => unreachable!(),
        };
        bb.param_types[pi] = ty;
        hir.insts[hir.val_to_inst[pv.0 as usize].0 as usize].ty = ty;
        let pc = bb.bc_pc;
        let boxed = hir.emit(block, pc, boxed_ty, op);
        tagged[pv.0 as usize] = Some(boxed);
        hir.blocks[block.0 as usize].insts.rotate_right(1);
    }
    let box_use = |v: &mut ValId| *v = tagged[v.0 as usize].unwrap_or(*v);
    for inst in &mut hir.insts[..old_len] {
        if !inst.dead {
            inst.op.rewrite_uses(box_use);
        }
    }
    let (params, terms): (Vec<_>, Vec<_>) = hir.blocks.iter_mut()
        .map(|b| (b.params.as_slice(), &mut b.term))
        .unzip();
    let rewrite_edge = |target: BlockId, args: &mut [ValId]| {
        for (&p, a) in params[target.0 as usize].iter().zip(args) {
            if tagged[p.0 as usize].is_none() {
                box_use(a);
            } else if let HirOp::BoxF64(inner) | HirOp::BoxBool(inner) =
                hir.insts[hir.val_to_inst[a.0 as usize].0 as usize].op
            {
                *a = inner;
            } else {
                debug_assert!(tagged[a.0 as usize].is_some());
            }
        }
    };
    for term in terms {
        match term {
            Terminator::Jump { target, args, .. } => rewrite_edge(*target, args),
            Terminator::Branch { cond, then_bb, then_args, else_bb, else_args, .. } => {
                box_use(cond);
                rewrite_edge(*then_bb, then_args);
                rewrite_edge(*else_bb, else_args);
            }
            Terminator::Return(v) => box_use(v),
            Terminator::Deopt { .. } => {}
        }
    }
    true
}

/// Promote `Repr::F64` `BlockParam`s whose incoming values are all `I32ToF64(i)` (or self) directly to `Repr::I32`
/// (critical for `mixHash` hash accumulator `h = Math.imul(h ^ c, 16777619) | 0`!).
fn unbox_i32_block_params(hir: &mut HirFunction) -> bool {
    let mut changed = false;
    for bi in 1..hir.blocks.len() {
        let num_params = hir.blocks[bi].params.len();
        for pi in 0..num_params {
            let pval = hir.blocks[bi].params[pi];
            if hir.blocks[bi].param_types[pi].repr != Repr::F64 {
                continue;
            }
            if !all_incoming_are_i32_to_f64(hir, BlockId(bi as u32), pi, pval) {
                continue;
            }
            if !has_f64_to_i32_use(hir, pval) {
                continue;
            }
            hir.blocks[bi].param_types[pi] = ValueType::UNBOXED_I32;
            let p_inst_id = hir.val_to_inst[pval.0 as usize];
            hir.insts[p_inst_id.0 as usize].ty = ValueType::UNBOXED_I32;
            let bc_pc = hir.blocks[bi].bc_pc;
            let target_bb = BlockId(bi as u32);
            for pred_idx in 0..hir.blocks[bi].preds.len() {
                let pred_i = hir.blocks[bi].preds[pred_idx].0 as usize;
                // Helper: unwrap `I32ToF64(inner)` or materialize `ConstI32(k)` in `pred_i` for exact-i32 `ConstF64`!
                let unwrap_i32_arg = |hir: &mut HirFunction, a: ValId| -> ValId {
                    if a == pval {
                        return a;
                    }
                    let inst_id = hir.val_to_inst[a.0 as usize];
                    match hir.insts[inst_id.0 as usize].op {
                        HirOp::I32ToF64(inner) => inner,
                        HirOp::ConstF64(bits) => {
                            let k = exact_i32_from_f64_bits(bits).unwrap();
                            let ppc = hir.blocks[pred_i].bc_pc;
                            hir.emit(BlockId(pred_i as u32), ppc, ValueType::i32_range(k, k), HirOp::ConstI32(k))
                        }
                        _ => a,
                    }
                };
                match hir.blocks[pred_i].term.clone() {
                    Terminator::Jump { target, mut args, is_backedge } if target == target_bb => {
                        args[pi] = unwrap_i32_arg(hir, args[pi]);
                        hir.blocks[pred_i].term = Terminator::Jump { target, args, is_backedge };
                    }
                    Terminator::Branch {
                        cond,
                        then_bb,
                        mut then_args,
                        else_bb,
                        mut else_args,
                        then_backedge,
                        else_backedge,
                    } => {
                        let mut mod_any = false;
                        if then_bb == target_bb {
                            then_args[pi] = unwrap_i32_arg(hir, then_args[pi]);
                            mod_any = true;
                        }
                        if else_bb == target_bb {
                            else_args[pi] = unwrap_i32_arg(hir, else_args[pi]);
                            mod_any = true;
                        }
                        if mod_any {
                            hir.blocks[pred_i].term = Terminator::Branch {
                                cond,
                                then_bb,
                                then_args,
                                else_bb,
                                else_args,
                                then_backedge,
                                else_backedge,
                            };
                        }
                    }
                    _ => {}
                }
            }
            // Emit `I32ToF64(pval)` at head of `bi`, rewriting non-deopt uses (deopt materializes `I32` lazily!).
            let f_inst_id = crate::hir::InstId(hir.insts.len() as u32);
            let f_val = ValId(hir.val_to_inst.len() as u32);
            hir.val_to_inst.push(f_inst_id);
            hir.insts.push(crate::hir::HirInst {
                id: f_inst_id,
                val: f_val,
                ty: ValueType::UNBOXED_F64,
                op: HirOp::I32ToF64(pval),
                bc_pc,
                dead: false,
            });
            for ii in 0..hir.insts.len() {
                if ii == f_inst_id.0 as usize {
                    continue;
                }
                hir.insts[ii].op.rewrite_uses(|u| {
                    if *u == pval {
                        *u = f_val;
                    }
                });
            }
            for b in &mut hir.blocks {
                match &mut b.term {
                    Terminator::Return(v) => {
                        if *v == pval {
                            *v = f_val;
                        }
                    }
                    Terminator::Jump { target, args, .. } => {
                        for (idx, a) in args.iter_mut().enumerate() {
                            if *a == pval && !(*target == target_bb && idx == pi) {
                                *a = f_val;
                            }
                        }
                    }
                    Terminator::Branch {
                        cond,
                        then_bb,
                        then_args,
                        else_bb,
                        else_args,
                        ..
                    } => {
                        if *cond == pval {
                            *cond = f_val;
                        }
                        for (idx, a) in then_args.iter_mut().enumerate() {
                            if *a == pval && !(*then_bb == target_bb && idx == pi) {
                                *a = f_val;
                            }
                        }
                        for (idx, a) in else_args.iter_mut().enumerate() {
                            if *a == pval && !(*else_bb == target_bb && idx == pi) {
                                *a = f_val;
                            }
                        }
                    }
                    Terminator::Deopt { .. } => {}
                }
            }
            hir.blocks[bi].insts.insert(0, f_inst_id);
            changed = true;
        }
    }
    changed
}

fn exact_i32_from_f64_bits(bits: u64) -> Option<i32> {
    if bits == (1u64 << 63) {
        return None; // -0.0 must not fold to i32 0!
    }
    let d = f64::from_bits(bits);
    if !d.is_finite() {
        return None;
    }
    let i = d as i32;
    if (i as f64) == d { Some(i) } else { None }
}

fn all_incoming_are_i32_to_f64(hir: &HirFunction, target_bb: BlockId, pi: usize, pval: ValId) -> bool {
    let mut args = incoming_args(hir, target_bb).map(|args| args[pi]).filter(|&a| a != pval).peekable();
    args.peek().is_some() && args.all(|a| match hir.inst(a).op {
        HirOp::I32ToF64(_) => true,
        HirOp::ConstF64(bits) => exact_i32_from_f64_bits(bits).is_some(),
        _ => false,
    })
}

fn has_f64_to_i32_use(hir: &HirFunction, pval: ValId) -> bool {
    hir.insts.iter().any(|i| {
        !i.dead && matches!(i.op, HirOp::F64ToI32(val) | HirOp::GuardIndex { val, .. } if val == pval)
    })
}

fn const_i32(hir: &HirFunction, v: ValId) -> Option<i32> {
    if let HirOp::ConstI32(k) = hir.inst(v).op {
        Some(k)
    } else {
        None
    }
}

pub fn eval_i32(op: IntBinOp, a: i32, b: i32) -> i32 {
    match op {
        IntBinOp::Add => a.wrapping_add(b),
        IntBinOp::Sub => a.wrapping_sub(b),
        IntBinOp::Mul => a.wrapping_mul(b),
        IntBinOp::BitAnd => a & b,
        IntBinOp::BitOr => a | b,
        IntBinOp::BitXor => a ^ b,
        IntBinOp::Shl => a.wrapping_shl((b as u32) & 31),
        IntBinOp::Shr => a.wrapping_shr((b as u32) & 31),
        IntBinOp::UShr => ((a as u32).wrapping_shr((b as u32) & 31)) as i32,
    }
}

/// Exact ECMAScript `ToInt32` for constant folding.
pub fn js_to_i32_const(d: f64) -> i32 {
    if !d.is_finite() || d == 0.0 {
        return 0;
    }
    if d.abs() < 9223372036854775808.0 {
        return (d as i64) as u32 as i32;
    }
    let t = d.trunc();
    let mut m = t % 4294967296.0;
    if m < 0.0 {
        m += 4294967296.0;
    }
    (m as u32) as i32
}

pub use crate::rules_phi::{apply_replacements, eliminate_dead_insts, inst_deopt_id};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::check_hir;
    use crate::hir::DeoptState;

    #[test]
    fn index_constants_fold_only_when_exact() {
        for (x, folded) in [
            (-0.0_f64, Some(0)), (1.0, Some(1)), (i32::MAX as f64, Some(i32::MAX)),
            (1.5, None), (4294967297.0, None), (f64::NAN, None), (f64::INFINITY, None),
        ] {
            let mut hir = HirFunction::new(0, 1, 0);
            let block = hir.new_block(0);
            let val = hir.emit(block, 0, ValueType::UNBOXED_F64, HirOp::ConstF64(x.to_bits()));
            let deopt = hir.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, val)] });
            let index = hir.emit(block, 0, ValueType::UNBOXED_I32, HirOp::GuardIndex { val, deopt });
            hir.blocks[0].term = Terminator::Return(index);
            run_rules(&mut hir);
            assert!(!hir.inst(index).dead);
            match folded {
                Some(i) => assert!(matches!(hir.inst(index).op, HirOp::ConstI32(v) if v == i)),
                None => assert!(matches!(hir.inst(index).op, HirOp::GuardIndex { .. })),
            }
        }
    }

    #[test]
    fn osr_checks_only_numeric_cycles_used_inside_the_loop() {
        for (mixed, exit_only) in [(false, false), (true, false), (false, true)] {
            let mut hir = HirFunction::new(0, 1, 0);
            let entry = hir.new_block(1);
            let header = hir.new_block(1);
            let latch = hir.new_block(2);
            let exit = hir.new_block(3);
            hir.entry_bc_pc = 1;
            hir.block_param_bc_regs = vec![vec![], vec![0], vec![0], vec![]];
            let x = hir.emit(entry, 1, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
            let p = hir.add_block_param(header, ValueType::ANY_TAGGED);
            let q = hir.add_block_param(latch, ValueType::ANY_TAGGED);
            hir.blocks[0].term = Terminator::Jump {
                target: header, args: vec![x], is_backedge: false,
            };
            let cond = hir.emit(header, 1, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(p));
            let c = hir.emit(header, 1, ValueType::UNBOXED_F64, HirOp::ConstF64(0));
            let boxed = hir.emit(header, 1, ValueType::TAGGED_NUMBER, HirOp::BoxF64(c));
            hir.blocks[1].term = Terminator::Branch {
                cond,
                then_bb: latch, then_args: vec![p], then_backedge: false,
                else_bb: latch, else_args: vec![if mixed { x } else { boxed }], else_backedge: false,
            };
            hir.blocks[2].term = Terminator::Branch {
                cond,
                then_bb: header, then_args: vec![q], then_backedge: true,
                else_bb: exit, else_args: vec![], else_backedge: false,
            };
            let (block, pc) = if exit_only { (exit, 3) } else { (latch, 2) };
            let deopt = hir.add_deopt(DeoptState { bc_pc: pc, reg_map: vec![(0, q)] });
            let op = HirOp::GuardNum { val: q, deopt };
            let result = hir.emit(block, pc, ValueType::UNBOXED_F64, op);
            hir.blocks[3].term = Terminator::Return(result);
            hir.recompute_preds();
            guard_numeric_osr_inputs(&mut hir);
            let promote = !mixed && !exit_only;
            assert_eq!(unbox_block_params(&mut hir, Repr::F64), promote);
            let repr = if promote { Repr::F64 } else { Repr::Tagged };
            assert_eq!(hir.inst(p).ty.repr, repr);
            assert_eq!(hir.inst(q).ty.repr, repr);
            check_hir(&hir).unwrap();
        }
    }

    #[test]
    fn phi_cycle_checks_both_arms_of_a_shared_target() {
        for (promote, mixed) in [
            (Repr::F64, false), (Repr::F64, true), (Repr::Bool, false), (Repr::Bool, true),
        ] {
            let mut hir = HirFunction::new(0, 1, 0);
            let entry = hir.new_block(0);
            let bb = [hir.new_block(1), hir.new_block(2), hir.new_block(3)];
            let params = bb.map(|b| hir.add_block_param(b, ValueType::ANY_TAGGED));
            let x = hir.emit(entry, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
            let c = hir.emit(entry, 0, ValueType::UNBOXED_F64, HirOp::ConstF64(0));
            let flag = hir.emit(entry, 0, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(x));
            let boxed = if promote == Repr::Bool {
                hir.emit(entry, 0, ValueType::TAGGED_BOOL, HirOp::BoxBool(flag))
            } else {
                hir.emit(entry, 0, ValueType::TAGGED_NUMBER, HirOp::BoxF64(c))
            };
            hir.blocks[0].term = Terminator::Branch {
                cond: flag,
                then_bb: bb[0], then_args: vec![boxed], then_backedge: false,
                else_bb: bb[0], else_args: vec![if mixed { x } else { boxed }], else_backedge: false,
            };
            for i in 0..3 {
                hir.blocks[i + 1].term = Terminator::Jump {
                    target: bb[(i + 1) % 3], args: vec![params[i]], is_backedge: i == 2,
                };
            }
            let deopt = hir.add_deopt(DeoptState { bc_pc: 3, reg_map: vec![(0, params[2])] });
            if promote == Repr::Bool {
                hir.emit(bb[2], 3, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(params[2]));
            } else {
                let op = HirOp::GuardNum { val: params[2], deopt };
                hir.emit(bb[2], 3, ValueType::UNBOXED_F64, op);
            }
            hir.recompute_preds();
            assert_eq!(unbox_block_params(&mut hir, promote), !mixed);
            let repr = if mixed { Repr::Tagged } else { promote };
            for p in params {
                assert_eq!(hir.inst(p).ty.repr, repr);
            }
            check_hir(&hir).unwrap();
        }
    }

    #[cfg(all(feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
    #[test]
    fn interleaved_numeric_fields_replay_the_left_receiver() {
        let source = r#"
            function dot(a, b) { return a.x*b.x + a.y*b.y + a.z*b.z; }
            const a = {x:1.5, y:2, z:3}, b = {x:4, y:5, z:6};
            let total = 0, calls = 0;
            for (let i=0; i<40; ++i) total += dot(a, b);
            a.x = {valueOf(){ ++calls; b.y = 7; return 2; }};
            globalThis.result = total + dot(a, b) + calls;
        "#;
        crate::slots::check_storage_case(source, 1401.0, |hir| {
            hir.insts.iter().filter(|i| !i.dead && matches!(
                i.op, HirOp::LoadObjSlotF64 { .. }
            )).count() == 6
        });
    }

    #[cfg(all(feature = "jit", unix, target_arch = "aarch64"))]
    #[test]
    fn numeric_field_miss_preserves_prior_effects_and_signed_zero() {
        let source = r#"
            function scale(p) { p.calls = p.calls + 1; return 3 * p.x - p.y; }
            const p = {calls:0, x:1.5, y:0};
            let total = 0, hits = 0;
            for (let i=0; i<48; ++i) {
                p.x = i%2 ? -2 : 1.5;
                total += scale(p);
            }
            p.x = -0;
            if (1 / scale(p) !== -Infinity) throw 1;
            p.x = {valueOf(){ ++hits; p.y = 2; return 4; }};
            globalThis.result = total + scale(p) + p.calls + hits;
        "#;
        crate::slots::check_storage_case(source, 25.0, |hir| {
            hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::LoadObjSlotF64 { .. }))
        });
    }

    #[test]
    fn numeric_slot_replay_stays_within_the_guarded_read() {
        for (write, tick, returned) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ] {
            let mut hir = HirFunction::new(0, 2, 0);
            let block = hir.new_block(0);
            hir.block_param_bc_regs.push(vec![]);
            let arg = hir.emit(block, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
            let other = hir.emit(block, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(1));
            let start = hir.add_deopt(DeoptState { bc_pc: 1, reg_map: vec![(0, arg), (1, other)] });
            let shape = HirOp::GuardObjShape { val: arg, shape_id: 7, min_inline_cap: 2, deopt: start };
            let obj = hir.emit(block, 1, ValueType::TAGGED_OBJECT, shape);
            let load = hir.emit(block, 1, ValueType::ANY_TAGGED, HirOp::LoadObjSlot { obj, slot: 1 });
            let deopt = hir.add_deopt(DeoptState { bc_pc: 2, reg_map: vec![(0, arg), (1, load)] });
            // The second shape must not displace the first receiver's
            // replay point. A subsequent write or tick invalidates both.
            let second = HirOp::GuardObjShape { val: other, shape_id: 8, min_inline_cap: 1, deopt };
            hir.emit(block, 2, ValueType::TAGGED_OBJECT, second);
            if write {
                let op = HirOp::StoreObjSlot { obj, slot: 1, val: other, deopt };
                hir.emit(block, 2, ValueType::VOID, op);
            }
            if tick {
                let op = HirOp::ChargeCallFuel { count: 1, deopt };
                hir.emit(block, 2, ValueType::VOID, op);
            }
            let op = HirOp::GuardNum { val: load, deopt };
            let result = hir.emit(block, 3, ValueType::UNBOXED_F64, op);
            hir.blocks[0].term = Terminator::Return(if returned { load } else { result });
            fuse_numeric_slot_loads(&mut hir);
            check_hir(&hir).unwrap();
            let fused = !write && !tick && !returned;
            assert_eq!(hir.inst(result).dead, fused);
            assert_eq!(
                matches!(hir.inst(load).op, HirOp::LoadObjSlotF64 { deopt, .. } if deopt == start),
                fused
            );
        }
    }

    #[test]
    fn long_forward_chain_rewrites_edge_operands_and_deopt_registers() {
        let mut hir = HirFunction::new(0, 1, 0);
        let mut block = hir.new_block(0);
        let input = hir.emit(block, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
        let mut arg = input;
        hir.block_param_bc_regs.push(vec![]);
        for pc in 1..=24 {
            let next = hir.new_block(pc);
            hir.blocks[block.0 as usize].term = Terminator::Jump {
                target: next,
                args: vec![arg],
                is_backedge: false,
            };
            arg = hir.add_block_param(next, ValueType::ANY_TAGGED);
            hir.block_param_bc_regs.push(vec![0]);
            block = next;
        }
        let deopt = hir.add_deopt(DeoptState { bc_pc: 24, reg_map: vec![(0, arg)] });
        let result = hir.emit(block, 24, ValueType::UNBOXED_F64, HirOp::GuardNum { val: arg, deopt });
        hir.blocks[block.0 as usize].term = Terminator::Return(result);
        run_rules(&mut hir);
        check_hir(&hir).unwrap();
        assert!(hir.blocks.iter().all(|b| b.params.is_empty()));
        assert!(hir.block_param_bc_regs.iter().all(Vec::is_empty));
        assert_eq!(hir.deopts[0].reg_map, [(0, input)]);
        assert!(matches!(hir.inst(result).op, HirOp::GuardNum { val, .. } if val == input));
    }

    #[test]
    fn shared_branch_target_keeps_distinct_arguments() {
        let mut hir = HirFunction::new(0, 2, 0);
        let entry = hir.new_block(0);
        let exit = hir.new_block(1);
        let a = hir.emit(entry, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
        let b = hir.emit(entry, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(1));
        let cond = hir.emit(entry, 0, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(a));
        let result = hir.add_block_param(exit, ValueType::ANY_TAGGED);
        hir.blocks[0].term = Terminator::Branch {
            cond,
            then_bb: exit,
            then_args: vec![a],
            else_bb: exit,
            else_args: vec![b],
            then_backedge: false,
            else_backedge: false,
        };
        hir.blocks[1].term = Terminator::Return(result);
        run_rules(&mut hir);
        check_hir(&hir).unwrap();
        assert_eq!(hir.blocks[1].params, [result]);
        assert!(matches!(hir.blocks[1].term, Terminator::Return(v) if v == result));
    }
}
