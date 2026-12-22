//! @ref LLP 0007.019#2.2 — the same verified constructor bodies in both interpreters.

#![cfg(any(
    feature = "jit",
    all(
        target_arch = "aarch64",
        any(target_os = "macos", target_os = "ios", target_os = "android")
    )
))]

use crate::builtin_ids::BuiltinId;
use ibex_bc::decode::{DecodedInst, DecodedOp::*};
#[cfg(test)]
use ibex_bc::{Opcode, decode::decode_all};

// Shared with dispatch_direct.h.
pub(super) const FORWARD: u8 = 1;
pub(super) const FIELDS: u8 = 2;
pub(super) const DIRECT: u8 = 3;

pub(super) fn forward(ins: &[DecodedInst]) -> Option<u32> {
    let [rest, this, copy, tag, method, apply, call, ret] = ins else {
        return None;
    };
    let NewRestArray {
        dst: array,
        start: 0,
    } = rest.op
    else {
        return None;
    };
    let LoadThis(receiver) = this.op else {
        return None;
    };
    let Mov { dst: base, src } = copy.op else {
        return None;
    };
    let CallBuiltin {
        dst: args,
        bid,
        base: b,
        argc: 1,
    } = tag.op
    else {
        return None;
    };
    let GetById {
        dst: fun,
        obj,
        atom: key,
        ic: 0,
    } = method.op
    else {
        return None;
    };
    let GetById {
        dst: callee,
        obj: owner,
        atom,
        ic: 1,
    } = apply.op
    else {
        return None;
    };
    let CallThis2 {
        callee: target,
        this_r,
        a0,
        a1,
        ..
    } = call.op
    else {
        return None;
    };
    if array == receiver
        || src != array
        || base == receiver
        || b != base
        || bid != BuiltinId::TagArgumentsObj as u16
        || args == receiver
        || obj != receiver
        || [receiver, args].contains(&fun)
        || owner != fun
        || [receiver, args, fun].contains(&callee)
        || (target, this_r, a0, a1) != (callee, fun, receiver, args)
        || !matches!(ret.op, RetUndef)
    {
        return None;
    }
    Some(u32::from(key) | (u32::from(atom) << 16))
}

// Accept ordered stores of incoming parameters, optionally defaulted with
// `x || 0`. Preserve all later parameters across writes to temporary slots.
pub(super) fn fields(ins: &[DecodedInst], n: u8) -> Option<u32> {
    let mut next = 0;
    // Scheduling can hoist several LoadThis instructions ahead of stores.
    let mut receiver = [false; 256];
    let mut defaults = 0;
    let mut i = 0;
    while i < ins.len() {
        match ins[i].op {
            LoadThis(r) if r >= n => receiver[r as usize] = true,
            JTrue { cond, target }
                if cond >= next
                    && cond < n
                    && matches!(ins.get(i + 1)?.op, LoadZero(d) if d == cond)
                    && target == ins.get(i + 2)?.pc =>
            {
                defaults |= 1 << cond;
                i += 1;
            }
            PutById { obj, val, ic, .. }
                if receiver[obj as usize] && ic == next && val == ic && ic < n =>
            {
                next += 1;
            }
            Mov { dst, src } if src == next && next < n && dst >= n && !receiver[dst as usize] => {
                let JTrue { cond, target } = ins.get(i + 1)?.op else {
                    return None;
                };
                let PutById { obj, val, ic, .. } = ins.get(i + 3)?.op else {
                    return None;
                };
                if cond != dst
                    || target != ins[i + 3].pc
                    || !matches!(ins[i+2].op, LoadZero(d) if d == dst)
                    || !receiver[obj as usize]
                    || val != dst
                    || ic != next
                {
                    return None;
                }
                next += 1;
                defaults |= 1 << ic;
                i += 3;
            }
            JFalse { cond, target } if cond == next && cond < n => {
                let Mov { dst, src } = ins.get(i + 1)?.op else {
                    return None;
                };
                let Jmp { target: end } = ins.get(i + 2)?.op else {
                    return None;
                };
                let PutById { obj, val, ic, .. } = ins.get(i + 4)?.op else {
                    return None;
                };
                if src != cond
                    || dst < n
                    || receiver[dst as usize]
                    || target != ins[i + 3].pc
                    || !matches!(ins[i+3].op, LoadZero(d) if d == dst)
                    || end != ins[i + 4].pc
                    || !receiver[obj as usize]
                    || val != dst
                    || ic != cond
                {
                    return None;
                }
                next += 1;
                defaults |= 1 << ic;
                i += 4;
            }
            RetUndef if i + 1 == ins.len() && next == n => return Some(defaults),
            _ => return None,
        }
        i += 1;
    }
    None
}

#[test]
fn forwarding_requires_the_live_method_receiver_and_arguments() {
    fn check(dst: u8, this: u8, receiver: u8, arg: u8) -> Option<u32> {
        let [lo, hi] = (BuiltinId::TagArgumentsObj as u16).to_le_bytes();
        #[rustfmt::skip]
        let code = [
            Opcode::NewRestArray as u8, 0, 0,
            Opcode::LoadThis as u8, 7,
            Opcode::Mov as u8, 2, 0,
            Opcode::CallBuiltin as u8, 1, lo, hi, 2, 1,
            Opcode::GetById8 as u8, dst, 7, 12, 0,
            Opcode::GetById8 as u8, 4, dst, 15, 1,
            Opcode::CallThis2 as u8, 2, 4, this, receiver, arg,
            Opcode::RetUndef as u8,
        ];
        forward(&decode_all(&code).unwrap())
    }
    assert_eq!(check(3, 3, 7, 1), Some(12 | (15 << 16)));
    assert_eq!(check(1, 1, 7, 1), None);
    assert_eq!(check(3, 2, 7, 1), None);
    assert_eq!(check(3, 3, 3, 1), None);
    assert_eq!(check(3, 3, 7, 0), None);
}

#[test]
fn the_default_arm_must_rejoin_before_the_store_without_clobbering_inputs() {
    fn check(dst: u8, skip: u8, end: u8) -> Option<u32> {
        #[rustfmt::skip]
        let code = [
            Opcode::LoadThis as u8, 2,
            Opcode::JFalse8 as u8, 0, skip,
            Opcode::Mov as u8, dst, 0,
            Opcode::Jmp8 as u8, end,
            Opcode::LoadZero as u8, dst,
            Opcode::PutById8 as u8, 2, dst, 3, 0,
            Opcode::PutById8 as u8, 2, 1, 4, 1,
            Opcode::RetUndef as u8,
        ];
        fields(&decode_all(&code).unwrap(), 2)
    }
    assert_eq!(check(3, 8, 4), Some(1));
    assert_eq!(check(1, 8, 4), None);
    assert_eq!(check(2, 8, 4), None);
    assert_eq!(check(3, 10, 4), None);
    assert_eq!(check(3, 8, 9), None);
}
