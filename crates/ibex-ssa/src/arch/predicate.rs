//! @ref LLP 0032.003#2.2 — prove the comparisons and their single exit
//! before either emitter keeps the inputs in the packed representation.
use super::x86_64_ring::{branch, forward, live};
use crate::hir::{
    CmpOp, HirFunction, HirInst,
    HirOp::*,
    IntBinOp,
    IntBinOp::{BitAnd, BitOr},
    Terminator, ValId,
};
use crate::lir::LirFunction;

pub(super) struct Test {
    pub(super) value: ValId,
    pub(super) slot: u16,
    pub(super) overflow: bool,
    pub(super) masked: bool,
    pub(super) op: CmpOp,
}

pub(super) struct Uses<'a> {
    pub(super) internal: &'a [u32],
    pub(super) edges: &'a [u32],
}

pub(super) struct Global {
    pub(super) shape: u32,
    pub(super) cap: u16,
    pub(super) exact: Option<u32>,
}

pub(super) struct Predicate {
    pub(super) receiver: ValId,
    pub(super) slot: u16,
    pub(super) global: Option<Global>,
    pub(super) left: Test,
    pub(super) right: Test,
    #[cfg(target_arch = "x86_64")]
    pub(super) result: ValId,
    #[cfg(target_arch = "x86_64")]
    pub(super) deopt: u32,
    pub(super) op: IntBinOp,
    pub(super) walk: Option<Walk>,
}

impl Uses<'_> {
    pub(super) fn private_uses(&self, v: ValId, n: u32) -> bool {
        self.internal[v.0 as usize] == n && self.edges[v.0 as usize] == 0
    }

    fn comparison<'a>(
        &self,
        it: &mut impl Iterator<Item = &'a HirInst>,
        x: ValId,
        base: ValId,
        exit: u32,
    ) -> Option<Test> {
        let y = it.next()?;
        let LoadObjSlotI32 {
            obj,
            slot,
            overflow,
            deopt,
        } = y.op
        else {
            return None;
        };
        if obj != base || deopt != exit || !self.private_uses(y.val, 1) {
            return None;
        }
        let mut cmp = it.next()?;
        let (left, right, masked) = if let I32Bin { op: BitAnd, a, b } = cmp.op {
            let zero = it.next()?;
            if !matches!(zero.op, ConstI32(0))
                || a != x
                || b != y.val
                || !self.private_uses(cmp.val, 1)
                || !self.private_uses(zero.val, 1)
            {
                return None;
            }
            let left = cmp.val;
            cmp = it.next()?;
            (left, zero.val, true)
        } else {
            (x, y.val, false)
        };
        let I32Cmp { op, a, b } = cmp.op else {
            return None;
        };
        if a != left || b != right || !self.private_uses(cmp.val, 1) {
            return None;
        }
        Some(Test {
            value: cmp.val,
            slot,
            overflow,
            op,
            masked,
        })
    }

    // The pair is pure, its inputs are checked at the same exit and
    // none of the eliminated values survive outside these two blocks.
    pub(super) fn select(
        &self,
        h: &HirFunction,
        bi: usize,
        lir: &LirFunction,
    ) -> Option<Predicate> {
        let first = &h.blocks[bi];
        if first.insts.len() < 3 || !first.params.is_empty() {
            return None;
        }
        let mut it = live(h, first).peekable();
        let x = it.next()?;
        let LoadObjSlotI32 {
            obj,
            slot,
            overflow: false,
            deopt,
        } = x.op
        else {
            return None;
        };
        let (base, global) = if matches!(it.peek()?.op, LoadGlobal) {
            let root = it.next()?;
            let guard = it.next()?;
            let GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                deopt: d,
            } = guard.op
            else {
                return None;
            };
            if val != root.val
                || d != deopt
                || !self.private_uses(root.val, 1)
                || !self.private_uses(guard.val, 2)
            {
                return None;
            }
            (
                guard.val,
                Some(Global {
                    shape: shape_id,
                    cap: min_inline_cap,
                    exact: h.overflow_caps.get(&shape_id).copied(),
                }),
            )
        } else {
            (obj, None)
        };
        let left = self.comparison(&mut it, x.val, base, deopt)?;
        if forward(&mut it, first, &[])? != bi + 1 {
            return None;
        }
        let second = &h.blocks[bi + 1];
        if second.preds != [first.id] || !second.params.is_empty() {
            return None;
        }
        let mut it = live(h, second);
        let right = self.comparison(&mut it, x.val, base, deopt)?;
        let join = it.next()?;
        let I32Bin {
            op: op @ (BitOr | BitAnd),
            a,
            b,
        } = join.op
        else {
            return None;
        };
        if a != left.value
            || b != right.value
            || self.internal[join.val.0 as usize] != 0
            || self.edges[join.val.0 as usize] != 1
            || forward(&mut it, second, &[join.val])? != bi + 2
        {
            return None;
        }
        let end = &h.blocks[bi + 2];
        let &[result] = end.params.as_slice() else {
            return None;
        };
        if !matches!(live(h,end).next()?.op, ChargeCallFuel { deopt: d, .. } if d == deopt)
            || !self.private_uses(x.val, 2)
            || std::env::var_os("IBEX_JIT_NO_PACKED_TESTS").is_some()
        {
            return None;
        }
        for read in [&left, &right] {
            if read.overflow {
                global.as_ref()?.exact?;
            } else if global.as_ref().is_some_and(|g| read.slot >= g.cap) {
                return None;
            }
        }
        let walk = global.as_ref().and_then(|g| {
            let (yes, no) = direct_branch(h, bi, result, self)?;
            let plan = walk(h, bi, yes, no, obj, slot, g.shape)?;
            // A dead block parameter can share a register with another
            // live value. Refresh only locations live on entry here.
            [obj, plan.cursor, plan.owner]
                .iter()
                .all(|v| lir.block_live_in[bi].contains(v))
                .then_some(plan)
        });
        Some(Predicate {
            walk,
            receiver: obj,
            slot,
            global,
            left,
            right,
            #[cfg(target_arch = "x86_64")]
            result,
            #[cfg(target_arch = "x86_64")]
            deopt,
            op,
        })
    }
}

// @ref LLP 0032.003#2.2 — bypass the merge only when its sole
// consumer branches immediately. No moves or polls on either edge.
fn direct_branch(h: &HirFunction, bi: usize, result: ValId, uses: &Uses) -> Option<(usize, usize)> {
    let end = &h.blocks[bi + 2];
    let mut it = live(h, end);
    if !matches!(it.next()?.op, ChargeCallFuel { count: 1, .. }) {
        return None;
    }
    let test = &h.blocks[forward(&mut it, end, &[result])?];
    let &[cond] = test.params.as_slice() else {
        return None;
    };
    if live(h, test).next().is_some()
        || ![result, cond]
            .into_iter()
            .all(|v| uses.edges[v.0 as usize] == 1 && uses.internal[v.0 as usize] == 0)
    {
        return None;
    }
    branch(h, test, h.inst(cond))
}

#[derive(Clone, Copy)]
pub(super) struct Walk {
    #[cfg(target_arch = "x86_64")]
    pub(super) epoch: u32,
    pub(super) yes: usize,
    pub(super) no: usize,
    pub(super) cursor: ValId,
    pub(super) owner: ValId,
    pub(super) source: u16,
    pub(super) dest: u16,
    pub(super) shape: u32,
    pub(super) cap: u16,
}

// A successful test advances a single stored cursor. The only other
// header argument is the invariant receiver. No effect or safepoint
// can change the global object, the receiver layout or the epoch.
fn walk(
    h: &HirFunction,
    bi: usize,
    yes: usize,
    no: usize,
    receiver: ValId,
    slot: u16,
    gshape: u32,
) -> Option<Walk> {
    if std::env::var_os("IBEX_JIT_NO_PACKED_WALK").is_some() {
        return None;
    }
    let arm = &h.blocks[yes];
    let mut it = live(h, arm);
    let next = it.next()?;
    let LoadObjSlot { obj, slot: source } = next.op else {
        return None;
    };
    let StoreObjSlot {
        obj: owner,
        slot: dest,
        val,
        ..
    } = it.next()?.op
    else {
        return None;
    };
    if obj != receiver || val != next.val {
        return None;
    }
    let header = &h.blocks[forward(&mut it, arm, &[val])?];
    let &[cursor] = header.params.as_slice() else {
        return None;
    };
    let mut it = live(h, header);
    let guard = it.next()?;
    let GuardObjShape {
        val: base,
        shape_id: dst,
        min_inline_cap: limit,
        ..
    } = guard.op
    else {
        return None;
    };
    let test = it.next()?;
    let Terminator::Branch {
        cond,
        else_bb,
        else_args,
        else_backedge: true,
        ..
    } = &header.term
    else {
        return None;
    };
    if guard.val != owner
        || dest >= limit
        || dst == gshape
        || !matches!(h.inst(base).op, LoadThis)
        || it.next().is_some()
        || !matches!(test.op, TaggedIsNullish(v) if v==cursor)
        || *cond != test.val
        || else_args.as_slice() != [base]
    {
        return None;
    }
    let tail = &h.blocks[else_bb.0 as usize];
    let mut it = live(h, tail);
    let GuardProtoEpoch {
        expected: _epoch, ..
    } = it.next()?.op
    else {
        return None;
    };
    let node = it.next()?;
    let GuardObjShape {
        val: current,
        shape_id: shape,
        min_inline_cap: cap,
        ..
    } = node.op
    else {
        return None;
    };
    if forward(&mut it, tail, &[])? != bi
        || h.blocks[bi].preds != [tail.id]
        || tail.preds != [header.id]
        || node.val != receiver
        || current != cursor
        || shape == dst
        || source >= cap
        || slot >= cap
        || h.overflow_caps.contains_key(&shape)
    {
        return None;
    }
    Some(Walk {
        #[cfg(target_arch = "x86_64")]
        epoch: _epoch,
        yes,
        no,
        cursor,
        owner,
        source,
        dest,
        shape,
        cap,
    })
}

// @ref LLP 0032.003#2.2 — a rooted call result is both the stored
// cursor and the sole argument of a nullish-test header.
pub(super) struct Cursor {
    pub(super) base: ValId,
    pub(super) cursor: ValId,
    pub(super) owner: ValId,
    pub(super) shape: u32,
    pub(super) min: u16,
    pub(super) slot: u16,
    pub(super) backedge: usize,
}

pub(super) fn cursor_after_call(
    h: &HirFunction,
    lir: &LirFunction,
    bi: usize,
    next: usize,
    result: ValId,
    counts: Option<Uses<'_>>,
) -> Option<Cursor> {
    use crate::lir::Loc;
    let arm = &h.blocks[bi];

    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &arm.term
    else {
        return None;
    };
    if args.as_slice() != [result] {
        return None;
    }
    let mut it = arm.insts[next..]
        .iter()
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead);
    let first = it.next()?;
    let GuardObjShape {
        val: base,
        shape_id,
        min_inline_cap: cap,
        ..
    } = first.op
    else {
        return None;
    };
    let StoreObjSlot { obj, slot, val, .. } = it.next()?.op else {
        return None;
    };
    if obj != first.val
        || val != result
        || slot >= cap
        || it.next().is_some()
        || !matches!(h.inst(base).op, LoadThis)
        || h.overflow_caps.contains_key(&shape_id)
    {
        return None;
    }
    let head = &h.blocks[target.0 as usize];
    let &[cursor] = head.params.as_slice() else {
        return None;
    };
    let mut it = live(h, head);
    let last = it.next()?;
    let GuardObjShape {
        val: owner,
        shape_id: dst,
        min_inline_cap: limit,
        ..
    } = last.op
    else {
        return None;
    };
    let test = it.next()?;
    let Terminator::Branch {
        cond,
        else_bb,
        else_args,
        else_backedge: true,
        ..
    } = &head.term
    else {
        return None;
    };
    if base != owner
        || shape_id != dst
        || it.next().is_some()
        || !matches!(test.op, TaggedIsNullish(v) if v == cursor)
        || *cond != test.val
        || else_args.as_slice() != [base]
        || ![base, cursor, result]
            .into_iter()
            .all(|v| matches!(lir.val_loc[v.0 as usize], Loc::RootSlot(_)))
        || !matches!(lir.val_loc[last.val.0 as usize], Loc::GpReg(_))
        || std::env::var_os("IBEX_JIT_NO_CALL_CURSOR").is_some()
    {
        return None;
    }

    // The skipped store guard and nullish test must not be needed
    // elsewhere, including in recovery maps. Count only on a match
    // when the emitter does not already have these tables.
    let (mut internal, edges);
    let uses = if let Some(counts) = counts {
        counts
    } else {
        (internal, edges) = h.value_use_counts();
        for &(_, v) in h.deopts.iter().flat_map(|d| &d.reg_map) {
            internal[v.0 as usize] += 1;
        }
        Uses {
            internal: &internal,
            edges: &edges,
        }
    };
    let i = cond.0 as usize;
    if !uses.private_uses(obj, 1) || uses.internal[i] != 0 || uses.edges[i] != 1 {
        return None;
    }
    Some(Cursor {
        base,
        cursor,
        owner: last.val,
        shape: shape_id,
        min: cap.max(limit),
        slot,
        backedge: else_bb.0 as usize,
    })
}
