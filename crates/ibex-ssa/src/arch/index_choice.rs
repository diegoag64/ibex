//! @ref LLP 0032.003#2.1 — prove both arms of a bit-selected index
//! and the nested comparison. Each backend still verifies the final
//! method and excludes aliases with the field it writes.
use super::copy_walk::can_write;
use crate::abi::C_BID_BIGINT_STEP;
use crate::hir::CmpOp;
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op, decode_all, distinct_inline_caches};
use ibex_vm::Vm;
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Call {
    pub shape: u32,
    pub id: u32,
    pub slot: u16,
    pub overflow: bool,
    pub epoch: u32,
}

impl Call {
    pub(super) fn from_hint(feedback: &FeedbackSnapshot, ic: u8) -> Option<Self> {
        let IcHint::ProtoJsMethod {
            recv_shape_id: shape,
            fn_id: id,
            proto_mutation_epoch: epoch,
            holder_slot: slot,
            holder_is_overflow: overflow,
            proto_hops: 1,
        } = *feedback.ic_hints.get(&ic)?
        else {
            return None;
        };
        Some(Self {
            shape,
            id,
            epoch,
            slot,
            overflow,
        })
    }
}

fn own(feedback: &FeedbackSnapshot, ic: u8, shape: u32) -> Option<u16> {
    match *feedback.ic_hints.get(&ic)? {
        IcHint::MonoOwnInline { shape_id, slot } if shape_id == shape && slot < u16::MAX => {
            Some(slot)
        }
        _ => None,
    }
}

// The arms may differ only in the xor literal and index slot. All writes
// and the method lookup must be on the same objects in the same order.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Split {
    pub shape: u32,
    pub counter: Option<(u16, i32)>,
    pub field: u16,
    pub mask: u32,
    pub shift: u8,
    pub base: u16,
    pub method: Call,
    pub global: u32,
    pub capacity: u16,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Choice {
    pub xor: i32,
    pub index: u16,
    pub overflow: bool,
}

#[derive(Clone, Copy)]
enum Sym {
    Unknown,
    This,
    Field(u16),
    Step(u16, i32),
    Const(i32),
    Mask(u16, u32),
    Shift(u16, u8, i32),
    Stop,
    Test,
    Method(u16, Call),
    Global(u32, u16, bool),
    Result,
}

// Trace one value of the mask test. Counter equality always takes the
// nonzero edge here. At runtime a zero result resumes the original entry.
fn path(
    body: &[DecodedInst],
    feedback: &FeedbackSnapshot,
    zero: bool,
    disabled: &[u32],
) -> Option<(Split, Choice)> {
    use Sym::*;
    let mut regs = [Unknown; 256];
    let mut pos = 0;
    let mut shape = None;
    let mut counter = None;
    let mut step = None;
    let mut numeric = None;
    let mut capacity = 0;
    let mut read_method = false;
    let mut read_global = false;
    let mut predicate = None;
    let mut update = None;
    let mut action = None;
    for _ in 0..48 {
        let i = body.get(pos)?;
        // @ref LLP 0032.000#2.3 — do not cover a failed speculation.
        // An unrelated PC on the zero-counter path remains out of line.
        if disabled.contains(&(i.pc as u32)) {
            return None;
        }
        pos += 1;
        let r = |n: u8| regs[n as usize];
        if action.is_some() && !matches!(i.op, Op::Ret(_)) {
            return None;
        }
        let (dst, val) = match i.op {
            Op::LoadThis(dst) => (dst, This),
            Op::Mov { dst, src } => (dst, r(src)),
            Op::LoadZero(dst) => (dst, Const(0)),
            Op::LoadI8 { dst, imm } => (dst, Const(i32::from(imm))),
            Op::LoadI32 { dst, imm } => (dst, Const(imm)),
            Op::GetById { dst, obj, ic, .. } => match r(obj) {
                This => {
                    let IcHint::MonoOwnInline { shape_id, .. } = *feedback.ic_hints.get(&ic)?
                    else {
                        return None;
                    };
                    let f = own(feedback, ic, *shape.get_or_insert(shape_id))?;
                    capacity = capacity.max(f + 1);
                    if update.is_some_and(|(slot, _, _)| slot == f) {
                        return None;
                    }
                    let value = match counter {
                        Some((slot, by)) if slot == f => Step(f, by),
                        _ => Field(f),
                    };
                    (dst, value)
                }
                Field(base) if !read_method => {
                    read_method = true;
                    (dst, Method(base, Call::from_hint(feedback, ic)?))
                }
                _ => return None,
            },
            Op::GetGlobalById { dst, ic, .. } if !read_global => {
                read_global = true;
                let v = match *feedback.ic_hints.get(&ic)? {
                    IcHint::MonoOwnInline { shape_id, slot } => Global(shape_id, slot, false),
                    IcHint::MonoOwnOverflow { shape_id, ov_slot } => {
                        Global(shape_id, ov_slot, true)
                    }
                    _ => return None,
                };
                (dst, v)
            }
            // @ref LLP 0030.003#2 — require the same checked field and
            // pending counter write as the legacy two-argument step.
            Op::IncDec {
                dst,
                old,
                delta: by @ (-1 | 1),
            } if step.is_none() => {
                let Field(f) = r(old) else { return None };
                let by = i32::from(by);
                step = Some((f, by));
                (dst, Step(f, by))
            }
            Op::CallBuiltin {
                dst,
                bid: C_BID_BIGINT_STEP,
                base,
                argc: 2,
            } => {
                let (Field(f), Const(by)) = (r(base), r(base.checked_add(1)?)) else {
                    return None;
                };
                if !matches!(by, -1 | 1) || step.is_some() {
                    return None;
                }
                step = Some((f, by));
                (dst, Step(f, by))
            }
            Op::PutById { obj, val, ic, .. } if matches!(r(obj), This) => {
                let slot = own(feedback, ic, shape?)?;
                match r(val) {
                    Step(f, by) if f == slot && counter.is_none() && update.is_none() => {
                        counter = Some((f, by));
                    }
                    Shift(f, shift, xor) if f == slot && update.is_none() => {
                        update = Some((f, shift, xor));
                    }
                    _ => return None,
                }
                continue;
            }
            Op::BitAndI8N { dst, src, imm } => {
                let Field(f) = r(src) else { return None };
                if *numeric.get_or_insert(f) != f {
                    return None;
                }
                (dst, Mask(f, (imm as i32 as u32) << 3))
            }
            Op::ShrI8 { dst, src, imm } => {
                let Field(f) = r(src) else { return None };
                if *numeric.get_or_insert(f) != f {
                    return None;
                }
                (dst, Shift(f, imm & 31, 0))
            }
            Op::BitXor { dst, a, b } => {
                let (Shift(f, shift, xor), Const(k)) = (r(a), r(b)) else {
                    return None;
                };
                // A signed 29-bit xor of two signed 29-bit integers fits.
                (dst, Shift(f, shift, xor ^ k.checked_mul(8)?))
            }
            Op::Eq { dst, a, b } if matches!(r(b), Const(0)) => {
                let test = match r(a) {
                    Step(f, by) if counter == Some((f, by)) => Stop,
                    Mask(f, mask) if predicate.is_none() => {
                        predicate = Some((f, mask));
                        Test
                    }
                    _ => return None,
                };
                (dst, test)
            }
            Op::JFalse { cond, target } | Op::JTrue { cond, target } => {
                let value = match r(cond) {
                    Stop => false,
                    Test => zero,
                    _ => return None,
                };
                if value == matches!(i.op, Op::JTrue { .. }) {
                    if target <= i.pc {
                        return None;
                    }
                    pos = body.iter().position(|op| op.pc == target)?;
                }
                continue;
            }
            Op::CallThis1 {
                dst,
                callee,
                this_r,
                a0,
            } => {
                let (Method(base, method), Field(receiver), Global(global, index, overflow)) =
                    (r(callee), r(this_r), r(a0))
                else {
                    return None;
                };
                let (field, shift, xor) = update?;
                let (tested, mask) = predicate?;
                if step != counter
                    || numeric != Some(field)
                    || receiver != base
                    || field != tested
                    || field == base
                    || index == u16::MAX
                    || counter.is_some_and(|(n, _)| n == field || n == base)
                {
                    return None;
                }
                let split = Split {
                    shape: shape?,
                    counter,
                    field,
                    mask,
                    shift,
                    base,
                    method,
                    global,
                    capacity,
                };
                action = Some((
                    split,
                    Choice {
                        xor,
                        index,
                        overflow,
                    },
                ));
                (dst, Result)
            }
            Op::Ret(v) if matches!(r(v), Result) => return action,
            _ => return None,
        };
        regs[dst as usize] = val;
    }
    None
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Indexed {
    pub split: Split,
    pub zero: Choice,
    pub other: Choice,
    pub array: u16,
    pub element: Call,
    pub left: u16,
    pub peer: u16,
    pub peer_shape: u32,
    pub right: u16,
    pub choose: CmpOp,
}

pub(super) fn prove(vm: &Vm, module: u32, id: u32, snap: &FeedbackSnapshot) -> Option<Indexed> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    if meta.flags != 0
        || meta.exc_count != 0
        || meta.num_upvalues != 0
        || meta.code_len > 224
        || std::env::var_os("IBEX_JIT_NO_INDEXED_SELECT").is_some()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if !body.iter().any(|i| matches!(i.op, Op::ShrI8 { .. }))
        || !distinct_inline_caches(bytes, &body)
    {
        return None;
    }
    let disabled = &m.jit_despec_pcs[id as usize];
    let (split, zero) = path(&body, snap, true, disabled)?;
    let (second, other) = path(&body, snap, false, disabled)?;
    let method = split.method;
    if second != split
        || !can_write(vm, split.shape)
        || split.shape == method.shape
        || split.global == split.shape
        || m.funcs.get(method.id as usize)?.code.is_null()
        || !m.jit_despec_pcs[method.id as usize].is_empty()
    {
        return None;
    }
    // Check the whole indexed method. The nullish edge is unused because
    // we require an actual object before skipping the call. A destination
    // cannot clobber any register still needed by the comparison or return.
    let wrapper = v.function_meta(method.id)?;
    if wrapper.num_params != 1
        || wrapper.flags != 0
        || wrapper.exc_count != 0
        || wrapper.num_upvalues != 0
        || wrapper.code_len > 96
    {
        return None;
    }
    let bytes = v.function_code(&wrapper)?;
    let body = decode_all(bytes).ok()?;
    let [
        start,
        list,
        get,
        check,
        _,
        invoke,
        l,
        parent,
        r,
        cmp,
        branch,
        first,
        alt,
        last,
    ] = body.as_slice()
    else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: arr,
        ic: storage,
        ..
    } = list.op
    else {
        return None;
    };
    let Op::GetByVal {
        dst: item,
        obj: sequence,
        key: 0,
    } = get.op
    else {
        return None;
    };
    let Op::CallProp0 {
        obj: target,
        dst: ret,
        ic: call,
        ..
    } = invoke.op
    else {
        return None;
    };
    let Op::GetById {
        obj: lhs,
        dst: a,
        ic: left_ic,
        ..
    } = l.op
    else {
        return None;
    };
    let Op::GetById {
        obj: base,
        dst: peer,
        ic: owner,
        atom,
        ..
    } = parent.op
    else {
        return None;
    };
    let Op::GetById {
        obj: rhs,
        dst: b,
        ic: right_ic,
        ..
    } = r.op
    else {
        return None;
    };
    let (x, y, flag, choose) = match cmp.op {
        Op::Gt { a, b, dst } => (a, b, dst, CmpOp::Gt),
        Op::Ge { a, b, dst } => (a, b, dst, CmpOp::Ge),
        Op::Lt { a, b, dst } => (a, b, dst, CmpOp::Lt),
        Op::Le { a, b, dst } => (a, b, dst, CmpOp::Le),
        _ => return None,
    };
    let Op::GetById {
        dst: back,
        obj: other_base,
        atom: key,
        ..
    } = alt.op
    else {
        return None;
    };
    // A cold alternative may have no IC. Its key and receiver must match
    // the already checked peer read, with no intervening effects.
    if this == 0
        || arr == 0
        || obj != this
        || sequence != arr
        || item == this
        || !matches!(check.op, Op::JNotNullish { cond, target } if cond == item && target == invoke.pc)
        || target != item
        || lhs != item
        || base != this
        || rhs != peer
        || [arr, ret, a, peer, b, flag].contains(&this)
        || [ret, a, peer, b, flag].contains(&item)
        || [peer, b].contains(&a)
        || (x, y) != (a, b)
        || !matches!(branch.op, Op::JFalse { cond, target } if cond == flag && target == alt.pc)
        || first.op != Op::Ret(item)
        || other_base != this
        || atom != key
        || last.op != Op::Ret(back)
        || !distinct_inline_caches(bytes, &body)
    {
        return None;
    }
    let feedback = FeedbackSnapshot::capture_with_body(vm, module, method.id, None, &body);
    let array = own(&feedback, storage, method.shape)?;
    let element = Call::from_hint(&feedback, call)?;
    let left = own(&feedback, left_ic, element.shape)?;
    let peer = own(&feedback, owner, method.shape)?;
    let IcHint::MonoOwnInline {
        shape_id: peer_shape,
        slot: right,
    } = *feedback.ic_hints.get(&right_ic)?
    else {
        return None;
    };
    if element.epoch != method.epoch
        || right == u16::MAX
        || peer_shape == split.shape
        || [split.shape, method.shape, split.global].contains(&element.shape)
        || m.funcs.get(element.id as usize)?.code.is_null()
        || !m.jit_despec_pcs[element.id as usize].is_empty()
    {
        return None;
    }

    Some(Indexed {
        split,
        zero,
        other,
        array,
        element,
        left,
        peer,
        peer_shape,
        right,
        choose,
    })
}
