//! @ref LLP 0032.003#2.1 — guard a wrapper and its child before either write.
use super::*;

// @ref LLP 0032.003#2.1 — the inner write cannot change the wrapper's
// field when the two guarded receivers have different shapes.
#[derive(Clone, Copy, Debug)]
pub(super) struct ReceiverField {
    pub(super) shape: u32,
    pub(super) slot: u16,
    pub(super) counter: Option<(u16, i32)>,
    pub(super) result_slot: Option<u16>,
}

fn inline_slot(snap: &FeedbackSnapshot, ic: u8, shape: u32) -> Option<u16> {
    let &IcHint::MonoOwnInline { shape_id, slot } = snap.ic_hints.get(&ic)? else {
        return None;
    };
    (shape_id == shape && slot != u16::MAX).then_some(slot)
}

pub(super) struct ForwardedUpdate {
    pub(super) field: ReceiverField,
    pub(super) receiver: u32,
    pub(super) method: u32,
    pub(super) call_ic: u8,
}

pub(super) fn extended() -> bool {
    std::env::var_os("IBEX_JIT_NO_COUNTED_UPDATE").is_none()
}

pub(super) fn forwarded_update(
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
    // load_child checks the packed number before the deferred store.
    let (dst, by) = match update {
        [inc] => {
            let IncDec { dst, old, delta: by @ (-1 | 1) } = inc.op else {
                return None;
            };
            if old != value {
                return None;
            }
            (dst, i32::from(by))
        }
        [load, step] => {
            let LoadI8 { dst: unit, imm: by @ (-1 | 1) } = load.op else {
                return None;
            };
            let CallBuiltin { dst, bid: C_BID_BIGINT_STEP, base, argc: 2 } = step.op else {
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

// The last 8-byte argument scratch slot follows Reads' 64 bytes.
const OUTER: i32 = OFF_TMP_OUT - 72;
const PENDING: i32 = OUTER + 4;

impl ReceiverField {
    pub(super) fn load_child(self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov32_rr(SCR0, SCR0);
        let last = self
            .counter
            .map_or(self.slot, |(counter, _)| counter.max(self.slot));
        check_shape(a, self.shape, last + 1, None, miss);
        if let Some((counter, by)) = self.counter {
            // The child can read globals. Exclude an alias with the pending write.
            Source::Global.load(a, SCR1);
            a.cmp32_rr(SCR1, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
            a.jcc(Cc::Ne, miss);
            a.mov_mr32(Gpr::Rbp, OUTER, SCR0);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(counter),
            );
            check_number(a, miss);
            // Adding a multiple of eight preserves the tag. A signed
            // 32-bit overflow means the result needs more than 29 bits.
            a.mov_ri32(SCR1, by * 8);
            a.add32_rr(SCR0, SCR1);
            a.jcc(Cc::O, miss);
            a.mov_mr32(Gpr::Rbp, PENDING, SCR0);
            a.mov_rm32(SCR0, Gpr::Rbp, OUTER);
        }
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.slot),
        );
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
    }
}

// Both values are small integers at this point. No failure, allocation or
// observation can intervene between this write and the child's write.
pub(super) fn commit_counter(a: &mut X64Asm<'_>, counter: u16) {
    a.mov_rm32(SCR1, Gpr::Rbp, OUTER);
    a.mov_rm32(SCR2, Gpr::Rbp, PENDING);
    a.mov_mr32_sib(
        R_CAGE,
        SCR1,
        1,
        OBJ_OFF_SLOTS as i32 + 4 * i32::from(counter),
        SCR2,
    );
}

// @ref LLP 0029#3.2 — reserve each inlined frame, its register file and
// the corresponding native depth before bypassing a call.
pub(super) fn check_room(a: &mut X64Asm<'_>, regs: u16, frames: i32, miss: Label) {
    a.lea(SCR0, R_FP, frames * SIZE_CALL_FRAME as i32);
    a.mov_rm64(SCR1, R_VM, VM_OFF_FRAMES_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
    a.mov_rm64(SCR1, R_FP, FP_OFF_REGS as i32);
    a.lea_sib(SCR0, SCR1, SCR0, 8, i32::from(regs) * 8);
    a.mov_rm64(SCR1, R_VM, VM_OFF_REG_STACK_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_JIT_DEPTH as i32);
    a.cmp32_ri(SCR1, C_AOT_MAX_DEPTH as i32 - (frames - 1));
    a.jcc(Cc::Ae, miss);
}

#[test]
fn forwarded_steps_accept_both_encodings_and_require_an_intact_receiver() {
    use ibex_bc::Opcode::*;
    let mut snap = FeedbackSnapshot::default();
    for ic in [0, 1] {
        snap.ic_hints.insert(ic, IcHint::MonoOwnInline { shape_id: 7, slot: 2 });
    }
    let check = |update: &[u8], receiver| {
        let get = decode_all(&[GetById8 as u8, 1, receiver, 3, 0]).unwrap();
        let put = decode_all(&[PutById8 as u8, receiver, 4, 3, 1]).unwrap();
        count_step(&snap, 7, receiver, &get[0], &decode_all(update).unwrap(), &put[0])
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
