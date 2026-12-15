//! @ref LLP 0032.002#2.2 — a second read-only route to the same leaf
//! and a guarded clear on the opposite edge.
use super::*;
use crate::arch::x86_64_ring::{branch, forward, live};
use crate::hir::{CmpOp, HirFunction, HirOp::*};

#[derive(Clone, Debug)]
pub(super) struct Alternate {
    pub(super) other: u16,
    pub(super) clear: Option<Clear>,
    pub(super) transfer: Option<super::transfer::Transfer>,
    shape: u32,
    field: u16,
    pub(super) global: u32,
    pub(super) cap: Option<u16>,
    pub(super) key: u16,
    reject: Cc,
}

impl Alternate {
    // When the first field is present, a comparison on its contents
    // and a nullish test on another field can reach the same return.
    pub(super) fn select(
        h: &HirFunction,
        shape: u32,
        slot: u16,
        start: usize,
        end: usize,
        staged: Option<Staged>,
    ) -> Option<Self> {
        if std::env::var_os("IBEX_JIT_NO_LEAF_RECHECK").is_some() {
            return None;
        }
        let join = h.blocks.iter().position(|b| b.bc_pc as usize == start)?;
        let head = &h.blocks[join];
        let mut it = live(h, head);
        let owner = it.next()?;
        let first = it.next()?;
        let test = it.next()?;
        let (empty, full) = branch(h, head, test)?;
        if it.next().is_some()
            || !matches!(owner.op, GuardObjShape { val, shape_id, .. }
                if shape_id == shape && matches!(h.inst(val).op, LoadThis))
            || !matches!(first.op, LoadObjSlot { obj, slot: n } if obj == owner.val && n == slot)
            || !matches!(test.op, TaggedIsNullish(v) if v == first.val)
            || h.blocks[empty].bc_pc as usize != end
        {
            return None;
        }
        let block = &h.blocks[full];
        let mut it = live(h, block);
        let node = it.next()?;
        let left = it.next()?;
        let root = it.next()?;
        let guard = it.next()?;
        let right = it.next()?;
        let GuardObjShape {
            val,
            shape_id: shape,
            ..
        } = node.op
        else {
            return None;
        };
        let (LoadObjSlotI32 {
            obj,
            slot: field,
            overflow: false,
            ..
        }
        | LoadObjSlotF64 {
            obj, slot: field, ..
        }) = left.op
        else {
            return None;
        };
        let GuardObjShape {
            val: global,
            shape_id: id,
            ..
        } = guard.op
        else {
            return None;
        };
        let (base, key, overflow, rhs) = match right.op {
            LoadObjSlotI32 {
                obj,
                slot,
                overflow,
                ..
            } => (obj, slot, overflow, right.val),
            LoadObjSlotF64 { obj, slot, .. } => (obj, slot, false, right.val),
            // The same lookup may live beyond the inline global slots.
            // Its number check is separate when the comparison stays f64.
            LoadObjOverflowSlot { obj, ov_slot, .. } => {
                let num = it.next()?;
                if !matches!(num.op, GuardNum { val, .. } if val == right.val) {
                    return None;
                }
                (obj, ov_slot, true, num.val)
            }
            _ => return None,
        };
        let cmp = it.next()?;
        // The small-integer tags below narrow both forms to values
        // whose signed packed order is exact.
        let (I32Cmp { op, a, b } | F64Cmp { op, a, b }) = cmp.op else {
            return None;
        };
        if it.next().is_some()
            || val != first.val
            || obj != node.val
            || field == u16::MAX
            || !matches!(root.op, LoadGlobal)
            || global != root.val
            || base != guard.val
            || a != left.val
            || b != rhs
            || key == u16::MAX
        {
            return None;
        }
        let cap = if overflow {
            Some(u16::try_from(*h.overflow_caps.get(&id)?).ok()?)
        } else {
            None
        };
        let (yes, no) = branch(h, block, cmp)?;
        for (next, invert) in [(yes, false), (no, true)] {
            if let Some((other, full, value)) = Self::joins(h, next, empty, owner.val) {
                let reject = match (op, invert) {
                    (CmpOp::Lt, false) | (CmpOp::Ge, true) => Cc::Ge,
                    (CmpOp::Le, false) | (CmpOp::Gt, true) => Cc::G,
                    (CmpOp::Gt, false) | (CmpOp::Le, true) => Cc::Le,
                    (CmpOp::Ge, false) | (CmpOp::Lt, true) => Cc::L,
                    (CmpOp::Eq, false) | (CmpOp::Neq, true) => Cc::Ne,
                    (CmpOp::Neq, false) | (CmpOp::Eq, true) => Cc::E,
                };
                let b = &h.blocks[if invert { yes } else { no }];
                let arm = forward(&mut live(h, b), b, &[]).map_or(b, |j| &h.blocks[j]);
                let clear = Self::project(h, arm, owner.val, slot, first.val, node.val, shape);
                let transfer = clear.and_then(|c| {
                    super::transfer::Transfer::select(
                        h,
                        full,
                        (owner.val, slot),
                        (node.val, left.val, shape, field),
                        (value, other),
                        c,
                        (join, staged?),
                    )
                });
                return Some(Self {
                    other,
                    transfer,
                    shape,
                    field,
                    global: id,
                    cap,
                    key,
                    reject,
                    clear,
                });
            }
        }
        None
    }

    fn joins(
        h: &HirFunction,
        next: usize,
        empty: usize,
        owner: ValId,
    ) -> Option<(u16, usize, ValId)> {
        let block = &h.blocks[next];
        let mut it = live(h, block);
        let field = it.next()?;
        let test = it.next()?;
        let LoadObjSlot { obj, slot } = field.op else {
            return None;
        };
        let (dest, full) = branch(h, block, test)?;
        if it.next().is_some()
            || obj != owner
            || slot == u16::MAX
            || !matches!(test.op, TaggedIsNullish(v) if v == field.val)
        {
            return None;
        }
        if dest != empty {
            let b = &h.blocks[dest];
            if forward(&mut live(h, b), b, &[])? != empty {
                return None;
            }
        }
        Some((slot, full, field.val))
    }

    // A selected opposite edge can remove the head of a list and pass
    // it on. Match the actual SSA values through the assignment and call.
    fn project(
        h: &HirFunction,
        arm: &crate::hir::HirBlock,
        owner: ValId,
        test: u16,
        head: ValId,
        node: ValId,
        shape: u32,
    ) -> Option<Clear> {
        let mut it = live(h, arm);
        let link = it.next()?;
        let store = it.next()?;
        let receiver = it.next()?;
        let call = it.next()?;
        let LoadObjSlot { obj, slot } = link.op else {
            return None;
        };
        let LoadObjSlot {
            obj: from,
            slot: base,
        } = receiver.op
        else {
            return None;
        };
        let CallProp {
            obj: callee,
            ic: site,
            ref args,
            ..
        } = call.op
        else {
            return None;
        };
        if it.next().is_some()
            || obj != node
            || slot == u16::MAX
            || from != owner
            || base == u16::MAX
            || base == test
            || !matches!(store.op, StoreObjSlot { obj, slot, val, .. }
                if obj == owner && slot == test && val == link.val)
            || callee != receiver.val
            || args.as_slice() != [head]
            || !matches!(arm.term, Terminator::Return(v) if v == call.val)
        {
            return None;
        }
        Some(Clear {
            base,
            site,
            link: Some((shape, slot)),
        })
    }

    // Only R10, RDI and RCX are free. Preserve the child closure, entry
    // and frame registers so every miss can enter the child directly.
    pub(super) fn compare(&self, a: &mut X64Asm<'_>, miss: Label, reject: Label, guards: &Guards) {
        use Gpr::{R10, Rcx, Rdi};
        a.test32_ri(R10, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.test32_rr(R10, R10);
        a.jcc(Cc::E, miss);
        a.cmp32_mi_sib(R_CAGE, R10, 4, self.shape as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp8_mi_sib(R_CAGE, R10, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, R10, 0, i32::from(self.field + 1) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(R10, R_CAGE, R10, 1, slot(self.field));
        let checked = self
            .cap
            .is_some_and(|cap| guards.load_checked_input(a, (self.global, cap), self.key, Rdi));
        if !checked {
            self.load_global(a, miss);
        }
        for r in [R10, Rdi] {
            if checked && r == Rdi {
                continue;
            }
            a.mov32_rr(Rcx, r);
            a.and32_ri(Rcx, SV_TAG_MASK);
            a.cmp32_ri(Rcx, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.cmp32_rr(R10, Rdi);
        a.jcc(self.reject, reject);
    }

    fn load_global(&self, a: &mut X64Asm<'_>, miss: Label) {
        use Gpr::{Rcx, Rdi};
        a.mov_rm32(Rdi, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        if let Some(cap) = self.cap {
            crate::arch::x86_64_slots::global::guard(a, R_CAGE, Rdi, Rcx, self.global, cap, miss);
            a.mov_rm32_sib(Rdi, R_CAGE, Rdi, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(Rdi, Rdi);
            a.jcc(Cc::E, miss);
            a.cmp32_mi_sib(R_CAGE, Rdi, SVA_OFF_LEN as i32, i32::from(self.key));
            a.jcc(Cc::Be, miss);
            a.mov_rm32_sib(
                Rdi,
                R_CAGE,
                Rdi,
                1,
                SVA_OFF_DATA as i32 + 4 * i32::from(self.key),
            );
        } else {
            a.cmp32_mi_sib(R_CAGE, Rdi, 4, self.global as i32);
            a.jcc(Cc::Ne, miss);
            a.cmp8_mi_sib(R_CAGE, Rdi, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi_sib(R_CAGE, Rdi, 0, i32::from(self.key + 1) << 16);
            a.jcc(Cc::B, miss);
            a.mov_rm32_sib(Rdi, R_CAGE, Rdi, 1, slot(self.key));
        }
    }

    pub(super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        reject: Label,
        nonempty: Label,
        guards: &Guards,
    ) {
        use Gpr::Rdi;
        self.compare(a, miss, reject, guards);
        let check = a.buf.new_label();
        a.mov_rm32_sib(Rdi, R_CAGE, THIS, 1, slot(self.other));
        a.cmp32_ri(Rdi, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, check);
        a.cmp32_ri(Rdi, SV_UNDEFINED_BITS as i32);
        a.jcc(Cc::Ne, nonempty);
        a.buf.bind(check);
    }
}
