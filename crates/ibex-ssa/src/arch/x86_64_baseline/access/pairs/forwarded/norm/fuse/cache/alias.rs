//! @ref LLP 0032.002#2.4 — prove when two inputs to a normalized-fields row share a receiver.
use super::*;

// The earlier path used property HIR that deopts unless each receiver is an
// ordinary object and each in-bounds own field matches the original slot.
fn first_read(h: &HirFunction, operand: &Operand, mut val: ValId) -> Option<InstId> {
    let mut origin = None;
    for expected in &operand.steps {
        let inst = h.inst(val);
        let HirOp::LoadObjSlotPoly { obj, slots, .. } = inst.op else {
            return None;
        };
        if slots != *expected {
            return None;
        }
        origin = Some(inst.id);
        val = obj;
    }
    if val == operand.root { origin } else { None }
}

// Only forward across a unique earlier predecessor and pure operations. In
// particular never cross a guest call, backedge, safepoint or property write.
fn unchanged_since(h: &HirFunction, first: InstId, origin: InstId) -> bool {
    use HirOp::*;
    let Some((mut block, mut end)) = h.blocks.iter().find_map(|block| {
        let end = block.insts.iter().position(|&id| id == first)?;
        Some((block, end))
    }) else {
        return false;
    };
    loop {
        for &id in block.insts[..end].iter().rev() {
            if id == origin {
                return true;
            }
            let i = &h.insts[id.0 as usize];
            if !i.dead
                && !matches!(
                    i.op,
                    LoadGlobal
                        | GuardObjShape { .. }
                        | GuardInlineSlots { .. }
                        | LoadObjSlot { .. }
                        | LoadObjOverflowSlot { .. }
                        | LoadObjSlotPoly { .. }
                        | LoadObjSlotF64 { .. }
                        | ConstF64(_)
                        | F64Cmp { .. }
                )
            {
                return false;
            }
        }
        let [pred] = block.preds[..] else {
            return false;
        };
        if pred.0 >= block.id.0 {
            return false;
        }
        use crate::hir::Terminator::*;
        let forward = match &h.blocks[pred.0 as usize].term {
            Jump {
                target,
                is_backedge,
                ..
            } => *target == block.id && !is_backedge,
            Branch {
                then_bb,
                else_bb,
                then_backedge,
                else_backedge,
                ..
            } => {
                (*then_bb == block.id || *else_bb == block.id)
                    && !(*then_bb == block.id && *then_backedge)
                    && !(*else_bb == block.id && *else_backedge)
            }
            _ => false,
        };
        if !forward {
            return false;
        }
        block = &h.blocks[pred.0 as usize];
        end = block.insts.len();
    }
}

/// Return (second pair index, first pair index), in emitted operand order.
/// A shared SSA value needs no path proof. Nested reads must also have the
/// same checked layouts from the same root throughout this execution.
pub(super) fn find(
    h: &HirFunction,
    first: ValId,
    args: &[ValId],
    left: usize,
    ops: &[Operand; 2],
) -> Option<(usize, usize)> {
    // OSR may bypass the earlier read. The enclosing chain selector also
    // excludes functions with exception handlers.
    if h.entry_bc_pc != 0 || args.len() != 2 {
        return None;
    }
    for dst in 0..2 {
        for src in 0..2 {
            let operand = &ops[dst ^ left];
            let earlier = args[src ^ left];
            if operand.steps.is_empty() && operand.root == earlier {
                return Some((dst, src));
            }
            if let Some(origin) = first_read(h, operand, earlier)
                && unchanged_since(h, h.inst(first).id, origin)
            {
                return Some((dst, src));
            }
        }
    }
    None
}

pub(super) fn recipe_key(recipe: i32, mapping: Option<(usize, usize)>) -> i32 {
    // The existing recipe fits in the low byte. Zero keeps the four-input
    // recipe, and each pair of input positions gets its own high byte.
    recipe | mapping.map_or(0, |(second, first)| ((1 + 2 * second + first) as i32) << 8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hir::{Terminator, ValueType};
    #[test]
    fn only_a_stable_path_can_supply_a_later_operand() {
        let mut h = HirFunction::new(0, 2, 0);
        let b = h.new_block(0);
        let c = h.new_block(32);
        let t = ValueType::TAGGED_OBJECT;
        let x = h.emit(b, 0, t, HirOp::EntryReg(0));
        let y = h.emit(b, 0, t, HirOp::EntryReg(1));
        let fields = InlineSlots([(1, 2), (5, 0), (0, 0), (0, 0)]);
        let leaf = InlineSlots([(2, 1), (3, 2), (0, 0), (0, 0)]);
        let read = |obj, slots| HirOp::LoadObjSlotPoly {
            obj,
            slots,
            deopt: 0,
        };
        let jump = |is_backedge| Terminator::Jump {
            target: c,
            args: vec![],
            is_backedge,
        };
        let child = h.emit(b, 8, t, read(x, fields));
        h.blocks[b.0 as usize].term = jump(false);
        h.blocks[c.0 as usize].preds.push(b);
        let item = h.emit(c, 32, t, read(child, leaf));
        let gap = h.emit(c, 35, t, HirOp::LoadGlobal);
        let first = h.emit(c, 40, t, HirOp::LoadGlobal);
        let ops = [
            Operand {
                root: y,
                steps: vec![leaf],
            },
            Operand {
                root: x,
                steps: vec![leaf, fields],
            },
        ];
        let f = |h: &HirFunction| find(h, first, &[item, y], 0, &ops);
        assert_eq!(f(&h), Some((1, 0)));
        let gap_id = h.inst(gap).id.0 as usize;
        h.insts[gap_id].op = HirOp::StoreObjSlot {
            obj: child,
            slot: 1,
            val: y,
            deopt: 0,
        };
        assert_eq!(f(&h), None);
        h.insts[gap_id].op = HirOp::GetById {
            obj: y,
            atom: 1,
            ic: 0,
            dst_bc_reg: 0,
            bc_pc: 35,
            post_pc: 40,
            deopt: 0,
        };
        assert_eq!(f(&h), None);
        h.insts[gap_id].op = HirOp::LoadGlobal;
        h.entry_bc_pc = 32;
        assert_eq!(f(&h), None);
        h.entry_bc_pc = 0;
        h.blocks[c.0 as usize].preds.push(c);
        assert_eq!(f(&h), None);
        h.blocks[c.0 as usize].preds.pop();
        h.blocks[b.0 as usize].term = jump(true);
        assert_eq!(f(&h), None);
        h.blocks[b.0 as usize].term = jump(false);
        let branch = |else_backedge| Terminator::Branch {
            cond: x,
            then_bb: c,
            else_bb: c,
            then_args: vec![],
            else_args: vec![],
            then_backedge: false,
            else_backedge,
        };
        h.blocks[b.0 as usize].term = branch(true);
        assert_eq!(f(&h), None);
        h.blocks[b.0 as usize].term = branch(false);
        assert_eq!(f(&h), Some((1, 0)));
        let child_id = h.inst(child).id.0 as usize;
        h.insts[child_id].op = read(x, leaf);
        assert_eq!(f(&h), None);
    }
}
