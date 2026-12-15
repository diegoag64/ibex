//! Split SSA block-parameter unboxing & cleanup passes (`rules_phi.rs`) for `rules.rs`,
//! keeping both modules cleanly under the 1,500-line structural cap (`rules/RULES.md`).

use crate::hir::{HirFunction, HirOp, Terminator, ValId};

/// Rewrite every occurrence of replaced SSA values across instructions, terminators, and deopts.
pub fn apply_replacements(hir: &mut HirFunction, replace: &[Option<ValId>]) {
    // @ref LLP 0032.001#2.1 — forwarding through a series of stores can
    // replace a load with another eliminated load. Resolve to a live value
    // and compress the path for later users, including deopt snapshots.
    let mut links = std::borrow::Cow::Borrowed(replace);
    let mut resolve = |v: ValId| -> ValId {
        let Some(mut root) = links.get(v.0 as usize).copied().flatten() else { return v };
        let mut hops = 1;
        while let Some(next) = links.get(root.0 as usize).copied().flatten() {
            if next == root {
                break;
            }
            // A valid substitution has a unique terminal definition.
            // Leave a cyclic use unchanged for the IR verifier.
            if hops >= links.len() {
                return v;
            }
            root = next;
            hops += 1;
        }
        if hops > 1 {
            // Most tables are already flat. Only copy on the first chain.
            let table = links.to_mut();
            let mut cursor = v;
            for _ in 1..hops {
                let link = &mut table[cursor.0 as usize];
                cursor = link.replace(root).expect("traversed a replacement");
            }
        }
        root
    };
    for inst in &mut hir.insts {
        if !inst.dead {
            inst.op.rewrite_uses(|u| *u = resolve(*u));
        }
    }
    for b in &mut hir.blocks {
        match &mut b.term {
            Terminator::Return(v) => *v = resolve(*v),
            Terminator::Jump { args, .. } => {
                for a in args {
                    *a = resolve(*a);
                }
            }
            Terminator::Branch {
                cond,
                then_args,
                else_args,
                ..
            } => {
                *cond = resolve(*cond);
                for a in then_args {
                    *a = resolve(*a);
                }
                for a in else_args {
                    *a = resolve(*a);
                }
            }
            Terminator::Deopt { .. } => {}
        }
    }
    for d in &mut hir.deopts {
        for (_, v) in &mut d.reg_map {
            *v = resolve(*v);
        }
    }
}

/// Mark unused pure instructions dead (and prune unused `BlockParam`s on non-entry blocks).
/// @ref LLP 0032.001#2.1 — mark each live value once and prune all edge argument lists together
pub fn eliminate_dead_insts(hir: &mut HirFunction) -> bool {
    sweep(hir).changed()
}

// @ref LLP 0032.001#2.1 — removing an edge argument can expose a dead
// definition. Removing only instructions leaves the mark roots unchanged.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sweep {
    Unchanged,
    Instructions,
    Parameters,
}

impl Sweep {
    pub(crate) fn changed(self) -> bool {
        self != Self::Unchanged
    }
}

pub(crate) fn sweep(hir: &mut HirFunction) -> Sweep {
    let nvals = hir.val_to_inst.len();
    let mut used = vec![false; nvals];
    let mut worklist = Vec::with_capacity(nvals);
    let mut keep_backedge = vec![false; hir.blocks.len()];
    let mut mark = |v: ValId| {
        if !used[v.0 as usize] {
            used[v.0 as usize] = true;
            worklist.push(v);
        }
    };
    for block in &hir.blocks {
        match &block.term {
            Terminator::Return(v) => mark(*v),
            Terminator::Jump { args, .. } => args.iter().copied().for_each(&mut mark),
            Terminator::Branch {
                cond, then_bb, then_args, then_backedge, else_bb, else_args, else_backedge,
            } => {
                mark(*cond);
                then_args.iter().chain(else_args).copied().for_each(&mut mark);
                if *then_backedge {
                    keep_backedge[then_bb.0 as usize] = true;
                }
                if *else_backedge {
                    keep_backedge[else_bb.0 as usize] = true;
                }
            }
            Terminator::Deopt { deopt } => {
                for &(_, v) in &hir.deopts[*deopt as usize].reg_map {
                    mark(v);
                }
            }
        }
    }
    for inst in &hir.insts {
        // LoadCell cannot call, throw or collect. Its effect only orders
        // reads against writes. Snapshots still root any live reads.
        if !inst.dead && inst.op.effect() != crate::hir::Effect::PURE
            && !matches!(inst.op, HirOp::LoadCell(_))
        {
            mark(inst.val);
            if let Some(did) = inst_deopt_id(&inst.op) {
                for &(_, v) in &hir.deopts[did as usize].reg_map {
                    mark(v);
                }
            }
        }
    }
    while let Some(v) = worklist.pop() {
        hir.inst(v).op.for_each_use(|u| {
            if !used[u.0 as usize] {
                used[u.0 as usize] = true;
                worklist.push(u);
            }
        });
    }

    // Only pure definitions and unused LoadCell reads can be unmarked.
    let mut changed = false;
    for inst in &mut hir.insts {
        if !inst.dead && !used[inst.val.0 as usize]
            && !matches!(inst.op, HirOp::EntryReg(_) | HirOp::BlockParam { .. })
        {
            inst.dead = true;
            changed = true;
        }
    }

    // Allocate masks only for blocks that lost parameters. A branch can
    // target the same block twice with two different lists of arguments.
    let mut masks = Vec::new();
    let block_count = hir.blocks.len();
    for (bi, b) in hir.blocks.iter_mut().enumerate() {
        b.insts.retain(|&id| !hir.insts[id.0 as usize].dead);
        if bi == 0 || keep_backedge[bi] || b.params.iter().all(|v| used[v.0 as usize]) {
            continue;
        }
        if masks.is_empty() {
            masks.resize_with(block_count, Vec::new);
        }
        let keep = &mut masks[bi];
        b.params.retain(|v| {
            let live = used[v.0 as usize];
            if !live {
                hir.insts[hir.val_to_inst[v.0 as usize].0 as usize].dead = true;
            }
            keep.push(live);
            live
        });
        select_params(&mut b.param_types, keep);
        if let Some(regs) = hir.block_param_bc_regs.get_mut(bi) {
            select_params(regs, keep);
        }
    }
    if masks.is_empty() {
        return if changed { Sweep::Instructions } else { Sweep::Unchanged };
    }
    for b in &mut hir.blocks {
        match &mut b.term {
            Terminator::Jump { target, args, .. } => select_params(args, &masks[target.0 as usize]),
            Terminator::Branch { then_bb, then_args, else_bb, else_args, .. } => {
                select_params(then_args, &masks[then_bb.0 as usize]);
                select_params(else_args, &masks[else_bb.0 as usize]);
            }
            _ => {}
        }
    }
    Sweep::Parameters
}

fn select_params<T>(values: &mut Vec<T>, keep: &[bool]) {
    if !keep.is_empty() {
        let mut flags = keep.iter();
        values.retain(|_| *flags.next().expect("missing parameter mask"));
    }
}

pub fn inst_deopt_id(op: &HirOp) -> Option<u32> {
    match *op {
        HirOp::GuardObjectEq { deopt, .. }
        | HirOp::GuardNum { deopt, .. }
        | HirOp::GuardExactI32 { deopt, .. }
        | HirOp::GuardUnsignedInt { deopt, .. }
        | HirOp::GuardIndex { deopt, .. }
        | HirOp::GuardInlineAsciiStr { deopt, .. }
        | HirOp::SingleUnit { deopt, .. }
        | HirOp::GuardObjShape { deopt, .. }
        | HirOp::GuardProtoEpoch { deopt, .. }
        | HirOp::GuardDoubleStorage { deopt, .. }
        | HirOp::GuardNumericStorage { deopt, .. }
        | HirOp::GuardPackedDoubleArr { deopt, .. }
        | HirOp::GuardRefStorage { deopt, .. }
        | HirOp::GuardPackedValuesArr { deopt, .. }
        | HirOp::GuardTypedArray { deopt, .. }
        | HirOp::LoadTaDataPtr { deopt, .. }
        | HirOp::StoreTaElemFast { deopt, .. }
        | HirOp::GuardClosureFn { deopt, .. }
        | HirOp::GuardNativeFn { deopt, .. }
        | HirOp::GuardBounds { deopt, .. }
        | HirOp::AsciiCodeToStr { deopt, .. }
        | HirOp::TaggedAdd { deopt, .. }
        | HirOp::ConcatLength { deopt, .. }
        | HirOp::JoinStrings { deopt, .. }
        | HirOp::TaggedInstanceOf { deopt, .. }
        | HirOp::TaggedIn { deopt, .. }
        | HirOp::IsFastArray { deopt, .. }
        | HirOp::TaggedToNum { deopt, .. }
        | HirOp::IterOpen { deopt, .. }
        | HirOp::IterNext { deopt, .. }
        | HirOp::IterClose { deopt, .. }
        | HirOp::GuardInlineSlots { deopt, .. }
        | HirOp::LoadObjSlotF64 { deopt, .. }
        | HirOp::LoadObjSlotI32 { deopt, .. }
        | HirOp::LoadObjOverflowSlot { deopt, .. }
        | HirOp::LoadObjSlotPoly { deopt, .. }
        | HirOp::LoadProtoMethodUpval { deopt, .. }
        | HirOp::StoreObjSlotI32 { deopt, .. }
        | HirOp::StoreObjSlot { deopt, .. }
        | HirOp::StoreObjOverflowSlot { deopt, .. }
        | HirOp::LoadPackedDoubleElem { deopt, .. }
        | HirOp::LoadNumericElem { deopt, .. }
        | HirOp::LoadArrayRef { deopt, .. }
        | HirOp::LoadPackedValuesElem { deopt, .. }
        | HirOp::StorePackedDoubleElem { deopt, .. }
        | HirOp::StoreIntegerElem { deopt, .. }
        | HirOp::LoadTypedArrayElem { deopt, .. }
        | HirOp::DataViewGetU8 { deopt, .. }
        | HirOp::DataViewGetU16Be { deopt, .. }
        | HirOp::DataViewGetF64Be { deopt, .. }
        | HirOp::SumU8RangeFast { deopt, .. }
        | HirOp::StoreTypedArrayElem { deopt, .. }
        | HirOp::DataViewSetU8 { deopt, .. }
        | HirOp::DataViewSetU16Be { deopt, .. }
        | HirOp::StoreCell { deopt, .. }
        | HirOp::AllocObjBuf { deopt, .. }
        | HirOp::AllocObj { deopt, .. }
        | HirOp::AllocArr { deopt, .. }
        | HirOp::AllocArrBuf { deopt, .. }
        | HirOp::AllocClosure { deopt, .. }
        | HirOp::AllocClosure1 { deopt, .. }
        | HirOp::SetClosureUpval { deopt, .. }
        | HirOp::ArrayPush { deopt, .. }
        | HirOp::ArrayPushRet { deopt, .. }
        | HirOp::CallBuiltinOp { deopt, .. }
        | HirOp::AllocCell { deopt, .. }
        | HirOp::DefineOwn { deopt, .. }
        | HirOp::GetLength { deopt, .. }
        | HirOp::GetById { deopt, .. }
        | HirOp::PutById { deopt, .. }
        | HirOp::GetGlobalById { deopt, .. }
        | HirOp::GetByVal { deopt, .. }
        | HirOp::PutByVal { deopt, .. }
        | HirOp::Call { deopt, .. }
        | HirOp::CallProp { deopt, .. }
        | HirOp::Construct { deopt, .. }
        | HirOp::ChargeCallFuel { deopt, .. }
        | HirOp::FuelCheck { deopt, .. }
        | HirOp::Deopt { deopt } => Some(deopt),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{DeoptState, ValueType};

    #[test]
    fn long_replacements_reach_instructions_returns_and_snapshots() {
        let mut hir = HirFunction::new(0, 40, 0);
        let b = hir.new_block(0);
        let ids: Vec<_> = (0..40).map(|r| {
            hir.emit(b, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(r))
        }).collect();
        let cond = hir.emit(b, 0, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(ids[38]));
        let snapshot = hir.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(3, ids[23])] });
        hir.blocks[0].term = Terminator::Return(ids[39]);
        let mut replace = vec![None; hir.val_to_inst.len()];
        for pair in ids.windows(2) {
            replace[pair[1].0 as usize] = Some(pair[0]);
        }
        apply_replacements(&mut hir, &replace);
        assert!(matches!(hir.inst(cond).op, HirOp::ToTruthy(v) if v == ids[0]));
        assert!(matches!(hir.blocks[0].term, Terminator::Return(v) if v == ids[0]));
        assert_eq!(hir.deopts[snapshot as usize].reg_map, [(3, ids[0])]);
    }

    #[test]
    fn pruning_keeps_distinct_arms_and_snapshot_values() {
        let mut hir = HirFunction::new(0, 3, 0);
        let entry = hir.new_block(0);
        let join = hir.new_block(10);
        let tag = ValueType::ANY_TAGGED;
        let a = hir.emit(entry, 0, tag, HirOp::EntryReg(0));
        let b = hir.emit(entry, 0, tag, HirOp::EntryReg(1));
        let cond = hir.emit(entry, 0, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(a));
        let unused = hir.add_block_param(join, tag);
        let snapshot = hir.add_block_param(join, tag);
        let result = hir.add_block_param(join, tag);
        hir.block_param_bc_regs = vec![vec![], vec![0, 1, 2]];
        hir.blocks[0].term = Terminator::Branch {
            cond, then_bb: join, else_bb: join,
            then_args: vec![a, a, b], else_args: vec![a, b, a],
            then_backedge: false, else_backedge: false,
        };
        let deopt = hir.add_deopt(DeoptState { bc_pc: 10, reg_map: vec![(1, snapshot)] });
        hir.emit(join, 10, ValueType::UNBOXED_F64, HirOp::GuardNum { val: result, deopt });
        hir.blocks[1].term = Terminator::Return(result);
        hir.recompute_preds();
        assert!(eliminate_dead_insts(&mut hir));
        assert!(hir.inst(unused).dead);
        assert_eq!(hir.blocks[1].params, [snapshot, result]);
        assert_eq!(hir.block_param_bc_regs[1], [1, 2]);
        let Terminator::Branch { then_args, else_args, .. } = &hir.blocks[0].term else {
            unreachable!()
        };
        assert_eq!(then_args, &[a, b]);
        assert_eq!(else_args, &[b, a]);
        assert!(!eliminate_dead_insts(&mut hir));
        crate::check::check_hir(&hir).unwrap();
    }
}
