//! @ref LLP 0032.003#2.1 — the shared receiver and counter proof.
//! Each backend checks the live methods and any alias with a pending write.
use crate::abi::C_BID_BIGINT_STEP;
use crate::arch::copy_walk::can_write;
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::decode::{DecodedInst, DecodedOp};
use ibex_vm::Vm;

pub(in crate::arch) fn save_fields(
    path: &[DecodedInst],
    feedback: &FeedbackSnapshot,
    this: u8,
    shape: u32,
) -> Option<(u16, u16, u8)> {
    use DecodedOp as Op;
    let [write, read, invoke, ret, ..] = path else {
        return None;
    };
    let Op::PutById {
        obj, val: 0, ic, ..
    } = write.op
    else {
        return None;
    };
    let Op::GetById {
        obj: from,
        dst,
        ic: load,
        ..
    } = read.op
    else {
        return None;
    };
    let Op::CallProp0 {
        obj: base,
        dst: out,
        ic: call,
        ..
    } = invoke.op
    else {
        return None;
    };
    if obj != this
        || from != this
        || base != dst
        || ret.op != Op::Ret(out)
        || std::env::var_os("IBEX_JIT_NO_PENDING_LEAVES").is_some()
    {
        return None;
    }
    let store = inline_slot(feedback, ic, shape)?;
    let base = inline_slot(feedback, load, shape)?;

    Some((store, base, call))
}

// @ref LLP 0032.003#2.1 — the inner write cannot change the wrapper's
// field when the two guarded receivers have different shapes.
#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct ReceiverField {
    pub(in crate::arch) shape: u32,
    pub(in crate::arch) slot: u16,
    pub(in crate::arch) counter: Option<(u16, i32)>,
    pub(in crate::arch) result_slot: Option<u16>,
}

fn inline_slot(snap: &FeedbackSnapshot, ic: u8, shape: u32) -> Option<u16> {
    let &IcHint::MonoOwnInline { shape_id, slot } = snap.ic_hints.get(&ic)? else {
        return None;
    };
    (shape_id == shape && slot != u16::MAX).then_some(slot)
}

pub(in crate::arch) struct ForwardedUpdate {
    pub(in crate::arch) field: ReceiverField,
    pub(in crate::arch) receiver: u32,
    pub(in crate::arch) method: u32,
    pub(in crate::arch) call_ic: u8,
}

pub(in crate::arch) fn extended() -> bool {
    std::env::var_os("IBEX_JIT_NO_COUNTED_UPDATE").is_none()
}

pub(in crate::arch) fn forwarded_update(
    vm: &Vm,
    module: u32,
    id: u32,
    shape: u32,
    code: &[DecodedInst],
) -> Option<ForwardedUpdate> {
    use DecodedOp::*;
    let [me, rest @ ..] = code else { return None };
    let LoadThis(this) = me.op else { return None };
    let (prefix, rest) = match rest {
        [_, _, _, put, ..] if matches!(put.op, PutById { .. }) => rest.split_at(4),
        [_, step, put, ..]
            if matches!(step.op, IncDec { .. }) && matches!(put.op, PutById { .. }) =>
        {
            rest.split_at(3)
        }
        _ => rest.split_at(0),
    };
    let [read, invoke, reload, tail @ .., ret] = rest else {
        return None;
    };
    let GetById {
        dst: child,
        obj,
        atom,
        ic,
    } = read.op
    else {
        return None;
    };
    let CallProp0 {
        dst,
        obj: target,
        ic: call_ic,
        ..
    } = invoke.op
    else {
        return None;
    };
    let GetById {
        dst: result,
        obj: base,
        atom: key,
        ..
    } = reload.op
    else {
        return None;
    };
    if this == child || this == dst || obj != this || base != this || atom != key || target != child
    {
        return None;
    }
    let snap = FeedbackSnapshot::capture_with_body(vm, module, id, None, code);
    let slot = inline_slot(&snap, ic, shape)?;
    let &IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        ..
    } = snap.ic_hints.get(&call_ic)?
    else {
        return None;
    };
    if shape == recv_shape_id {
        return None;
    }
    let Ret(returned) = ret.op else { return None };
    let result_slot = match tail {
        [] if returned == result => None,
        [projection] => {
            let GetById { dst, obj, ic, .. } = projection.op else {
                return None;
            };
            if dst != returned || obj != result {
                return None;
            }
            Some(inline_slot(&snap, ic, recv_shape_id)?)
        }
        _ => return None,
    };
    let counter = match prefix {
        [] => None,
        [get, update @ .., put] => {
            let (count, by) = count_step(&snap, shape, this, get, update, put)?;
            if count == slot || !can_write(vm, shape) {
                return None;
            }
            Some((count, by))
        }
        _ => return None,
    };
    if (counter.is_some() || result_slot.is_some()) && !extended() {
        return None;
    }
    Some(ForwardedUpdate {
        field: ReceiverField {
            shape,
            slot,
            counter,
            result_slot,
        },
        receiver: recv_shape_id,
        method: fn_id,
        call_ic,
    })
}

// Only the counter can change. Every operand and the receiver register
// must survive until its corresponding bytecode use.
fn count_step(
    snap: &FeedbackSnapshot,
    shape: u32,
    this: u8,
    get: &DecodedInst,
    update: &[DecodedInst],
    put: &DecodedInst,
) -> Option<(u16, i32)> {
    use DecodedOp::*;
    let GetById {
        dst: value,
        obj,
        atom,
        ic,
    } = get.op
    else {
        return None;
    };
    // @ref LLP 0030.003#2 — accept either spelling of a unit step.
    // Each backend checks the packed number before the deferred store.
    let (dst, by) = match update {
        [inc] => {
            let IncDec {
                dst,
                old,
                delta: by @ (-1 | 1),
            } = inc.op
            else {
                return None;
            };
            if old != value {
                return None;
            }
            (dst, i32::from(by))
        }
        [load, step] => {
            let LoadI8 {
                dst: unit,
                imm: by @ (-1 | 1),
            } = load.op
            else {
                return None;
            };
            let CallBuiltin {
                dst,
                bid: C_BID_BIGINT_STEP,
                base,
                argc: 2,
            } = step.op
            else {
                return None;
            };
            if base != value || unit != base.checked_add(1)? || unit == this {
                return None;
            }
            (dst, i32::from(by))
        }
        _ => return None,
    };
    let PutById {
        obj: target,
        val,
        atom: key,
        ic: write_ic,
    } = put.op
    else {
        return None;
    };
    let count = inline_slot(snap, ic, shape)?;
    if obj != this
        || target != this
        || atom != key
        || inline_slot(snap, write_ic, shape)? != count
        || val != dst
        || value == this
        || dst == this
    {
        return None;
    }

    Some((count, by))
}

#[test]
fn forwarded_steps_accept_both_encodings_and_require_an_intact_receiver() {
    use ibex_bc::{Opcode::*, decode::decode_all};
    let mut snap = FeedbackSnapshot::default();
    for ic in [0, 1] {
        snap.ic_hints.insert(
            ic,
            IcHint::MonoOwnInline {
                shape_id: 7,
                slot: 2,
            },
        );
    }
    let check = |update: &[u8], receiver| {
        let get = decode_all(&[GetById8 as u8, 1, receiver, 3, 0]).unwrap();
        let put = decode_all(&[PutById8 as u8, receiver, 4, 3, 1]).unwrap();
        count_step(
            &snap,
            7,
            receiver,
            &get[0],
            &decode_all(update).unwrap(),
            &put[0],
        )
    };
    let [lo, hi] = C_BID_BIGINT_STEP.to_le_bytes();
    let legacy = [LoadOne as u8, 2, CallBuiltin as u8, 4, lo, hi, 1, 2];
    assert_eq!(check(&legacy, 0), Some((2, 1)));
    assert_eq!(check(&legacy, 2), None);
    assert_eq!(check(&[IncDec as u8, 4, 1, 1], 2), Some((2, 1)));
    assert_eq!(check(&[IncDec as u8, 4, 1, 255], 0), Some((2, -1)));
    for (dst, old, delta, receiver) in [(4, 1, 0, 0), (4, 1, 2, 0), (4, 2, 1, 0), (4, 1, 1, 4)] {
        assert_eq!(check(&[IncDec as u8, dst, old, delta], receiver), None);
    }
}
