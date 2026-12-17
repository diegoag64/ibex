//! Late x86-64 lowering for repeated numeric fields.

use crate::hir::{HirFunction, HirOp, Repr, ValId, ValueType};

mod products;
pub(crate) use products::masked_sums;
#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
pub(crate) mod index;

const RAW_PTR: ValueType = ValueType {
    repr: Repr::RawPtr,
    ..ValueType::VOID
};

/// Select an inline slot base once for numeric fields at a common shift
/// across receiver shapes. A shape or capacity miss replays the first
/// access. An individual slot type miss replays that slot's own read.
/// @ref LLP 0032.001#2.1 — share numeric slot guards across pure operations
pub(crate) fn fuse_poly_slots(hir: &mut HirFunction) {
    if !hir
        .insts
        .iter()
        .any(|i| !i.dead && matches!(i.op, HirOp::LoadObjSlotPoly { .. }))
    {
        return;
    }
    let (uses, term_uses) = hir.value_use_counts();
    let mut replace = vec![None; hir.val_to_inst.len()];
    let mut guards = vec![None; replace.len()];
    let mut region = 0;
    // @ref LLP 0032.001#2.1 — keep a slot base only if every incoming
    // path carries the same guard. Unvisited predecessors start empty.
    hir.recompute_preds();
    let mut exits = vec![None; hir.blocks.len()];
    for bi in 0..hir.blocks.len() {
        let bb = hir.blocks[bi].id;
        let mut base: Option<(ValId, crate::hir::InlineSlots, ValId)> = None;
        let preds = &hir.blocks[bi].preds;
        if let Some((first, rest)) = preds.split_first() {
            let prev = exits[first.0 as usize];
            if rest.iter().all(|p| exits[p.0 as usize] == prev) {
                base = prev;
            }
        }
        region += 1;
        let entry = region;
        let mut changed = false;
        // A numeric guard must be the load's only consumer in this
        // straight-line, effect-free region. Exit maps rebox f64 lazily.
        for &id in &hir.blocks[bi].insts {
            let ins = &hir.insts[id.0 as usize];
            if ins.dead {
                continue;
            }
            if !ins.op.effect().is_pure_for_gvn() {
                region += 1;
            }
            let v = ins.val.0 as usize;
            if matches!(ins.op, HirOp::LoadObjSlotPoly { .. }) && uses[v] == 1 && term_uses[v] == 0
            {
                guards[v] = Some((region, None));
            }
            if let HirOp::GuardNum { val, .. } = ins.op
                && let Some((r, guard)) = &mut guards[val.0 as usize]
                && *r == region
            {
                *guard = Some(id);
                changed = true;
            }
        }
        use crate::hir::Terminator;
        let forward = !matches!(
            hir.blocks[bi].term,
            Terminator::Jump {
                is_backedge: true,
                ..
            } | Terminator::Branch {
                then_backedge: true,
                ..
            } | Terminator::Branch {
                else_backedge: true,
                ..
            }
        );
        if !changed {
            if forward && region == entry {
                exits[bi] = base;
            }
            continue;
        }
        let ids = std::mem::take(&mut hir.blocks[bi].insts);
        for id in ids {
            let idx = id.0 as usize;
            let load = &hir.insts[idx];
            if load.dead {
                continue;
            }
            if !load.op.effect().is_pure_for_gvn() {
                base = None;
            }
            if let Some((_, Some(g))) = guards[load.val.0 as usize]
                && let HirOp::LoadObjSlotPoly {
                    obj,
                    mut slots,
                    deopt,
                } = load.op
            {
                let slot = slots.entries().iter().map(|&(_, n)| n).min().unwrap_or(0);
                for (id, offset) in &mut slots.0 {
                    if *id != 0 {
                        *offset -= slot;
                    }
                }
                let pc = load.bc_pc;
                let val = load.val;
                let ptr = if let Some((recv, layout, ptr)) = base
                    && (recv, layout) == (obj, slots)
                {
                    let k = hir.inst(ptr).id.0 as usize;
                    if let HirOp::GuardInlineSlots { last, .. } = &mut hir.insts[k].op {
                        *last = (*last).max(slot);
                    }
                    ptr
                } else {
                    let op = HirOp::GuardInlineSlots {
                        val: obj,
                        slots,
                        last: slot,
                        deopt,
                    };
                    let ptr = hir.emit(bb, pc, RAW_PTR, op);
                    base = Some((obj, slots, ptr));
                    ptr
                };
                hir.insts[idx].ty = ValueType::UNBOXED_F64;
                hir.insts[idx].op = HirOp::LoadObjSlotF64 {
                    obj: ptr,
                    slot,
                    deopt,
                };
                replace[hir.insts[g.0 as usize].val.0 as usize] = Some(val);
                hir.insts[g.0 as usize].dead = true;
            }
            hir.blocks[bi].insts.push(id);
        }
        if forward {
            exits[bi] = base;
        }
    }
    crate::rules::apply_replacements(hir, &replace);
}

/// @ref LLP 0032.003#2.2 — only the element operations use raw addresses.
/// Keep the original tagged values in snapshots and on edges out of the loop.
pub(crate) fn bind_double_storage(
    hir: &mut HirFunction,
    pre: usize,
    deopt: u32,
    blocks: &std::collections::HashSet<usize>,
    defined_inside: &[bool],
) {
    let mut arrays = std::collections::BTreeMap::new();
    for &b in blocks {
        for &id in &hir.blocks[b].insts {
            let ins = &hir.insts[id.0 as usize];
            if ins.dead { continue; }
            let (arr, write) = match ins.op {
                HirOp::LoadPackedDoubleElem { arr, .. } => (arr, false),
                HirOp::StorePackedDoubleElem { arr, .. } => (arr, true),
                _ => continue,
            };
            if !defined_inside[arr.0 as usize] && matches!(hir.inst(arr).op, HirOp::GuardPackedDoubleArr { .. }) {
                let (writable, users) = arrays.entry(arr).or_insert((false, Vec::new()));
                *writable |= write;
                users.push(id);
            }
        }
    }
    if arrays.is_empty() || std::env::var_os("IBEX_JIT_NO_DOUBLE_STORAGE").is_some() {
        return;
    }
    for (arr, (writable, users)) in arrays {
        let storage = hir.emit(hir.blocks[pre].id, hir.deopts[deopt as usize].bc_pc, RAW_PTR,
            HirOp::GuardDoubleStorage { arr, writable, deopt });
        for id in users {
            match &mut hir.insts[id.0 as usize].op {
                HirOp::LoadPackedDoubleElem { arr, .. } | HirOp::StorePackedDoubleElem { arr, .. } => *arr = storage,
                _ => unreachable!(),
            }
        }
    }
}

/// Bind the backing storage at an existing length read for a read-only
/// single-block loop. A failed storage guard replays that length read.
/// @ref LLP 0032.001#2.1 — guard stable value-array storage at its length read
pub(crate) fn specialize_ref_storage(hir: &mut HirFunction, despec: &[u32]) {
    if !hir
        .insts
        .iter()
        .any(|i| !i.dead && matches!(i.op, HirOp::LoadArrayRef { .. }))
    {
        return;
    }
    let mut changed = false;
    for bi in 1..hir.blocks.len() {
        let b = &hir.blocks[bi];
        if !matches!(b.term, crate::hir::Terminator::Branch {
            then_bb, then_backedge: true, else_backedge: false, ..
        } if then_bb == b.id)
            || b.preds.len() != 2
            || b.insts
                .iter()
                .any(|i| !hir.insts[i.0 as usize].op.effect().is_pure_for_gvn())
        {
            continue;
        }
        let Some(&pre) = b.preds.iter().find(|&&id| id != b.id) else {
            continue;
        };
        let p = &hir.blocks[pre.0 as usize];
        let Some((pos, length)) = p
            .insts
            .iter()
            .enumerate()
            .rev()
            .map(|(pos, i)| (pos, &hir.insts[i.0 as usize]))
            .find(|(_, i)| !i.op.effect().is_pure_for_gvn())
        else {
            continue;
        };
        let HirOp::GetLength { obj, deopt } = length.op else {
            continue;
        };
        if despec.contains(&length.bc_pc) || !b.insts.iter().any(|i| {
            matches!(hir.insts[i.0 as usize].op, HirOp::LoadArrayRef { arr, .. } if arr == obj)
        }) { continue; }
        // Preserve the old tagged length in all snapshots and outgoing
        // edges. Expose a bounded integer to the induction variable pass.
        let (pc, id, v) = (length.bc_pc, length.id, length.val);
        let storage = hir.emit(pre, pc, RAW_PTR, HirOp::GuardRefStorage { val: obj, deopt });
        let len = hir.emit(
            pre,
            pc,
            ValueType::i32_range(0, i32::MAX - 64),
            HirOp::ArrOrTaLen(storage),
        );
        let fval = hir.emit(pre, pc, ValueType::UNBOXED_F64, HirOp::I32ToF64(len));
        hir.insts[id.0 as usize].op = HirOp::BoxF64(fval);
        let ids = &mut hir.blocks[pre.0 as usize].insts;
        ids[pos..].rotate_right(3);
        for &u in &ids[pos + 4..] {
            let ins = &mut hir.insts[u.0 as usize];
            if matches!(ins.op, HirOp::GuardNum { val, .. } if val == v) {
                ins.op = HirOp::I32ToF64(len);
            }
        }
        for &u in &hir.blocks[bi].insts {
            if let HirOp::LoadArrayRef { arr, .. } = &mut hir.insts[u.0 as usize].op
                && *arr == obj
            {
                *arr = storage;
            }
        }
        changed = true;
    }
    if changed {
        hir.recompute_preds();
        let (idom, _) = crate::prove::compute_dom_tree(hir);
        crate::prove_loops::narrow_counted_i32_loops(hir, &idom);
        crate::rules::eliminate_dead_insts(hir);
    }
}

/// A guarded array storage pointer exists only in read-only loops. Prove
/// both incoming indices against this storage's length. The storage guard
/// caps length at i32::MAX - 64, so the positive step cannot overflow.
/// @ref LLP 0032.001#2.1 — eliminate bounds checks on guarded storage
pub(crate) fn ref_index_in_bounds(hir: &HirFunction, storage: ValId, index: ValId) -> bool {
    use crate::hir::{CmpOp, IntBinOp, Terminator};
    let HirOp::BlockParam { block, idx } = hir.inst(index).op else {
        return false;
    };
    let header = &hir.blocks[block.0 as usize];
    let i = usize::from(idx);
    if block.0 == 0
        || header.params.get(i) != Some(&index)
        || header.preds.len() != 2
        || !header.preds.contains(&block)
        || hir.val_ty(index).repr != Repr::I32
        || !matches!(hir.inst(storage).op, HirOp::GuardRefStorage { .. })
    {
        return false;
    }
    let is_length = |v| matches!(hir.inst(v).op, HirOp::ArrOrTaLen(arr) if arr == storage);
    header.preds.iter().all(|&pred| {
        let Terminator::Branch {
            cond,
            then_bb,
            then_args,
            else_bb,
            ..
        } = &hir.blocks[pred.0 as usize].term
        else {
            return false;
        };
        if *then_bb != block || *else_bb == block {
            return false;
        }
        let incoming = then_args[i];
        match hir.inst(*cond).op {
            HirOp::I32Cmp {
                op: CmpOp::Lt,
                a,
                b,
            } if pred == block => {
                a == incoming
                    && is_length(b)
                    && matches!(hir.inst(a).op, HirOp::I32Bin { op: IntBinOp::Add, a, b }
                        if a == index && matches!(hir.inst(b).op, HirOp::ConstI32(1..=64)))
            }
            HirOp::F64Cmp { op: CmpOp::Lt, a, b }
            | HirOp::F64Cmp { op: CmpOp::Gt, a: b, b: a } if pred != block => {
                matches!(hir.inst(a).op, HirOp::ConstF64(0))
                    && matches!(hir.inst(incoming).op, HirOp::ConstI32(0))
                    && matches!(hir.inst(b).op, HirOp::I32ToF64(len) if is_length(len))
            }
            _ => false,
        }
    })
}

/// Replace repeated checked numeric reads and a final integer overwrite.
/// Within the block, no intervening call, write or collection may change
/// the backing, invalidate the checked slot or make a repeated read observable.
/// @ref LLP 0032.003#2.2 — turn a numeric read/modify/write into a checked overwrite.
pub(crate) fn specialize_integer_updates(hir: &mut HirFunction, despec: &[u32]) {
    use crate::hir::HirOp::*;
    fn original_key(h: &HirFunction, key: ValId) -> ValId {
        if let BoxF64(f) = h.inst(key).op && let GuardNum { val, .. } = h.inst(f).op {
            return val;
        }
        key
    }
    let mut replace = Vec::new();
    for bi in 0..hir.blocks.len() {
        let block = &hir.blocks[bi];
        let Some(pos) = block.insts.iter().rposition(|id| !hir.insts[id.0 as usize].op.effect().is_pure_for_gvn()) else { continue };
        let end = block.insts[pos];
        let store = &hir.insts[end.0 as usize];
        let PutByVal { obj: receiver, key, val, deopt: exit } = store.op else { continue };
        let BoxF64(f) = hir.inst(val).op else { continue };
        let I32ToF64(value) = hir.inst(f).op else { continue };
        if hir.val_ty(value).repr != Repr::I32 || despec.contains(&store.bc_pc)
            || std::env::var_os("IBEX_JIT_NO_INTEGER_UPDATES").is_some() { continue; }
        let target = (receiver, original_key(hir, key));
        let mut reads = 0;
        let mut found = false;
        for pair in block.insts[..=pos].windows(2) {
            let ins = &hir.insts[pair[0].0 as usize];
            if let GetByVal { obj, key, can_speculate: true, .. } = ins.op
                && !despec.contains(&ins.bc_pc)
                && matches!(hir.insts[pair[1].0 as usize].op, GuardNum { val, .. } if val == ins.val)
            {
                reads += 1;
                found |= (obj, original_key(hir, key)) == target;
            } else if !ins.op.effect().is_pure_for_gvn() {
                reads = 0;
                break;
            }
        }
        if !(2..=8).contains(&reads) || !found { continue; }

        let bb = block.id;
        let mut backings = std::collections::BTreeMap::new();
        let mut numbers = std::collections::BTreeMap::new();
        let ids = std::mem::take(&mut hir.blocks[bi].insts);
        for id in ids {
            let ix = id.0 as usize;
            let pc = hir.insts[ix].bc_pc;
            if let GetByVal { obj, key, deopt, .. } = hir.insts[ix].op {
                let key = original_key(hir, key);
                let arr = *backings.entry(obj).or_insert_with(|| {
                    hir.emit(bb, pc, RAW_PTR, GuardNumericStorage { arr: obj, writable: obj == receiver, deopt })
                });
                let (_, number) = numbers.entry((obj, key)).or_insert_with(|| {
                    let idx = crate::build_calls::unbox_index(hir, bb, pc, key, deopt);
                    let number = hir.emit(bb, pc, ValueType::UNBOXED_F64, LoadNumericElem { arr, idx, deopt });
                    (idx, number)
                });
                hir.insts[ix].op = BoxF64(*number);
                hir.insts[ix].ty = ValueType::TAGGED_NUMBER;
            } else if id == end {
                hir.insts[ix].op = StoreIntegerElem {
                    arr: backings[&receiver], idx: numbers[&target].0, val: value, deopt: exit,
                };
            }
            hir.blocks[bi].insts.push(id);
        }
        // Reusing the loaded number can uncover identical conversions.
        // Fold them locally while the first check still dominates the rest.
        replace.resize(hir.val_to_inst.len(), None);
        let mut conversions = std::collections::BTreeMap::new();
        for id in &hir.blocks[bi].insts {
            let ins = &hir.insts[id.0 as usize];
            let out = ins.val;
            let (kind, input) = match ins.op {
                GuardNum { val, .. } => (0, val),
                F64ToI32(val) => (1, val),
                I32ToF64(val) => (2, val),
                _ => continue,
            };
            let input = replace[input.0 as usize].unwrap_or(input);
            let earlier = if kind == 0 && let BoxF64(f) = hir.inst(input).op {
                f
            } else {
                *conversions.entry((kind, input)).or_insert(out)
            };
            if earlier != out {
                replace[out.0 as usize] = Some(earlier);
                hir.insts[id.0 as usize].dead = true;
            }
        }
    }
    if !replace.is_empty() {
        crate::rules::apply_replacements(hir, &replace);
        crate::rules::eliminate_dead_insts(hir);
        bind_integer_loop(hir);
    }
    products::repeated_reads(hir, despec);
}

/// @ref LLP 0032.003#2.2 — reuse checked input arrays until the next observable effect.
fn bind_integer_loop(hir: &mut HirFunction) {
    use crate::hir::{HirOp::*, Terminator};
    if hir.entry_bc_pc != 0
        || !hir.blocks[0].preds.is_empty()
        || std::env::var_os("IBEX_JIT_NO_INTEGER_LOOP").is_some()
    {
        return;
    }
    let entry = &hir.blocks[0];
    let Terminator::Jump {
        target,
        is_backedge: false,
        ..
    } = entry.term
    else {
        return;
    };
    let header = &hir.blocks[target.0 as usize];
    let Terminator::Branch {
        then_bb,
        then_backedge: true,
        else_backedge: false,
        ..
    } = header.term
    else {
        return;
    };
    let body = &hir.blocks[then_bb.0 as usize];
    if !matches!(body.term, Terminator::Jump{target:t, is_backedge:false,..} if t==target)
        || body.preds != [target]
        || header.preds.len() != 2
        || !header.preds.contains(&entry.id)
        || !header.preds.contains(&body.id)
    {
        return;
    }
    // A prior live guard carries the complete bytecode frame. Do not
    // reconstruct it from loop parameters after invariant elimination.
    let Some(exit) = entry
        .insts
        .iter()
        .rev()
        .map(|id| &hir.insts[id.0 as usize])
        .filter(|i| !i.dead)
        .take_while(|i| i.op.effect().is_pure_for_gvn())
        .find_map(|i| {
            if let GuardNum { deopt, .. } = i.op {
                Some(deopt)
            } else {
                None
            }
        })
    else {
        return;
    };
    // An in-bounds integer overwrite cannot collect, replace storage,
    // change its length or introduce a hole, even through an alias.
    let mut move_to_entry = Vec::new();
    for &id in header.insts.iter().chain(&body.insts) {
        let i = &hir.insts[id.0 as usize];
        if i.dead {
            continue;
        }
        match i.op {
            GuardNumericStorage { arr, .. }
                if entry.insts.contains(&hir.val_to_inst[arr.0 as usize]) =>
            {
                move_to_entry.push(id)
            }
            StoreIntegerElem { .. } => {}
            _ if i.op.effect().is_pure_for_gvn() => {}
            _ => return,
        }
    }
    if move_to_entry.is_empty() {
        return;
    }
    let body = body.id.0 as usize;
    narrow_sums(hir, body);
    for &id in &move_to_entry {
        let GuardNumericStorage { deopt, .. } = &mut hir.insts[id.0 as usize].op else {
            unreachable!()
        };
        *deopt = exit;
    }
    hir.blocks[body]
        .insts
        .retain(|i| !move_to_entry.contains(i));
    hir.blocks[target.0 as usize]
        .insts
        .retain(|i| !move_to_entry.contains(i));
    hir.blocks[0].insts.extend(move_to_entry);
    crate::rules::guard_numeric_entry_inputs(hir, Some(exit));
    crate::rules::run_rules(hir);
    if std::env::var_os("IBEX_JIT_NO_INTEGER_INDEX").is_none() {
        narrow_indices(hir, body, target.0 as usize, exit);
        products::lower(hir, body, exit);
    }
}

// The entry guard preserves the sign of zero. On every subsequent edge,
// the checked array read proves 0 <= i < length <= i32::MAX before i+1.
// Restrict the two loop parameters to this recurrence and its index check.
fn narrow_indices(hir: &mut HirFunction, body: usize, header: usize, deopt: u32) {
    use crate::hir::{HirOp::*, IntBinOp, NumBinOp, Terminator};
    let (uses, terms) = hir.value_use_counts();
    let mut replace = vec![None; hir.val_to_inst.len()];
    let mut one = None;
    let Terminator::Branch { then_args, .. } = &hir.blocks[header].term else {
        return;
    };
    let mut position = vec![None; hir.val_to_inst.len()];
    for (qi, &v) in then_args.iter().enumerate() {
        position[v.0 as usize] = Some(qi);
    }
    // Record a proof only at an addition preceded by a live, checked
    // element read. One forward walk covers every candidate induction.
    let mut checked = vec![None; hir.val_to_inst.len()];
    let mut proof = vec![None; hir.val_to_inst.len()];
    for &id in &hir.blocks[body].insts {
        let ins = &hir.insts[id.0 as usize];
        if ins.dead {
            continue;
        }
        match ins.op {
            LoadNumericElem { idx, .. } => {
                if let GuardIndex { val, .. } = hir.inst(idx).op {
                    checked[val.0 as usize] = Some(idx);
                }
            }
            F64Bin { op: NumBinOp::Add, a, .. } => proof[ins.val.0 as usize] = checked[a.0 as usize],
            _ => {}
        }
    }
    for pi in 0..hir.blocks[header].params.len() {
        let h = hir.blocks[header].params[pi];
        if uses[h.0 as usize] != 0 || terms[h.0 as usize] != 1 || hir.val_ty(h).repr != Repr::F64 {
            continue;
        }
        let Some(qi) = position[h.0 as usize] else {
            continue;
        };
        let b = hir.blocks[body].params[qi];
        if uses[b.0 as usize] != 2 || terms[b.0 as usize] != 0 {
            continue;
        }
        let Terminator::Jump { args, .. } = &hir.blocks[body].term else {
            continue;
        };
        let next = args[pi];
        if uses[next.0 as usize] != 0 || terms[next.0 as usize] != 1 {
            continue;
        }
        let F64Bin {
            op: NumBinOp::Add,
            a,
            b: k,
        } = hir.inst(next).op
        else {
            continue;
        };
        if a != b || !matches!(hir.inst(k).op,ConstF64(bits) if bits==1f64.to_bits()) {
            continue;
        }
        let Some(idx) = proof[next.0 as usize] else {
            continue;
        };
        let Terminator::Jump { args, .. } = &hir.blocks[0].term else {
            continue;
        };
        let initial = args[pi];
        let pc = hir.deopts[deopt as usize].bc_pc;
        let entry = hir.blocks[0].id;
        let v = hir.emit(
            entry,
            pc,
            ValueType::UNBOXED_I32,
            GuardExactI32 {
                val: initial,
                deopt,
            },
        );
        let k =
            *one.get_or_insert_with(|| hir.emit(entry, pc, ValueType::UNBOXED_I32, ConstI32(1)));
        let Terminator::Jump { args, .. } = &mut hir.blocks[0].term else {
            unreachable!()
        };
        args[pi] = v;
        hir.blocks[header].param_types[pi] = ValueType::UNBOXED_I32;
        hir.blocks[body].param_types[qi] = ValueType::UNBOXED_I32;
        for val in [h, b, next] {
            let ix = hir.inst(val).id.0 as usize;
            hir.insts[ix].ty = ValueType::UNBOXED_I32;
        }
        let ix = hir.inst(next).id.0 as usize;
        hir.insts[ix].op = I32Bin {
            op: IntBinOp::Add,
            a: b,
            b: k,
        };
        let ix = hir.inst(idx).id.0 as usize;
        hir.insts[ix].dead = true;
        replace[idx.0 as usize] = Some(b);
    }
    if one.is_some() {
        replace.resize(hir.val_to_inst.len(), None);
        crate::rules::apply_replacements(hir, &replace);
        crate::rules::eliminate_dead_insts(hir);
    }
}


// @ref LLP 0032.003#2.2 — keep an index in integer registers when
// the only arithmetic is +1 and a checked load bounds every iteration.
pub(crate) fn narrow_double_indices(hir: &mut HirFunction) {
    use crate::hir::{HirOp::*, IntBinOp, NumBinOp, Terminator};
    if !hir
        .insts
        .iter()
        .any(|i| !i.dead && matches!(i.op, GuardDoubleStorage { .. }))
        || std::env::var_os("IBEX_JIT_NO_DOUBLE_INDEX").is_some()
    {
        return;
    }
    let (uses, terms) = hir.value_use_counts();
    let mut replace = vec![None; uses.len()];
    let mut changed = false;
    for header in 1..hir.blocks.len() {
        let block = &hir.blocks[header];
        let [a, b] = block.preds[..] else { continue };
        let Terminator::Branch {
            then_bb,
            else_bb,
            then_backedge: false,
            else_backedge: false,
            ..
        } = block.term
        else {
            continue;
        };
        let (pre, body) = if a == then_bb || a == else_bb {
            (b, a)
        } else if b == then_bb || b == else_bb {
            (a, b)
        } else {
            continue;
        };
        let entry = &hir.blocks[pre.0 as usize];
        let back = &hir.blocks[body.0 as usize];
        if pre == body
            || back.preds != [block.id]
            || !back.params.is_empty()
            || !matches!(entry.term, Terminator::Jump { target, is_backedge: false, .. } if target == block.id)
            || !matches!(back.term, Terminator::Jump { target, is_backedge: true, .. } if target == block.id)
        {
            continue;
        }
        let Some(deopt) = entry
            .insts
            .iter()
            .rev()
            .map(|id| &hir.insts[id.0 as usize])
            .filter(|i| !i.dead)
            .take_while(|i| i.op.effect().is_pure_for_gvn())
            .find_map(|i| match i.op {
                GuardDoubleStorage { deopt, .. } => Some(deopt),
                _ => None,
            })
        else {
            continue;
        };
        // One in-bounds load must either precede the increment or consume
        // its result before the next iteration. Keep every bounds check.
        let mut loads = std::collections::HashMap::new();
        let mut steps = std::collections::HashMap::new();
        for (pos, &id) in back.insts.iter().enumerate() {
            let ins = &hir.insts[id.0 as usize];
            if ins.dead {
                continue;
            }
            match ins.op {
                LoadPackedDoubleElem { arr, idx, .. }
                    if matches!(hir.inst(arr).op, GuardDoubleStorage { .. }) =>
                {
                    if let GuardIndex { val, .. } = hir.inst(idx).op {
                        loads.entry(val).or_insert((idx, pos));
                    }
                }
                F64Bin {
                    op: NumBinOp::Add,
                    a,
                    b,
                } if matches!(hir.inst(b).op, ConstF64(bits) if bits == 1f64.to_bits()) => {
                    steps.insert(ins.val, (a, pos));
                }
                _ => {}
            }
        }
        if loads.is_empty() || steps.is_empty() {
            continue;
        }
        let pc = hir.deopts[deopt as usize].bc_pc;
        let mut one = None;
        for pi in 0..hir.blocks[header].params.len() {
            let h = hir.blocks[header].params[pi];
            let Terminator::Jump { ref args, .. } = hir.blocks[body.0 as usize].term else {
                unreachable!()
            };
            let next = args[pi];
            let Some(&(base, pos)) = steps.get(&next) else {
                continue;
            };
            if h != base
                || terms[h.0 as usize] != 0
                || terms[next.0 as usize] != 1
                || hir.val_ty(h).repr != Repr::F64
            {
                continue;
            }
            let old = loads.get(&h);
            let new = loads.get(&next);
            if uses[h.0 as usize] != 1 + u32::from(old.is_some())
                || uses[next.0 as usize] != u32::from(new.is_some())
                || !(old.is_some_and(|&(_, at)| at < pos) || new.is_some())
            {
                continue;
            }
            let Terminator::Jump { ref args, .. } = hir.blocks[pre.0 as usize].term else {
                unreachable!()
            };
            let initial = args[pi];
            let seed = hir.emit(
                pre,
                pc,
                ValueType::UNBOXED_I32,
                GuardExactI32 {
                    val: initial,
                    deopt,
                },
            );
            let one =
                *one.get_or_insert_with(|| hir.emit(pre, pc, ValueType::UNBOXED_I32, ConstI32(1)));
            let Terminator::Jump { ref mut args, .. } = hir.blocks[pre.0 as usize].term else {
                unreachable!()
            };
            args[pi] = seed;
            hir.blocks[header].param_types[pi] = ValueType::UNBOXED_I32;
            for (val, guard) in [(h, old), (next, new)] {
                let ix = hir.inst(val).id.0 as usize;
                hir.insts[ix].ty = ValueType::UNBOXED_I32;
                if let Some(&(g, _)) = guard {
                    let ix = hir.inst(g).id.0 as usize;
                    hir.insts[ix].dead = true;
                    replace[g.0 as usize] = Some(val);
                }
            }
            let ix = hir.inst(next).id.0 as usize;
            hir.insts[ix].op = I32Bin {
                op: IntBinOp::Add,
                a: h,
                b: one,
            };
            changed = true;
        }
    }
    if changed {
        crate::rules::apply_replacements(hir, &replace);
        crate::rules::eliminate_dead_insts(hir);
    }
}

// Two values shifted right by at least one bit have a sum in i32,
// including the two most negative halves. Neither input can be negative zero.
fn narrow_sums(hir: &mut HirFunction, body: usize) {
    use crate::hir::{HirOp::*, IntBinOp, NumBinOp};
    fn half(h: &HirFunction, n: ValId) -> Option<ValId> {
        let I32ToF64(x) = h.inst(n).op else {
            return None;
        };
        let I32Bin { op, b, .. } = h.inst(x).op else {
            return None;
        };
        let ConstI32(k) = h.inst(b).op else {
            return None;
        };
        match op {
            IntBinOp::Shr if (k & 31) >= 1 => Some(x),
            IntBinOp::UShr if (k & 31) >= 2 => Some(x),
            IntBinOp::BitAnd if (0..=i32::MAX / 2).contains(&k) => Some(x),
            _ => None,
        }
    }
    let bb = hir.blocks[body].id;
    let ids = std::mem::take(&mut hir.blocks[body].insts);
    for id in ids {
        let ix = id.0 as usize;
        let ins = &hir.insts[ix];
        if let F64Bin {
            op: NumBinOp::Add,
            a,
            b,
        } = ins.op
            && let (Some(a), Some(b)) = (half(hir, a), half(hir, b))
        {
            let z = hir.emit(
                bb,
                ins.bc_pc,
                ValueType::UNBOXED_I32,
                I32Bin {
                    op: IntBinOp::Add,
                    a,
                    b,
                },
            );
            hir.insts[ix].op = I32ToF64(z);
        }
        hir.blocks[body].insts.push(id);
    }
}

/// @ref LLP 0032.001#2.1 — keep guarded fields in integer form through bit tests.
pub(crate) fn integer_fields(hir: &mut HirFunction) {
    use crate::hir::{CmpOp, HirOp::*, IntBinOp::*};
    if !hir.guarded_method_update
        && !hir.insts.iter().any(|i| {
            !i.dead
                && matches!(
                    i.op,
                    I32Bin {
                        op: BitAnd | BitOr | BitXor,
                        ..
                    }
                )
        })
    {
        return;
    }
    if std::env::var_os("IBEX_JIT_NO_INTEGER_FIELDS").is_some() {
        return;
    }
    let mut wanted = vec![false; hir.val_to_inst.len()];
    for ins in hir.insts.iter().filter(|i| !i.dead) {
        match ins.op {
            I32Bin {
                op: BitAnd | BitOr | BitXor,
                a,
                b,
            } => {
                for input in [a, b] {
                    if let F64ToI32(n) = hir.inst(input).op {
                        wanted[n.0 as usize] = true;
                    }
                }
            }
            F64Cmp {
                op: CmpOp::Eq | CmpOp::Neq,
                a,
                b,
            } if hir.guarded_method_update => {
                wanted[a.0 as usize] = true;
                wanted[b.0 as usize] = true;
            }
            _ => {}
        }
    }
    // @ref LLP 0032.001#2.1 — keep the other side of a numeric
    // comparison in the integer domain when a bitwise use predicts it.
    if std::env::var_os("IBEX_JIT_NO_PREDICATE_FIELDS").is_none() {
        for ins in hir.insts.iter().filter(|i| !i.dead) {
            if let F64Cmp { op: CmpOp::Eq | CmpOp::Neq, a, b } = ins.op
                && (wanted[a.0 as usize] || wanted[b.0 as usize])
            {
                wanted[a.0 as usize] = true;
                wanted[b.0 as usize] = true;
            }
        }
    }
    if !wanted.contains(&true) {
        return;
    }
    let (uses, term_uses) = hir.value_use_counts();
    let mut changed = false;
    for block in &hir.blocks {
        for (pos, &id) in block.insts.iter().enumerate() {
            let ins = &hir.insts[id.0 as usize];
            if ins.dead || !wanted[ins.val.0 as usize] {
                continue;
            }
            let GuardNum { val, deopt: exit } = ins.op else {
                continue;
            };
            let v = val.0 as usize;
            if uses[v] != 1 || term_uses[v] != 0 {
                continue;
            }
            let (obj, slot, overflow) = match hir.inst(val).op {
                LoadObjSlot { obj, slot } => (obj, slot, false),
                LoadObjOverflowSlot { obj, ov_slot, .. } => (obj, ov_slot, true),
                _ => continue,
            };
            let GuardObjShape { deopt, .. } = hir.inst(obj).op else {
                continue;
            };
            // An inlined reader may guard its shape on the incoming edge.
            // Reuse that snapshot only if the numeric check shares the exit.
            let start = if deopt == exit { val } else { obj };
            if !block.insts[..pos]
                .iter()
                .rev()
                .take_while(|i| hir.insts[i.0 as usize].op.effect().is_pure_for_gvn())
                .any(|i| hir.insts[i.0 as usize].val == start)
            {
                continue;
            }
            let load = &mut hir.insts[hir.val_to_inst[v].0 as usize];
            load.ty = ValueType::UNBOXED_I32;
            load.op = LoadObjSlotI32 {
                obj,
                slot,
                overflow,
                deopt,
            };
            hir.insts[id.0 as usize].op = I32ToF64(val);
            changed = true;
        }
    }
    if !changed {
        return;
    }
    let mut substitute = vec![None; hir.val_to_inst.len()];
    for ix in 0..hir.insts.len() {
        let inst = &hir.insts[ix];
        if inst.dead {
            continue;
        }
        match inst.op {
            F64ToI32(n) => {
                if let I32ToF64(v) = hir.inst(n).op
                    && matches!(hir.inst(v).op, LoadObjSlotI32 { .. })
                {
                    substitute[inst.val.0 as usize] = Some(v);
                    hir.insts[ix].dead = true;
                }
            }
            F64Cmp { op, a, b } => {
                let I32ToF64(x) = hir.inst(a).op else {
                    continue;
                };
                if hir.val_ty(x).repr != Repr::I32 {
                    continue;
                }
                let y = match hir.inst(b).op {
                    I32ToF64(y) if hir.val_ty(y).repr == Repr::I32 => y,
                    ConstF64(0) if uses[b.0 as usize] == 1 && term_uses[b.0 as usize] == 0 => {
                        let c = &mut hir.insts[hir.val_to_inst[b.0 as usize].0 as usize];
                        c.op = ConstI32(0);
                        c.ty = ValueType::UNBOXED_I32;
                        b
                    }
                    _ => continue,
                };
                hir.insts[ix].op = I32Cmp { op, a: x, b: y };
            }
            _ => {}
        }
    }
    crate::rules::apply_replacements(hir, &substitute);
    // AND, OR and XOR of sign-extended small integers preserve their range.
    // Preserve the original overwrite exit and do not cross a call fuel charge.
    if std::env::var_os("IBEX_JIT_NO_INTEGER_FIELD_STORES").is_none() {
        for block in &hir.blocks {
            for (pos, &id) in block.insts.iter().enumerate() {
                let ins = &hir.insts[id.0 as usize];
                let StoreObjSlot {
                    obj,
                    slot,
                    val,
                    deopt,
                } = ins.op
                else {
                    continue;
                };
                let BoxF64(n) = hir.inst(val).op else {
                    continue;
                };
                let I32ToF64(bits) = hir.inst(n).op else {
                    continue;
                };
                let I32Bin {
                    op: BitAnd | BitOr | BitXor,
                    a,
                    b,
                } = hir.inst(bits).op
                else {
                    continue;
                };
                if !matches!(hir.inst(a).op, LoadObjSlotI32 { obj:o, slot:s, overflow:false, .. }
                    if o == obj && s == slot)
                    || !matches!(hir.inst(b).op, LoadObjSlotI32 { .. })
                {
                    continue;
                }
                if !block.insts[..pos]
                    .iter()
                    .rev()
                    .take_while(|i| hir.insts[i.0 as usize].op.effect().is_pure_for_gvn())
                    .any(|i| hir.insts[i.0 as usize].val == a)
                {
                    continue;
                }
                hir.insts[id.0 as usize].op = StoreObjSlotI32 {
                    obj,
                    slot,
                    val: bits,
                    deopt,
                };
            }
        }
    }
    crate::rules::eliminate_dead_insts(hir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{DeoptState, Terminator};

    #[test]
    fn shifted_shapes_share_only_within_a_read_only_region() {
        for (branch, tick, shifts, count) in [
            (false, false, [1, 1], 1),
            (false, false, [1, 2], 2),
            (false, true, [1, 1], 2),
            (true, false, [1, 1], 1),
            (true, false, [1, 2], 2),
            (true, true, [1, 1], 2),
        ] {
            let mut hir = HirFunction::new(0, 1, 0);
            let mut block = hir.new_block(0);
            let obj = hir.emit(block, 0, ValueType::ANY_TAGGED, HirOp::EntryReg(0));
            let mut result = obj;
            for (slot, shift) in shifts.into_iter().enumerate() {
                let pc = slot as u32 + 1;
                let deopt = hir.add_deopt(DeoptState {
                    bc_pc: pc,
                    reg_map: vec![(0, obj)],
                });
                // The second read is reached either directly or via an
                // optional fuel check. Both incoming paths must agree.
                let mut middle = block;
                if slot == 1 && branch {
                    middle = hir.new_block(pc);
                    let join = hir.new_block(pc);
                    let cond = hir.emit(block, pc, ValueType::UNBOXED_BOOL, HirOp::ToTruthy(obj));
                    hir.blocks[0].term = Terminator::Branch {
                        cond,
                        then_bb: middle,
                        then_args: vec![],
                        then_backedge: false,
                        else_bb: join,
                        else_args: vec![],
                        else_backedge: false,
                    };
                    hir.blocks[1].term = Terminator::Jump {
                        target: join,
                        args: vec![],
                        is_backedge: false,
                    };
                    block = join;
                }
                if slot == 1 && tick {
                    hir.emit(
                        middle,
                        pc,
                        ValueType::VOID,
                        HirOp::ChargeCallFuel { count: 1, deopt },
                    );
                }
                let op = HirOp::LoadObjSlotPoly {
                    obj,
                    slots: crate::hir::InlineSlots([
                        (41, slot as u16),
                        (53, slot as u16 + shift),
                        (0, 0),
                        (0, 0),
                    ]),
                    deopt,
                };
                let val = hir.emit(block, pc, ValueType::ANY_TAGGED, op);
                result = hir.emit(
                    block,
                    pc,
                    ValueType::UNBOXED_F64,
                    HirOp::GuardNum { val, deopt },
                );
            }
            hir.blocks[block.0 as usize].term = Terminator::Return(result);
            fuse_poly_slots(&mut hir);
            crate::check::check_hir(&hir).unwrap();
            let guards: Vec<_> = hir
                .insts
                .iter()
                .filter_map(|ins| match ins.op {
                    HirOp::GuardInlineSlots { last, .. } => Some(last),
                    _ => None,
                })
                .collect();
            assert_eq!(guards.len(), count);
            assert_eq!(guards.last(), Some(&1));
        }
    }

    #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
    #[test]
    fn numeric_slot_miss_replays_only_the_original_access() {
        use ibex_compile::{CompileOptions, compile_source};
        use ibex_vm::{Vm, VmConfig};
        let src = r#"
            const values = [];
            for (let i = 0; i < 41; ++i) {
                const k = i % SHAPES;
                if (k === 0) values.push({x:i, y:i+1, z:i+2});
                if (k === 1) values.push({a:1, x:i, y:i+1, z:i+2});
                if (k === 2) values.push({a:1, b:2, x:i, y:i+1, z:i+2});
                if (k === 3) values.push({z:i+2, x:i, y:i+1});
            }
            function dot(o) { return o.x * o.y + o.z * o.x; }
            function sum() {
                let s = 0;
                for (let i = 0; i < values.length; i++) s += dot(values[i]);
                return s;
            }
            for (let i = 0; i < 30; i++) sum();
            let hits = 0;
            values[25].z = {valueOf(){ hits++; return 0.25; }};
            globalThis.result = sum() + hits * 100000;
        "#;
        for n in 2..=4 {
            let src = src.replace("SHAPES", &n.to_string());
            let bc = compile_source(&src, &CompileOptions::default()).unwrap();
            let run = |jit| {
                let mut vm = Vm::new(VmConfig::default()).unwrap();
                if jit {
                    crate::driver_jit::install_runtime_jit(
                        &mut vm,
                        crate::CompileConfig::default(),
                        4,
                    );
                }
                vm.run_module(bc.clone()).unwrap();
                if jit {
                    assert!(crate::driver_jit::runtime_jit_stats(&vm).unwrap().0 > 0);
                }
                (vm.get_global("result").as_f64(), vm.fuel_spent())
            };
            let expected = run(false);
            assert!(
                expected
                    .0
                    .is_some_and(|x| (100000.0..200000.0).contains(&x))
            );
            assert_eq!(run(true), expected);
        }
    }
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn guarded_storage_replays_holes_and_preserves_step_fuel() {
    check_guarded_storage("", false);
    check_guarded_storage("if (i < n)", true);
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
fn check_guarded_storage(entry: &str, in_bounds: bool) {
    let src = r#"
        "use strict";
        const rows = new Array(73).fill({x:4, y:5});

        function sum() {
            let s = 0;
            for (let r = 0; r < 2; r++) {
                let i = 0; const n = rows.length;
                ENTRY do { const v = rows[i]; s += v.x * v.y; } while (++i < n);
            }
            return s;
        }
        let total = 0;
        for (let i = 0; i < 30; i++) total += sum();
        let hits = 0;
        delete rows[57];
        Object.defineProperty(Array.prototype, 57, {
            get() { ++hits; return {x: 2, y: 7}; }, configurable: true
        });
        globalThis.result = total + sum() + hits * 100000;
    "#;
    check_storage_case(&src.replace("ENTRY", entry), 290508.0, move |hir| {
        hir.insts.iter().any(|i| {
            matches!(i.op, HirOp::LoadArrayRef { arr, idx, .. }
                if hir.val_ty(arr).repr == Repr::RawPtr && hir.val_ty(idx).repr == Repr::I32
                && ref_index_in_bounds(hir, arr, idx) == in_bounds)
        })
    });
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn integer_updates_replay_aliases_overflow_holes_and_frozen_arrays() {
    let src = r#"
        "use strict";
        function mix(left, right, i, j, count) {
            const a = left.src, b = right.dst;
            while (--count >= 0) {
                let v = (a[i] & 15) + (a[i++] >> 4) + b[j];
                b[j++] = v | 0;
            }
        }
        const a = [1, 2.25, 3], b = [0, 0, 0];
        for (let r = 0; r < 30; r++) mix({src:a}, {dst:b}, 0, 0, 3);
        const c = [{}, 268435455, 7];
        c[0] = 1;
        mix({src:c}, {dst:c}, 0, 0, 3);
        let hits = 0;
        delete a[1];
        Object.defineProperty(Array.prototype, 1, {
            get() { ++hits; return 4; }, configurable: true
        });
        mix({src:a}, {dst:b}, 0, 0, 3);
        Object.freeze(b);
        try { mix({src:a}, {dst:b}, 0, 0, 1); } catch (e) { hits += 10; }
        globalThis.result = b[0] + b[1] + b[2] + c[0] + c[1] + c[2] + hits * 10000;
    "#;
    check_storage_case(src, 285332889.0, |hir| {
        let ops = || hir.insts.iter().filter(|i| !i.dead).map(|i| &i.op);
        ops().filter(|op| matches!(op, HirOp::LoadNumericElem { .. })).count() == 2
            && ops().filter(|op| matches!(op, HirOp::F64ToI32(v)
                if matches!(hir.inst(*v).op, HirOp::LoadNumericElem { .. }))).count() == 1
            && ops().any(|op| matches!(op, HirOp::StoreIntegerElem { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn integer_induction_replays_from_entry_or_the_failing_access() {
    let src = r#"
        "use strict";
        function update(left, right, i, j, count, factor) {
            const a = left.src, b = right.dst, bias = factor >> 33;
            let v = 0;
            while (--count >= 0) {
                v = (a[i] >> 33) + bias;
                i++;
                const next = v + b[j];
                b[j++] = next | 0;
            }
            return v;
        }
        const a = [8, 6, 2], b = [0, 0, 0];
        for (let r = 0; r < 40; r++) update({src:a}, {dst:b}, 0, 0, 3, 2);
        let hits = 0;
        const start = {valueOf() { ++hits; return 0; }};
        const z = update({src:[0]}, {dst:b}, -0, 0, 1, -1);
        const low = update({src:[-2147483648]}, {dst:[0]}, 0, 0, 1, -2147483648);
        update({src:a}, {dst:b}, start, 0, 2, 1);
        update({src:a}, {dst:Object.freeze([])}, 0, 0, 0, 1);
        const short = [6];
        const inherited = Object.create(Array.prototype);
        Object.defineProperty(inherited, 1, {get(){ ++hits; return 4; }});
        Object.setPrototypeOf(short, inherited);
        update({src:short}, {dst:b}, 0, 0, 2, 0);
        globalThis.result = hits + z + low / 2147483648 + b[0] + b[1] + b[2];
    "#;
    check_storage_case(src, 447.0, |hir| {
        let entry = || hir.blocks[0].insts.iter().map(|id| &hir.insts[id.0 as usize].op);
        entry().filter(|op| matches!(op, HirOp::GuardNumericStorage { .. })).count() == 2
            && entry().filter(|op| matches!(op, HirOp::GuardExactI32 { .. })).count() == 2
            && hir.insts.iter().any(|i| !i.dead && matches!(i.op,
                HirOp::I32Bin { op: crate::hir::IntBinOp::Add, a, b }
                if matches!(hir.inst(a).op, HirOp::I32Bin { .. })
                && matches!(hir.inst(b).op, HirOp::I32Bin { .. })))
    });
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn double_indices_replay_fractional_and_wide_keys_and_preserve_fuel() {
    let src = r#"
        function sample(a,b,start,n) {
            let s=0;
            for(let row=1; row<=2; row++) {
                let i=row*start, j=i-1;
                for(let k=1; k<=n; k++)
                    s += a[i] + b[++j] + a[++i];
            }
            return s;
        }
        const a=[1.25,2.5,3.75,4.5,5.25,6.125], b=[2.5,3.25,4.5,5.75,6.25,7.5];
        let total=0;
        for(let r=0;r<32;r++) total+=sample(a,b,1,3);
        total+=sample(a,a,-0,3);
        total+=sample(a,b,2147483647,0);
        let hits=0;
        for (const k of ["2147483647","2147483648","4294967294","4294967295","0.5","1.5"]) {
            Object.defineProperty(a,k,{get(){ hits++; return 3.125; }});
            Object.defineProperty(b,k,{get(){ hits++; return 4.25; }});
        }
        total+=sample(a,b,2147483647,1);
        total+=sample(a,b,0.5,1);
        globalThis.result=total+hits*10000;
    "#;
    check_storage_case(src, 92768.5, |hir| {
        hir.insts.iter().filter(|i| !i.dead && matches!(i.op, HirOp::GuardExactI32 { .. })).count() == 2
            && !hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::GuardIndex { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn compound_numeric_keys_retain_index_guards_and_object_coercions() {
    let src = r#"
        function add(a,start,n,x) {
            let i=start*1;
            for(let k=1; k<=n; k++) a[++i]+=x;
            return a[1];
        }
        function keyed(a,key) { a[key]+=0.5; }
        let a=[0.25,1.25,2.25,3.25], hits=0, value=2.5;
        for(let r=0;r<32;r++) {
            add(a,-0,3,0.5);
            keyed(a,{toString(){ hits++; return "0"; }});
        }
        Object.defineProperty(a,"1.5",{
            get(){ hits++; return value; }, set(v){ hits++; value=v; }
        });
        add(a,0.5,1,1.5);
        globalThis.result=hits*100+a[0]+a[1]+value;
    "#;
    check_storage_case(src, 3437.5, |hir| {
        hir.fn_id == 1
            && hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::StorePackedDoubleElem { .. }))
            && !hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::CallBuiltinOp { bid, .. }
                if bid == ibex_vm::builtin_ids::BuiltinId::ToPropertyKey as u16))
    });
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn preincrement_at_signed_max_replays_the_positive_key() {
    let src = r#"
        function sample(a, start, n) {
            let s=0;
            for (let row=1; row<=1; row++) {
                let i=row*start;
                for (let k=1; k<=n; k++) s+=a[++i];
            }
            return s;
        }
        const a=[1.25,2.5,3.75,4.5];
        a["-2147483648"]=999;
        let total=0;
        for (let r=0; r<32; r++) total+=sample(a,0,3);
        const value=sample(a,2147483647,1);
        globalThis.result=Number.isNaN(value) ? total : -1;
    "#;
    check_storage_case(src, 344.0, |hir| {
        hir.insts.iter().any(|i| !i.dead && matches!(i.op, HirOp::GuardExactI32 { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
#[test]
fn integer_fields_restore_boxed_values_and_replay_coercions() {
    // Fill the global inline slots to force the mask into overflow storage.
    let src = r#"
        "use strict";
        var a0=1,a1=1,a2=1,a3=1,a4=1,a5=1,a6=1,a7=1,a8=1,a9=1,a10=1,a11=1,a12=1;
        var mask=15;
        function bits(item) { item.flags = item.flags & mask; return item.flags; }
        const item = {flags:-7};
        let total = 0;
        for (let i=0; i<80; i++) total += bits(item);
        item.flags=-268435456;
        total += bits(item);
        item.flags=268435455;
        total += bits(item);
        item.flags=33.75;
        total += bits(item);
        item.flags=45;
        mask={valueOf(){total+=1000;return 3;}};
        const m=bits(item);
        total+=m;
        globalThis.result=total;
    "#;
    check_storage_case(src, 1737.0, |hir| {
        let ops = || hir.insts.iter().filter(|i| !i.dead).map(|i| &i.op);
        ops().any(|op| matches!(op, HirOp::LoadObjSlotI32 { overflow: true, .. }))
            && ops().any(|op| matches!(op, HirOp::StoreObjSlotI32 { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) fn check_storage_case(src: &str, result: f64, check: impl Fn(&HirFunction) -> bool + Copy + 'static) {
    use crate::{CompileConfig, compile_function_host_detailed, snapshot::FeedbackSnapshot};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    let bc = compile_source(src, &CompileOptions::default()).unwrap();
    let run = |jit| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: 83,
            ..VmConfig::default()
        })
        .unwrap();
        let compiled = Arc::new(AtomicBool::new(false));
        if jit {
            crate::driver_jit::install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            let mut hook = vm.jit_compile_hook.take().unwrap();
            let seen = compiled.clone();
            vm.jit_compile_hook = Some(Box::new(move |vm, mid, fid| {
                let snap = FeedbackSnapshot::capture_live(vm, mid, fid);
                let view = vm.modules[mid as usize].view();
                if let Ok((hir, _, _)) =
                    compile_function_host_detailed(&view, fid, &snap, CompileConfig::default())
                    && check(&hir)
                {
                    seen.store(true, Ordering::Relaxed);
                }
                hook(vm, mid, fid)
            }));
        }
        let mut fuel = Vec::new();
        let mut out = vm.run_module_stepped(bc.clone()).unwrap();
        while matches!(out, RunOutcome::OutOfFuel) {
            assert!(fuel.len() < 128);
            fuel.push(vm.fuel_spent());
            out = vm.resume_with_fuel(83).unwrap();
        }
        if jit {
            assert!(compiled.load(Ordering::Relaxed));
        }
        fuel.push(vm.fuel_spent());
        (vm.get_global("result").as_f64(), fuel)
    };
    let expected = run(false);
    assert_eq!(expected.0, Some(result));
    assert_eq!(run(true), expected);
}
