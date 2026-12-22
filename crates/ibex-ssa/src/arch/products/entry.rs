//! @ref LLP 0032.003#2.2 — enter a short carry loop directly from its parameters.
use super::{immediate, select};
use crate::arch::x86_64_ring::live;
use crate::hir::{HirFunction, HirOp::*, IntBinOp::*, Terminator::*, ValId};

pub(in crate::arch) enum Slot {
    Guarded {
        shape: u32,
        alternate: u32,
        cap: u16,
        slot: u16,
    },
    Cached {
        site: u8,
        result: ValId,
    },
}

pub(in crate::arch) struct Field {
    pub(in crate::arch) arg: Option<u8>,
    pub(in crate::arch) slot: Slot,
}

fn field(h: &HirFunction, id: ValId) -> Option<Field> {
    let (receiver, slot) = match h.inst(id).op {
        GetById { obj, ic, .. } => {
            if !h.inline_pairs.iter().any(|&(site, _)| site == ic)
                && !h.soft_reads.iter().any(|&(v, _)| v == id)
            {
                return None;
            }
            (
                obj,
                Slot::Cached {
                    site: ic,
                    result: id,
                },
            )
        }
        LoadObjSlot { obj, slot } => {
            let GuardObjShape {
                val,
                min_inline_cap: cap,
                shape_id: shape,
                ..
            } = h.inst(obj).op
            else {
                return None;
            };
            if slot >= cap || h.overflow_caps.contains_key(&shape) {
                return None;
            }
            (
                val,
                Slot::Guarded {
                    shape,
                    alternate: shape,
                    cap,
                    slot,
                },
            )
        }
        // @ref LLP 0032.003#2.2 — after a longer warmup the same own
        // read can already be lowered to two guarded inline layouts.
        LoadObjSlotPoly { obj, slots, .. } => {
            let &[(shape, slot), (alternate, other)] = slots.entries() else {
                return None;
            };
            if slot != other
                || shape == alternate
                || h.overflow_caps.contains_key(&shape)
                || h.overflow_caps.contains_key(&alternate)
            {
                return None;
            }
            let cap = slot.checked_add(1)?;
            (
                obj,
                Slot::Guarded {
                    shape,
                    alternate,
                    cap,
                    slot,
                },
            )
        }
        _ => return None,
    };
    let arg = match h.inst(receiver).op {
        EntryReg(r) => Some(r),
        LoadThis => None,
        _ => return None,
    };
    Some(Field { arg, slot })
}

pub(in crate::arch) struct Entry {
    pub(in crate::arch) bits: u8,
    pub(in crate::arch) src: Field,
    pub(in crate::arch) dst: Field,
    pub(in crate::arch) i: u8,
    pub(in crate::arch) j: u8,
    pub(in crate::arch) count: u8,
    pub(in crate::arch) factor: u8,
    pub(in crate::arch) bound: i32,
    pub(in crate::arch) masked: bool,
    pub(in crate::arch) carry: u8,
    pub(in crate::arch) carry_max: i32,
}

pub(in crate::arch) fn entry(h: &HirFunction) -> Option<Entry> {
    if h.blocks.len() != 4 || h.has_exc_handlers || h.entry_bc_pc != 0 {
        return None;
    }
    let Jump {
        target, args: seed, ..
    } = &h.blocks[0].term
    else {
        return None;
    };
    let bi = target.0 as usize;
    let p = select(h, bi)?;
    let header = &h.blocks[bi];
    let Branch {
        else_bb, else_args, ..
    } = &header.term
    else {
        return None;
    };
    let exit = &h.blocks[else_bb.0 as usize];
    if !else_args.is_empty()
        || !matches!(exit.term, Return(v) if v == p.carry)
        || live(h, exit).next().is_some()
    {
        return None;
    }
    let GuardNumericStorage { arr: src, .. } = h.inst(p.src).op else {
        return None;
    };
    let GuardNumericStorage {
        arr: dst,
        writable: true,
        ..
    } = h.inst(p.dst).op
    else {
        return None;
    };
    let from = |val| {
        seed.get(header.params.iter().position(|&x| x == val)?)
            .copied()
    };
    let register = |n| {
        let GuardNum { val, .. } = h.inst(n).op else {
            return None;
        };
        let EntryReg(r) = h.inst(val).op else {
            return None;
        };
        Some(r)
    };
    let index = |v| {
        let GuardExactI32 { val, .. } = h.inst(from(v)?).op else {
            return None;
        };
        register(val)
    };
    let GuardUnsignedInt {
        val: carry,
        max: carry_max,
        truncate: false,
        ..
    } = h.inst(from(p.carry)?).op
    else {
        return None;
    };
    let k = u32::from(p.bits / 2);
    let (factor, mask) = immediate(h, p.lo, BitAnd)?;
    let (high, masked) = match immediate(h, p.hi, BitAnd) {
        Some((v, m)) if m == mask => (v, true),
        _ => (p.hi, false),
    };
    if mask != (1 << k) - 1 || immediate(h, high, Shr) != Some((factor, k)) {
        return None;
    }
    let GuardUnsignedInt {
        val: factor_num,
        max: bound,
        truncate: true,
        ..
    } = h.inst(factor).op
    else {
        return None;
    };
    // Only the two data reads may have effects. Require each specialized
    // entry guard to be one we will explicitly reproduce. An unrelated
    // guard could otherwise skip a coercion on the fallback path.
    let checked = [from(p.i)?, from(p.j)?, factor, from(p.carry)?];
    let mut nums = [from(p.count)?; 5];
    for (n, id) in checked.into_iter().enumerate() {
        nums[n + 1] = match h.inst(id).op {
            GuardExactI32 { val, .. } | GuardUnsignedInt { val, .. } => val,
            _ => return None,
        };
    }
    for ins in live(h, &h.blocks[0]) {
        match ins.op {
            EntryReg(_)
            | LoadThis
            | ConstI32(_)
            | ConstF64(_)
            | I32ToF64(_)
            | I32Bin {
                op: BitAnd | Shr, ..
            } => {}
            GuardNum { .. } if nums.contains(&ins.val) => {}
            GuardUnsignedInt { .. } | GuardExactI32 { .. } if checked.contains(&ins.val) => {}
            GuardObjShape { .. }
                if [src, dst].iter().any(|&v| {
                    matches!(
                        h.inst(v).op, LoadObjSlot { obj, .. } if obj == ins.val
                    )
                }) => {}
            GuardNumericStorage { .. } if ins.val == p.src || ins.val == p.dst => {}
            GetById { .. } | LoadObjSlot { .. } | LoadObjSlotPoly { .. }
                if ins.val == src || ins.val == dst => {}
            _ => return None,
        }
    }
    Some(Entry {
        src: field(h, src)?,
        dst: field(h, dst)?,
        i: index(p.i)?,
        j: index(p.j)?,
        count: register(from(p.count)?)?,
        factor: register(factor_num)?,
        bound,
        masked,
        carry: register(carry)?,
        carry_max,
        bits: p.bits,
    })
}

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Array {
    pub(in crate::arch) arg: Option<u8>,
    pub(in crate::arch) shape: u32,
    pub(in crate::arch) alternate: u32,
    pub(in crate::arch) cap: u16,
    pub(in crate::arch) slot: u16,
}

// Resolve one or two snapshot layouts with a common slot. The emitter
// still checks the current shape and capacity. This also lets a caller
// use its child's proof without indexing the wrong live IC table.
pub(in crate::arch) fn array(h: &HirFunction, field: Field) -> Option<Array> {
    let (shape, alternate, slot, cap) = match field.slot {
        Slot::Guarded {
            shape,
            alternate,
            cap,
            slot,
        } => (shape, alternate, slot, cap),
        Slot::Cached { site, result } => {
            let slots = if let Some((_, slots)) = h.soft_reads.iter().find(|p| p.0 == result) {
                slots.entries()
            } else {
                &h.inline_pairs.iter().find(|p| p.0 == site)?.1[..]
            };
            let &(shape, slot) = slots.first()?;
            let &(alternate, other) = slots.get(1).unwrap_or(&slots[0]);
            if slot != other || slots.len() > 2 {
                return None;
            }
            (shape, alternate, slot, slot.checked_add(1)?)
        }
    };
    Some(Array {
        arg: field.arg,
        shape,
        alternate,
        cap,
        slot,
    })
}
