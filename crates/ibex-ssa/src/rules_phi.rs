//! Split SSA block-parameter unboxing & cleanup passes (`rules_phi.rs`) for `rules.rs`,
//! keeping both modules cleanly under the 1,500-line structural cap (`rules/RULES.md`).

use crate::hir::{HirFunction, HirOp, Terminator, ValId};

// @ref LLP 0032.001#2.1 — propagate each distinct origin through cyclic
// parameters before replacing anything. A second origin poisons all consumers,
// even when it arrives through the other arm of a long backedge.
pub(crate) fn fold_cycles(
    hir: &HirFunction,
    idom: &[Option<usize>],
    keep: &[bool],
    defs: &[Option<usize>],
    replace: &mut [Option<ValId>],
) -> bool {
    #[derive(Copy, Clone, PartialEq)]
    enum Origin {
        Unknown,
        Single(ValId),
        Mixed,
    }
    use Origin::*;

    // Adjacency lists in one allocation. BlockParam.idx can predate an
    // earlier sweep, so pair the current parameters and edge arguments.
    let mut first = vec![None; replace.len()];
    let mut edges = Vec::new();
    let mut work = Vec::new();
    // Stop at the parameters used for fuel pauses. Loop motion needs the
    // pair of header and body parameters intact to prove them invariant.
    for b in hir.blocks.iter().skip(1).filter(|b| !b.params.is_empty() && !keep[b.id.0 as usize]) {
        for args in crate::rules::incoming_args(hir, b.id) {
            for (&p, &arg) in b.params.iter().zip(args) {
                if arg == p {
                    continue;
                }
                if matches!(hir.inst(arg).op, HirOp::BlockParam { block, .. }
                    if block.0 != 0 && !keep[block.0 as usize])
                {
                    let head = &mut first[arg.0 as usize];
                    edges.push((p, head.replace(edges.len())));
                } else {
                    work.push((p, Single(arg)));
                }
            }
        }
    }
    let mut origins = vec![Unknown; replace.len()];
    while let Some((p, input)) = work.pop() {
        let old = &mut origins[p.0 as usize];
        if *old == Mixed || *old == input {
            continue;
        }
        *old = if *old == Unknown { input } else { Mixed };
        let mut next = first[p.0 as usize];
        while let Some(index) = next {
            let (user, following) = edges[index];
            work.push((user, *old));
            next = following;
        }
    }

    let mut changed = false;
    for (bi, b) in hir.blocks.iter().enumerate().skip(1) {
        if keep[bi] || idom[bi].is_none() {
            continue;
        }
        for &p in &b.params {
            let i = p.0 as usize;
            if replace[i].is_none()
                && let Single(source) = origins[i]
                && let Some(db) = defs[source.0 as usize]
                && db < bi
                && crate::prove::dominates(idom, db, bi)
                && hir.val_ty(p).repr == hir.val_ty(source).repr
            {
                replace[i] = Some(source);
                changed = true;
            }
        }
    }
    changed
}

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
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        Pending,
        Live,
        Skipped,
    }
    use Mark::*;
    let mut used = vec![Pending; hir.val_to_inst.len()];
    let mut keep_backedge = vec![false; hir.blocks.len()];
    let mut mark = |v: ValId| used[v.0 as usize] = Live;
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
    // @ref LLP 0032.001#2.1 — most inputs precede their users in the
    // instruction arena. Only queue a newly live definition the scan passed.
    let mut worklist = Vec::new();
    for inst in hir.insts.iter().rev() {
        let vi = inst.val.0 as usize;
        // LoadCell orders reads against writes but cannot throw or collect.
        let root = !inst.dead
            && inst.op.effect() != crate::hir::Effect::PURE
            && !matches!(inst.op, HirOp::LoadCell(_));
        if !root && used[vi] != Live {
            used[vi] = Skipped;
            continue;
        }
        used[vi] = Live;
        let mut mark = |v: ValId| {
            let k = v.0 as usize;
            if std::mem::replace(&mut used[k], Live) == Skipped {
                worklist.push(v);
            }
        };
        if root && let Some(did) = inst_deopt_id(&inst.op) {
            for &(_, v) in &hir.deopts[did as usize].reg_map {
                mark(v);
            }
        }
        inst.op.for_each_use(mark);
    }
    while let Some(v) = worklist.pop() {
        hir.inst(v).op.for_each_use(|u| {
            if used[u.0 as usize] != Live {
                used[u.0 as usize] = Live;
                worklist.push(u);
            }
        });
    }

    // Only pure definitions and unused LoadCell reads can be unmarked.
    let mut changed = false;
    for inst in &mut hir.insts {
        if !inst.dead && used[inst.val.0 as usize] != Live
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
        if bi == 0 || keep_backedge[bi] || b.params.iter().all(|v| used[v.0 as usize] == Live) {
            continue;
        }
        if masks.is_empty() {
            masks.resize_with(block_count, Vec::new);
        }
        let keep = &mut masks[bi];
        b.params.retain(|v| {
            let live = used[v.0 as usize] == Live;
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
    fn later_definitions_feed_both_guard_inputs_and_recovery() {
        let mut h = HirFunction::new(0, 1, 0);
        let b = h.new_block(0);
        let tag = ValueType::ANY_TAGGED;
        let number = ValueType::UNBOXED_F64;
        let entry = h.emit(b, 0, tag, HirOp::EntryReg(0));
        let deopt = h.add_deopt(DeoptState { bc_pc: 0, reg_map: vec![(0, entry)] });
        let guard = h.emit(b, 0, number, HirOp::GuardNum { val: entry, deopt });

        // A rewrite inserts instructions before the guard in block order,
        // but the definitions come after it in allocation order.
        let x = h.emit(b, 0, number, HirOp::ConstF64(3.5f64.to_bits()));
        let y = h.emit(b, 0, number, HirOp::F64Neg(x));
        let input = h.emit(b, 0, tag, HirOp::BoxF64(y));
        let saved = h.emit(b, 0, tag, HirOp::BoxF64(x));
        let unused = h.emit(b, 0, tag, HirOp::BoxF64(y));
        h.blocks[0].insts[1..].rotate_left(1);
        h.insts[h.val_to_inst[guard.0 as usize].0 as usize].op = HirOp::GuardNum { val: input, deopt };
        h.deopts[deopt as usize].reg_map[0].1 = saved;
        h.blocks[0].term = Terminator::Return(entry);
        crate::check::check_hir(&h).unwrap();

        assert!(eliminate_dead_insts(&mut h));
        assert!(h.inst(unused).dead);
        for val in [guard, x, y, input, saved] {
            assert!(!h.inst(val).dead);
        }
        assert!(!eliminate_dead_insts(&mut h));
        crate::check::check_hir(&h).unwrap();
    }

    #[test]
    fn loop_parameters_need_one_origin_on_every_arm() {
        // With two distinct inputs the conflict can take the entire cycle
        // to reach the first block. The snapshot must keep the original phi.
        for mixed in [true, false] {
            let mut h = HirFunction::new(0, 2, 0);
            let entry = h.new_block(0);
            let tag = ValueType::ANY_TAGGED;
            let x = h.emit(entry, 0, tag, HirOp::EntryReg(0));
            let y = h.emit(entry, 0, tag, HirOp::EntryReg(1));
            let cond = h.emit(entry, 0, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(x));
            let blocks: Vec<_> = (1..=24).map(|pc| h.new_block(pc)).collect();
            let params: Vec<_> = blocks.iter().map(|&b| h.add_block_param(b, tag)).collect();
            h.blocks[0].term = Terminator::Jump {
                target: blocks[0],
                args: vec![x],
                is_backedge: false,
            };
            for i in 0..blocks.len() - 1 {
                let target = blocks[i + 1];
                h.blocks[i + 1].term = Terminator::Branch {
                    cond,
                    then_bb: target,
                    then_args: vec![params[i]],
                    then_backedge: false,
                    else_bb: target,
                    else_args: vec![if mixed && i == 22 { y } else { params[i] }],
                    else_backedge: false,
                };
            }
            h.blocks[24].term = Terminator::Jump {
                target: blocks[0],
                args: vec![params[23]],
                is_backedge: true,
            };
            let snapshot = h.add_deopt(DeoptState {
                bc_pc: 1,
                reg_map: vec![(0, params[0])],
            });
            h.emit(
                blocks[0],
                1,
                ValueType::UNBOXED_F64,
                HirOp::GuardNum {
                    val: params[0],
                    deopt: snapshot,
                },
            );
            crate::rules::run_rules(&mut h);
            assert_eq!(
                h.deopts[snapshot as usize].reg_map,
                [(0, if mixed { params[0] } else { x })]
            );
            crate::check::check_hir(&h).unwrap();
        }
    }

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
