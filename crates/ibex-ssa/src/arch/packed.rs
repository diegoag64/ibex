//! @ref LLP 0032.001#2.3 — prove which intermediates a packed
//! update can omit on success. A miss runs the whole original sequence.
use crate::hir::{HirFunction, InstId, ValId};
use crate::lir::{LirFunction, Loc};
#[derive(Copy, Clone)]
pub(super) enum PackedPlace {
    Cell(u8),
    Overflow(ValId, u16),
}
pub(super) enum PackedOp {
    Byte(ValId),
    Transfer(u8, i32),
    Index(ValId),
    Add(i32, Option<ValId>),
}

// Count maps at live replay sites. Different instructions can share
// one map and eliminated instructions can leave unused maps behind.
pub(super) fn add_snapshots(h: &HirFunction, uses: &mut [u32]) {
    use crate::hir::Terminator;
    let snapshot = |d: u32, uses: &mut [u32]| {
        for &(_, v) in &h.deopts[d as usize].reg_map {
            uses[v.0 as usize] += 1;
        }
    };
    for inst in h.insts.iter().filter(|i| !i.dead) {
        if let Some(d) = crate::rules::inst_deopt_id(&inst.op) {
            snapshot(d, uses);
        }
    }
    for b in &h.blocks {
        if let Terminator::Deopt { deopt } = b.term {
            snapshot(deopt, uses);
        }
    }
}

// An omitted temporary has one consumer and can appear only in the
// snapshot of its own fallback instruction.
pub(super) fn window(
    hir: &HirFunction,
    lir: &LirFunction,
    uses: &[u32],
    terms: &[u32],
    ids: &[InstId],
) -> Option<(usize, PackedPlace, PackedOp)> {
    use crate::hir::{HirOp::*, NumBinOp};
    if uses.is_empty() {
        return None;
    }
    let local = |v: ValId, snapshot: Option<u32>| {
        let count = snapshot.map_or(0, |d| {
            hir.deopts[d as usize]
                .reg_map
                .iter()
                .filter(|(_, r)| *r == v)
                .count()
        });
        terms[v.0 as usize] == 0 && uses[v.0 as usize] == 1 + count as u32
    };
    let mut live = ids.iter().enumerate().filter_map(|(n, id)| {
        let i = &hir.insts[id.0 as usize];
        (!i.dead).then_some((n + 1, i))
    });
    let destination = |cell: ValId| {
        let Loc::RematUpval(uv) = lir.val_loc[cell.0 as usize] else {
            return None;
        };
        std::env::var_os("IBEX_JIT_NO_CELL_FLOW")
            .is_none()
            .then_some(uv)
    };
    let (_, read) = live.next()?;
    let place = match read.op {
        // @ref LLP 0032.001#2.3 — the guarded byte read produces 0..=255.
        // Keep the original integer live for any later comparisons.
        I32ToF64(code) if matches!(hir.inst(code).op, InlineStrCharCode { .. }) => {
            let (_, bx) = live.next()?;
            let (last, store) = live.next()?;
            let StoreCell { cell, val, deopt } = store.op else {
                return None;
            };
            if !matches!(bx.op, BoxF64(v) if v == read.val)
                || val != bx.val
                || !local(read.val, None)
                || !local(val, Some(deopt))
            {
                return None;
            }
            let place = PackedPlace::Cell(destination(cell)?);
            return Some((last, place, PackedOp::Byte(code)));
        }
        LoadCell(cell) => {
            let Loc::RematUpval(uv) = lir.val_loc[cell.0 as usize] else {
                return None;
            };
            if std::env::var_os("IBEX_JIT_NO_PACKED_CELLS").is_some() {
                return None;
            }
            PackedPlace::Cell(uv)
        }
        LoadObjOverflowSlot { obj, ov_slot, .. } => {
            let GuardObjShape { shape_id, .. } = hir.inst(obj).op else {
                return None;
            };
            hir.overflow_caps.get(&shape_id)?;
            PackedPlace::Overflow(obj, ov_slot)
        }
        _ => return None,
    };
    let (end, mut guard) = live.next()?;
    if let StoreCell { cell, val, deopt } = guard.op
        && matches!(place, PackedPlace::Cell(_))
        && val == read.val
        && local(val, Some(deopt))
    {
        return Some((end, place, PackedOp::Transfer(destination(cell)?, 0)));
    }
    let constant = if matches!(guard.op, ConstF64(_)) {
        let id = guard.val;
        guard = live.next()?.1;
        Some(id)
    } else {
        None
    };
    let GuardNum { val, deopt } = guard.op else {
        return None;
    };
    if val != read.val || !local(read.val, Some(deopt)) || !local(guard.val, None) {
        return None;
    }
    let (n, op) = live.next()?;
    if let GuardIndex { val, .. } = op.op {
        return (matches!(place, PackedPlace::Cell(_)) && constant.is_none() && val == guard.val)
            .then_some((n, place, PackedOp::Index(op.val)));
    }
    let F64Bin {
        op: NumBinOp::Add,
        a,
        b,
    } = op.op
    else {
        return None;
    };
    let ConstF64(bits) = hir.inst(b).op else {
        return None;
    };
    let delta = f64::from_bits(bits);
    if a != guard.val || delta != f64::from(delta as i16) || constant.is_some_and(|v| v != b) {
        return None;
    }
    let shared = constant.filter(|&v| !local(v, Some(deopt)));
    let (_, bx) = live.next()?;
    let (last, store) = live.next()?;
    let BoxF64(t) = bx.op else { return None };
    let delta = (delta as i32) << 3;
    let (val, deopt, action) = match (place, &store.op) {
        (PackedPlace::Cell(_), StoreCell { cell, val, deopt }) if shared.is_none() => {
            let action = if matches!(read.op, LoadCell(c) if c == *cell) {
                PackedOp::Add(delta, None)
            } else {
                PackedOp::Transfer(destination(*cell)?, delta)
            };
            (*val, *deopt, action)
        }
        (
            PackedPlace::Overflow(base, slot),
            StoreObjOverflowSlot {
                obj,
                ov_slot,
                val,
                deopt,
            },
        ) if base == *obj
            && slot == *ov_slot
            && std::env::var_os("IBEX_JIT_NO_PACKED_OVERFLOW").is_none() =>
        {
            (*val, *deopt, PackedOp::Add(delta, shared))
        }
        _ => return None,
    };
    (t == op.val && val == bx.val && local(op.val, Some(deopt)) && local(bx.val, Some(deopt)))
        .then_some((last, place, action))
}
