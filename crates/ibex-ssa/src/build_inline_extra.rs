//! Additional post-SSA inlining transforms split out of `build_inline_cfg.rs` (`LLP 0032.003` §2.1):
//! 1. **2-way polymorphic pure-leaf callback inlining** (`run_post_ssa_poly2_callback_inlining`):
//!    For `Call { callee, .. }` where `callee` traces through block-param/default-param merges to an
//!    `EntryReg(r)` in `snap.param_closures_poly2` (`(cfid0, cfid1)`, e.g. `RBush.quickselect`
//!    receiving BOTH `compareMinX` and `compareMinY`!), splits the block into a non-deopting 3-way
//!    diamond (`IsClosureFn(cfid0)` -> inline `cfid0` + `ChargeCallFuel(1)` | `IsClosureFn(cfid1)`
//!    -> inline `cfid1` + `ChargeCallFuel(1)` | fallback `Call`).
//! 2. **Inliner rejection diagnostic audit** (`IBEX_JIT_INLINE_TRACE=1`) for `doDecodeSync` & friends.
//!
//! @ref LLP 0032.003#21-audited-method-accessor-getter--2-way-callback-inlining-build_inline_cfgrs-build_inline_helpersrs-build_inline_extrars-new-split-module — 2-way callback inlining & trace

use crate::build_calls::ensure_tagged;
use crate::build_inline::{
    callee_get_ids_have_inline_hints, is_pure_leaf_body, lower_pure_leaf_body,
};
use crate::hir::{BlockId, HirFunction, HirOp, Terminator, ValId, ValueType};
use crate::snapshot::FeedbackSnapshot;
use ibex_bc::decode::decode_all;
use ibex_bc::format::ModuleView;

/// Trace an SSA `callee` through default-param / loop-invariant `BlockParam`s back to an
/// `EntryReg(r)` that has a 2-way polymorphic closure callback pair in `snap.param_closures_poly2`.
fn resolve_poly2_param_closures(
    hir: &HirFunction,
    start: ValId,
    snap: &FeedbackSnapshot,
) -> Option<(u32, u32)> {
    if snap.param_closures_poly2.is_empty() {
        return None;
    }
    let mut visited = Vec::with_capacity(16);
    let mut queue = std::collections::VecDeque::new();
    queue.push_back(start);
    while let Some(v) = queue.pop_front() {
        if visited.contains(&v) || visited.len() >= 32 {
            continue;
        }
        visited.push(v);
        match hir.inst(v).op {
            HirOp::EntryReg(r) => {
                if let Some(&pair) = snap.param_closures_poly2.get(&r) {
                    return Some(pair);
                }
            }
            HirOp::BlockParam { block, .. } => {
                let Some(pi) = hir.blocks[block.0 as usize]
                    .params
                    .iter()
                    .position(|&p| p == v)
                else {
                    continue;
                };
                for b in &hir.blocks {
                    let mut enqueue = |tgt: BlockId, args: &[ValId]| {
                        if tgt == block && pi < args.len() {
                            let a = args[pi];
                            if !visited.contains(&a) {
                                queue.push_back(a);
                            }
                        }
                    };
                    match &b.term {
                        Terminator::Jump { target, args, .. } => enqueue(*target, args),
                        Terminator::Branch {
                            then_bb,
                            then_args,
                            else_bb,
                            else_args,
                            ..
                        } => {
                            enqueue(*then_bb, then_args);
                            enqueue(*else_bb, else_args);
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    None
}

fn is_poly2_pure_leaf(view: &ModuleView<'_>, cfid: u32, snap: &FeedbackSnapshot) -> bool {
    let Some(meta) = view.function_meta(cfid) else {
        return false;
    };
    if meta.exc_count > 0
        || meta.code_len == 0
        || meta.code_len > 128
        || meta.num_regs > 16
        || (meta.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) != 0
    {
        return false;
    }
    let Some(code) = view.function_code(&meta) else {
        return false;
    };
    let Ok(insts) = decode_all(code) else {
        return false;
    };
    !insts.is_empty()
        && insts.len() <= 24
        && is_pure_leaf_body(&insts, false, false, true)
        && callee_get_ids_have_inline_hints(&insts, cfid, snap)
}

/// Inline 2-way polymorphic closure callback sites (`RBush.quickselect` `compareMinX`/`compareMinY`)
/// using a non-deopting 3-way diamond (`cfid0 | cfid1 | fallback Call`).
pub(crate) fn run_post_ssa_poly2_callback_inlining(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    snap: &FeedbackSnapshot,
) -> usize {
    if snap.param_closures_poly2.is_empty() || hir.has_exc_handlers || hir.insts.len() > 2400 {
        return 0;
    }
    let mut inlined = 0usize;
    let mut skip_blocks = std::collections::HashSet::new();
    let mut bi = 0usize;
    while bi < hir.blocks.len() && inlined < 12 {
        if skip_blocks.contains(&bi) {
            bi += 1;
            continue;
        }
        let mut found: Option<(usize, crate::hir::InstId, ValId, (u32, u32))> = None;
        for (pos, &iid) in hir.blocks[bi].insts.iter().enumerate() {
            let inst = &hir.insts[iid.0 as usize];
            if inst.dead {
                continue;
            }
            if let HirOp::Call { callee, .. } = inst.op
                && let Some((c0, c1)) = resolve_poly2_param_closures(hir, callee, snap)
                && c0 != hir.fn_id
                && c1 != hir.fn_id
                && is_poly2_pure_leaf(view, c0, snap)
                && is_poly2_pure_leaf(view, c1, snap)
            {
                found = Some((pos, iid, inst.val, (c0, c1)));
                break;
            }
        }
        let Some((pos, call_iid, old_val, (c0, c1))) = found else {
            bi += 1;
            continue;
        };
        let orig_inst = hir.insts[call_iid.0 as usize].clone();
        let HirOp::Call {
            callee,
            this_val,
            args,
            dst_bc_reg,
            bc_pc,
            post_pc,
            deopt,
        } = orig_inst.op
        else {
            bi += 1;
            continue;
        };
        let (Some(m0), Some(m1)) = (view.function_meta(c0), view.function_meta(c1)) else {
            bi += 1;
            continue;
        };
        let (Some(code0), Some(code1)) = (view.function_code(&m0), view.function_code(&m1)) else {
            bi += 1;
            continue;
        };
        let (Ok(insts0), Ok(insts1)) = (decode_all(code0), decode_all(code1)) else {
            bi += 1;
            continue;
        };

        let caller_bb = BlockId(bi as u32);
        // Split `caller_bb` at `pos`:
        //   caller_bb: ...; cond0 = IsClosureFn(callee, c0); Branch(cond0 -> bb_c0, bb_chk1)
        //   bb_c0:     <inline c0>; ChargeCallFuel(1); Jump(post_bb, [ret0])
        //   bb_chk1:   cond1 = IsClosureFn(callee, c1); Branch(cond1 -> bb_c1, bb_fb)
        //   bb_c1:     <inline c1>; ChargeCallFuel(1); Jump(post_bb, [ret1])
        //   bb_fb:     fb = Call(...); Jump(post_bb, [fb])
        //   post_bb(ret_param): <tail_insts>; <orig_term>
        let bb_c0 = hir.new_block(bc_pc);
        hir.block_param_bc_regs.push(Vec::new());
        let bb_chk1 = hir.new_block(bc_pc);
        hir.block_param_bc_regs.push(Vec::new());
        let bb_c1 = hir.new_block(bc_pc);
        hir.block_param_bc_regs.push(Vec::new());
        let bb_fb = hir.new_block(bc_pc);
        hir.block_param_bc_regs.push(Vec::new());
        let post_bb = hir.new_block(bc_pc);
        hir.block_param_bc_regs.push(Vec::new());
        let ret_param = hir.add_block_param(post_bb, ValueType::ANY_TAGGED);

        let tail_insts = hir.blocks[bi].insts.split_off(pos + 1);
        let _ = hir.blocks[bi].insts.pop();
        let orig_term = core::mem::replace(&mut hir.blocks[bi].term, Terminator::Deopt { deopt });
        hir.blocks[post_bb.0 as usize].insts = tail_insts;
        hir.blocks[post_bb.0 as usize].term = orig_term;
        hir.insts[call_iid.0 as usize].dead = true;

        // 1. Dispatch `c0`
        let is0 = hir.emit(
            caller_bb,
            bc_pc,
            ValueType::UNBOXED_BOOL,
            HirOp::IsClosureFn {
                val: callee,
                fn_id: c0,
            },
        );
        hir.blocks[bi].term = Terminator::Branch {
            cond: is0,
            then_bb: bb_c0,
            then_args: Vec::new(),
            else_bb: bb_chk1,
            else_args: Vec::new(),
            then_backedge: false,
            else_backedge: false,
        };

        // 2. Inline `c0` body + deferred `ChargeCallFuel(1)`
        let r0 = lower_pure_leaf_body(
            hir,
            view,
            bb_c0,
            bc_pc,
            c0,
            &m0,
            &insts0,
            None,
            &args,
            None,
            Some(snap),
            deopt,
        );
        hir.emit(
            bb_c0,
            bc_pc,
            ValueType::VOID,
            HirOp::ChargeCallFuel { count: 1, deopt },
        );
        let r0t = ensure_tagged(hir, bb_c0, bc_pc, r0);
        hir.blocks[bb_c0.0 as usize].term = Terminator::Jump {
            target: post_bb,
            args: vec![r0t],
            is_backedge: false,
        };

        // 3. Dispatch `c1` vs fallback `Call`
        let is1 = hir.emit(
            bb_chk1,
            bc_pc,
            ValueType::UNBOXED_BOOL,
            HirOp::IsClosureFn {
                val: callee,
                fn_id: c1,
            },
        );
        hir.blocks[bb_chk1.0 as usize].term = Terminator::Branch {
            cond: is1,
            then_bb: bb_c1,
            then_args: Vec::new(),
            else_bb: bb_fb,
            else_args: Vec::new(),
            then_backedge: false,
            else_backedge: false,
        };

        // 4. Inline `c1` body + deferred `ChargeCallFuel(1)`
        let r1 = lower_pure_leaf_body(
            hir,
            view,
            bb_c1,
            bc_pc,
            c1,
            &m1,
            &insts1,
            None,
            &args,
            None,
            Some(snap),
            deopt,
        );
        hir.emit(
            bb_c1,
            bc_pc,
            ValueType::VOID,
            HirOp::ChargeCallFuel { count: 1, deopt },
        );
        let r1t = ensure_tagged(hir, bb_c1, bc_pc, r1);
        hir.blocks[bb_c1.0 as usize].term = Terminator::Jump {
            target: post_bb,
            args: vec![r1t],
            is_backedge: false,
        };

        // 5. Fallback `Call` (zero deopt for any 3rd comparator!)
        let fb_val = hir.emit(
            bb_fb,
            bc_pc,
            ValueType::ANY_TAGGED,
            HirOp::Call {
                callee,
                this_val,
                args,
                dst_bc_reg,
                bc_pc,
                post_pc,
                deopt,
            },
        );
        hir.blocks[bb_fb.0 as usize].term = Terminator::Jump {
            target: post_bb,
            args: vec![fb_val],
            is_backedge: false,
        };

        // 6. Rewrite all uses of `old_val` -> `ret_param`
        for j in 0..hir.insts.len() {
            if !hir.insts[j].dead {
                hir.insts[j].op.rewrite_uses(|u| {
                    if *u == old_val {
                        *u = ret_param;
                    }
                });
            }
        }
        for b in &mut hir.blocks {
            match &mut b.term {
                Terminator::Return(v) => {
                    if *v == old_val {
                        *v = ret_param;
                    }
                }
                Terminator::Jump { args, .. } => {
                    for a in args {
                        if *a == old_val {
                            *a = ret_param;
                        }
                    }
                }
                Terminator::Branch {
                    cond,
                    then_args,
                    else_args,
                    ..
                } => {
                    if *cond == old_val {
                        *cond = ret_param;
                    }
                    for a in then_args.iter_mut().chain(else_args.iter_mut()) {
                        if *a == old_val {
                            *a = ret_param;
                        }
                    }
                }
                Terminator::Deopt { .. } => {}
            }
        }
        for d in &mut hir.deopts {
            for (_, v) in &mut d.reg_map {
                if *v == old_val {
                    *v = ret_param;
                }
            }
        }

        // Mark the newly-synthesized dispatch/fallback blocks so we NEVER re-inline `bb_fb`'s fallback `Call`,
        // while still allowing `post_bb` to be scanned for any subsequent callback calls in the same block!
        skip_blocks.insert(bb_c0.0 as usize);
        skip_blocks.insert(bb_chk1.0 as usize);
        skip_blocks.insert(bb_c1.0 as usize);
        skip_blocks.insert(bb_fb.0 as usize);
        inlined += 1;
        bi += 1;
    }
    if inlined > 0 {
        hir.recompute_preds();
    }
    inlined
}
