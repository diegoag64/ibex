//! @ref LLP 0007.019#2.2 — recognize forwarding constructors and field initializers
//! independently. Only the live property caches can connect them at a construction.

use crate::abi::FuncExecMeta;
use crate::builtin_ids::BuiltinId;
use ibex_bc::{
    Opcode,
    decode::{DecodedInst, DecodedOp::*, decode_all},
};

// Keep these in sync with FuncExecMeta in dispatch_abi.h.
const FORWARD: u8 = 1;
const FIELDS: u8 = 2;
const DIRECT: u8 = 3;
const NESTED: u8 = 4;
const ARGUMENT_FOLD: u8 = 5;
const RECORD_UPDATES: u8 = 7;
const MIXED: u8 = 8;
const SUPER_PREFIX: u8 = 9;
const APPEND_WRAPPER: u8 = 10;
const APPEND_CALLS: u8 = 11;
#[cfg(target_arch = "x86_64")]
const PARENT_CALL: u8 = 12;
const RETURN_APPEND: u8 = 13;
const UNARY_PREDICATE: u8 = 14;

// @ref LLP 0007.019#2.2 — calling either body with the wrong arity,
// or fetching an accessor in place of a data field, requires a real frame.
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
const FIELD_ARRAY_READ: u8 = 17;
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
const FORWARD_ARRAY_READ: u8 = 18;
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
const FIELD_CHOICE: u8 = 19;
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
const FIELD_NOT: u8 = 22;
#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
const FIELD_PUSH: u8 = 23;

#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
mod object_method;

#[cfg(all(target_arch = "aarch64", target_os = "macos"))]
fn short_read(ins: &[DecodedInst], params: u16, caches: u16) -> Option<u8> {
    let [load, field, read, ret] = ins else { return None };
    let LoadThis(this) = load.op else { return None };
    let GetById { dst: value, obj, ic: 0, .. } = field.op else { return None };
    let Ret(out) = ret.op else { return None };
    // An indexed read or forwarding call still needs the original argument.
    if obj != this || (params == 1 && (this == 0 || value == 0)) {
        return None;
    }
    let (kind, base, result) = match (params, caches, &read.op) {
        (0, 1, Not { dst, src }) => (FIELD_NOT, src, dst),
        (0, 1, GetLength { dst, obj }) | (1, 1, GetByVal { dst, obj, key: 0 }) => {
            (FIELD_ARRAY_READ, obj, dst)
        }
        (0, 2, CallProp0 { dst, obj, ic: 1, .. })
        | (1, 2, CallProp1 { dst, obj, a0: 0, ic: 1, .. }) => {
            (FORWARD_ARRAY_READ, obj, dst)
        }
        _ => return None,
    };
    (*base == value && *result == out).then_some(kind)
}

// @ref LLP 0007.019#2.2 — no effects other than the two potentially
// observable operations. Both have to hit the ordinary read-only caches.
fn unary_predicate(ins: &[DecodedInst]) -> Option<u32> {
    match ins {
        [get, test, ret] => {
            let GetGlobalById {
                dst: ctor, ic: 0, ..
            } = get.op
            else {
                return None;
            };
            let InstanceOf { dst, lhs: 0, rhs } = test.op else {
                return None;
            };
            (ctor != 0 && ctor == rhs && matches!(ret.op, Ret(r) if r == dst)).then_some(0)
        }
        [check, get, skip, empty, kind, literal, cmp, ret] => {
            let GetById {
                dst: field,
                obj: 0,
                ic: 0,
                ..
            } = get.op
            else {
                return None;
            };
            let TypeOf { dst: tag, src } = kind.op else {
                return None;
            };
            let LoadStr { dst: text, sid } = literal.op else {
                return None;
            };
            let StrictEq { dst, a, b } = cmp.op else {
                return None;
            };
            if src == field
                && text != tag
                && a == tag
                && b == text
                && matches!(check.op, JNullish { cond: 0, target } if target == empty.pc)
                && matches!(skip.op, Jmp { target } if target == kind.pc)
                && matches!(empty.op, LoadUndef(r) if r == field)
                && matches!(ret.op, Ret(r) if r == dst)
            {
                return sid.checked_add(1);
            }
            None
        }
        _ => None,
    }
}

pub(super) fn classify(f: &mut FuncExecMeta, code: &[u8], heap_limit: usize) {
    if code.len() > 192 || f.num_ics == 0 {
        return;
    }
    let Some(op) = code.first().and_then(|b| Opcode::from_u8(*b)) else {
        return;
    };
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    if op == Opcode::LoadThis && object_method::limit_guard(f, code) {
        f.pad0 = object_method::LIMIT_GUARD;
        return;
    }
    if f.flags & !ibex_bc::FUNC_FLAG_NEEDS_ARGC != 0 {
        return;
    }
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    if op == Opcode::LoadThis && code.len() <= 29 && f.flags == 0 && f.num_upvalues == 0
        && f.num_params <= 1 && f.num_ics <= 2
        && let Some(ins) = object_method::decode(code)
    {
        if f.num_params == 1 && f.num_ics == 2 && append_wrapper(&ins)
            && std::env::var_os("IBEX_JIT_NO_FIELD_PUSH").is_none()
        {
            f.pad0 = FIELD_PUSH;
            f.pad1 = u32::from(std::env::var_os("IBEX_JIT_NO_SAVED_PUSH").is_none());
            return;
        }
        if let Some(kind) = short_read(&ins, f.num_params, f.num_ics)
            && (kind == FIELD_NOT || std::env::var_os("IBEX_JIT_NO_FIELD_ARRAY").is_none())
            && (kind != FIELD_NOT || std::env::var_os("IBEX_JIT_NO_FIELD_NOT").is_none())
            && (kind != FORWARD_ARRAY_READ || std::env::var_os("IBEX_JIT_NO_FORWARD_ARRAY").is_none())
        {
            f.pad0 = kind;
            if kind == FORWARD_ARRAY_READ && f.num_params == 0 {
                f.pad1 = u32::from(std::env::var_os("IBEX_JIT_NO_FIELD_POP").is_none());
            }
            return;
        }
    }
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    if op == Opcode::LoadThis && f.flags == 0 && f.num_upvalues == 0
        && f.num_params == 0 && matches!(f.num_ics, 3 | 5) && code.len() <= 61
        && let Some(ins) = object_method::decode(code)
        && let Some(kind) = object_method::comparison(&ins, f.num_ics)
    {
        let disable = if kind == FIELD_CHOICE {
            "IBEX_JIT_NO_FIELD_CHOICE"
        } else {
            "IBEX_JIT_NO_FIELD_COMPARE"
        };
        if std::env::var_os(disable).is_none() {
            f.pad0 = kind;
        }
        return;
    }
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    if f.num_params == 2 && f.num_upvalues == 0 && f.flags == 0 && code.len() <= 45
        && matches!(op, Opcode::GetById8 | Opcode::GetById | Opcode::LoadThis)
        && let Some(ins) = object_method::decode(code)
        && let Some(kind) = object_method::select(&ins, f.num_ics)
        && std::env::var_os("IBEX_JIT_NO_ARG_SELECT").is_none()
    {
        f.pad0 = kind;
        return;
    }
    let plan = match op {
        Opcode::GetGlobalById8 | Opcode::GetGlobalById | Opcode::JNullish8 | Opcode::JNullish
            if f.num_ics == 1 && f.num_params == 1 && f.num_upvalues == 0 && f.flags == 0 =>
        {
            decode_all(code)
                .ok()
                .and_then(|ins| unary_predicate(&ins))
                .filter(|_| std::env::var_os("IBEX_JIT_NO_UNARY_PREDICATE").is_none())
                .map(|bits| (UNARY_PREDICATE, bits))
        }
        Opcode::GetGlobalById8 | Opcode::GetGlobalById if f.num_ics >= 4 && f.num_params > 0 => {
            decode_all(code)
                .ok()
                .and_then(|ins| record_updates(&ins, code))
                .map(|bits| (RECORD_UPDATES, bits))
        }
        Opcode::NewRestArray if f.num_params == 0 && f.num_ics == 1 => decode_all(code)
            .ok()
            .and_then(|ins| argument_fold(&ins))
            .map(|pc| (ARGUMENT_FOLD, pc)),
        Opcode::NewRestArray if f.num_params == 0 && f.num_ics == 2 => decode_all(code)
            .ok()
            .and_then(|ins| forward(&ins))
            .map(|keys| (FORWARD, keys)),
        Opcode::LoadThis if (1..=8).contains(&f.num_params) && f.num_params == f.num_ics => {
            decode_all(code)
                .ok()
                .and_then(|ins| fields(&ins, f.num_params as u8))
                .map(|mask| (FIELDS, mask))
        }
        Opcode::LoadThis
            if (1..=4).contains(&f.num_params) && f.num_ics > f.num_params && f.num_ics <= 23 =>
        {
            decode_all(code)
                .ok()
                .and_then(|ins| {
                    if cfg!(target_arch = "x86_64") && f.num_params == 1 && f.num_ics == 2
                        && f.num_upvalues == 0 && append_wrapper(&ins)
                    {
                        // @ref LLP 0032.002#2.4 — record a guarded path only
                        // after both live wrapper lookups succeed.
                        let share = std::env::var_os("IBEX_JIT_NO_APPEND_SHAPE").is_none();
                        return Some((APPEND_WRAPPER, u32::from(share)));
                    }
                    mixed(&ins, f.num_params as u8, f.num_ics as u8)
                        .map(|bits| (MIXED, bits))
                        .or_else(|| super_prefix(&ins, code, f.num_params).map(|pc| (SUPER_PREFIX, pc)))
                })
        }
        Opcode::LoadThis if f.num_params == 0 && (2..=9).contains(&f.num_ics) => decode_all(code)
            .ok()
            .and_then(|ins| {
                nested(&ins, f.num_ics as u8)
                    .map(|bits| (NESTED, bits))
                    .or_else(|| {
                        if !cfg!(any(target_arch = "x86_64",
                            all(target_arch = "aarch64", target_os = "macos"))) { return None }
                        append_calls(&ins, code).map(|bits| {
                            let kind = if bits >> 24 == 0 { APPEND_CALLS } else { RETURN_APPEND };
                            (kind, bits)
                        })
                    })
            }),
        _ => None,
    };
    #[cfg(target_arch = "x86_64")]
    let plan = plan.or_else(|| {
        if !matches!(op, Opcode::GetGlobalById8 | Opcode::GetGlobalById | Opcode::LoadThis)
            || !(2..=8).contains(&f.num_params)
            || !(3..=10).contains(&f.num_ics)
            || f.num_upvalues != 0
            || f.flags != 0
        {
            return None;
        }
        let bits = parent_call(&decode_all(code).ok()?, code, f.num_params as u8)?;
        std::env::var_os("IBEX_JIT_NO_PARENT_CALL").is_none().then_some((PARENT_CALL, bits))
    });
    if let Some((kind, data)) = plan
        && (kind != RETURN_APPEND || std::env::var_os("IBEX_JIT_NO_RETURN_APPEND").is_none())
        && (!matches!(kind, APPEND_CALLS | RETURN_APPEND)
            || std::env::var_os("IBEX_JIT_NO_PAIR_APPEND").is_none())
        && (kind != RECORD_UPDATES || std::env::var_os("IBEX_JIT_NO_RECORD_UPDATES").is_none())
        && (kind != ARGUMENT_FOLD || std::env::var_os("IBEX_JIT_NO_ARGUMENT_FOLD").is_none())
        && (kind != SUPER_PREFIX || std::env::var_os("IBEX_JIT_NO_SUPER_PREFIX").is_none())
        && (kind != MIXED || std::env::var_os("IBEX_JIT_NO_MIXED_INIT").is_none())
        && (kind != NESTED || std::env::var_os("IBEX_JIT_NO_INIT_NESTED").is_none())
        && (kind != FORWARD || std::env::var_os("IBEX_JIT_NO_INIT_FORWARD").is_none())
    {
        // A direct copy is also a valid forwarding target. Only a plain copy of
        // every argument can directly initialize a freshly allocated object.
        f.pad0 =
            if kind == FIELDS && data == 0 && std::env::var_os("IBEX_JIT_NO_INIT_DIRECT").is_none()
            {
                DIRECT
            } else {
                kind
            };
        // @ref LLP 0007.019#2.2 — reserve the high bit above the default
        // mask for pairs. Keep small heaps on their usual collection schedule.
        f.pad1 = if f.pad0 == DIRECT && f.num_params == 2
            && heap_limit >= ibex_heap::DEFAULT_MAX_HEAP_BYTES
            && std::env::var_os("IBEX_JIT_NO_DIRECT_PAIR").is_none()
        {
            // Bit 30 also admits the same layout in threaded dispatch and
            // in verified list copies. Both bits are outside the field mask.
            let chain = cfg!(target_arch = "x86_64")
                && std::env::var_os("IBEX_JIT_NO_COMPACT_CHAIN").is_none();
            (1 << 31) | (u32::from(chain) << 30)
        } else {
            data
        };
    }
}

// @ref LLP 0007.019#2.2 — Global.parent.call(this, ...parameters).
// Store the call and lookup PCs. All move sources are preserved parameters.
#[cfg(target_arch = "x86_64")]
fn parent_call(ins: &[DecodedInst], code: &[u8], params: u8) -> Option<u32> {
    let [prefix @ .., call, ret] = ins else { return None };
    let Call { base, argc, .. } = call.op else { return None };
    if !matches!(ret.op, RetUndef) || !(3..=9).contains(&argc) || base < params {
        return None;
    }
    let count = usize::from(argc - 1);
    let (setup, moves) = prefix.split_at(prefix.len().checked_sub(count)?);
    let [fields @ .., global, parent, method, this] = setup else { return None };
    let GetGlobalById { dst: owner, ic, .. } = global.op else { return None };
    let GetById { dst: target, obj, ic: link, .. } = parent.op else { return None };
    let GetById { dst: native, obj: from, ic: lookup, .. } = method.op else { return None };
    let LoadThis(receiver) = this.op else { return None };
    if owner < params || (obj, from, native) != (owner, target, base)
        || target != base.checked_add(1)? || receiver != base.checked_add(2)?
        || ![0, 3, 4, 5, 6, 7].contains(&ic) || (link, lookup) != (ic + 1, ic + 2)
    {
        return None;
    }
    for (i, inst) in moves.iter().enumerate() {
        let Mov { dst, src } = inst.op else { return None };
        if src >= params || dst != base.checked_add(3 + i as u8)? {
            return None;
        }
    }
    if !fields.is_empty() {
        // Optionally initialize a field from a global member and up to four from arguments.
        let [load, value, read, first, rest @ ..] = fields else { return None };
        let LoadThis(object) = load.op else { return None };
        let GetGlobalById { dst: source, ic: 0, .. } = value.op else { return None };
        let GetById { dst: field, obj, ic: 1, .. } = read.op else { return None };
        if object < params || source < params || field < params || [source, field].contains(&object)
            || obj != source || rest.len() + 3 != usize::from(ic)
            || !matches!(first.op, PutById { obj, val, ic: 2, .. } if obj == object && val == field)
            || code[value.pc] != Opcode::GetGlobalById8 as u8
            || code[read.pc] != Opcode::GetById8 as u8
            || code[first.pc] != Opcode::PutById8 as u8
        {
            return None;
        }
        for (i, inst) in rest.iter().enumerate() {
            let PutById { obj, val, ic, .. } = inst.op else { return None };
            if obj != object || val >= params || ic != 3 + i as u8
                || code[inst.pc] != Opcode::PutById8 as u8
            {
                return None;
            }
        }
    } else if ic != 0 {
        return None;
    }
    Some(call.pc as u32 | (global.pc as u32) << 8 | u32::from(ic) << 16)
}

// @ref LLP 0032.002#2.4 — either link of this.field.method(argument).
// Both fields have private caches. Neither read can destroy the argument.
fn append_wrapper(ins: &[DecodedInst]) -> bool {
    let [this, field, call, ret] = ins else { return false };
    let LoadThis(receiver) = this.op else { return false };
    let GetById { dst, obj, ic: 0, .. } = field.op else { return false };
    let CallProp1 { obj: owner, a0: 0, ic: 1, .. } = call.op else { return false };
    receiver != 0 && dst != 0 && obj == receiver && owner == dst && matches!(ret.op, RetUndef)
}

// @ref LLP 0032.002#2.4 — calls after LoadThis or a forwarded call.
// Use consecutive private caches and recover temporaries from CallThis1.
fn append_calls(ins: &[DecodedInst], code: &[u8]) -> Option<u32> {
    let LoadThis(arg) = ins.first()?.op else { return None };
    if !ibex_bc::decode::distinct_inline_caches(code, ins) {
        return None;
    }
    let site = |ops: &[DecodedInst], first: u8| {
        let [field, method, call, ..] = ops else { return None };
        let GetById { dst: recv, obj, ic: field_ic, .. } = field.op else { return None };
        let GetById { dst: fun, obj: from, atom, ic: method_ic } = method.op else { return None };
        let CallThis1 { dst, callee, this_r, a0 } = call.op else { return None };
        if (obj, from, callee, this_r, a0) != (arg, recv, fun, recv, arg)
            || recv == fun || [recv, fun, dst].contains(&arg)
            || (field_ic, method_ic) != (first, first + 1)
        {
            return None;
        }
        Some((call.pc as u32, atom))
    };
    // Store the continuation PC and first append cache in the high
    // bytes. Keep the global and up to four links in append_parent's path.
    let (ops, first, prefix) = if let GetGlobalById { dst, ic: 0, .. } = ins.get(1)?.op {
        let start = ins.iter().position(|op| matches!(op.op, CallThis1 { .. }))? + 1;
        let [_, _, chain @ .., method, call] = &ins[..start] else { return None };
        if !(1..=4).contains(&chain.len()) || dst == arg {
            return None;
        }
        let mut last = dst;
        for (i, link) in chain.iter().enumerate() {
            let GetById { dst, obj, ic, .. } = link.op else { return None };
            if obj != last || dst == arg || ic != 1 + i as u8 {
                return None;
            }
            last = dst;
        }
        let GetById { dst, obj, ic, .. } = method.op else { return None };
        let CallThis1 { dst: result, callee, this_r, a0 } = call.op else { return None };
        if (obj, ic, callee, this_r, a0) != (last, 1 + chain.len() as u8, dst, last, arg)
            || result == arg || [last, arg].contains(&dst)
        {
            return None;
        }
        let prefix = (ins.get(start)?.pc as u32) << 24 | u32::from(ic + 1) << 16;
        (&ins[start..], ic + 1, prefix)
    } else {
        (&ins[1..], 0, 0)
    };
    let (pc, key) = site(ops, first)?;
    if let Some((next, key2)) = site(&ops[3..], first + 2)
        && key == key2
    {
        return Some(prefix | pc | next << 8);
    }
    Some(prefix | pc)
}

// @ref LLP 0007.019#2.2 — Global.parent.call(this, arg) before a field
// assignment. The global temporary is overwritten by the native method.
// All remaining destinations can be recovered from CallThis2.
fn super_prefix(ins: &[DecodedInst], code: &[u8], params: u16) -> Option<u32> {
    let [this, global, parent, method, call, next, ..] = ins else {
        return None;
    };
    let LoadThis(receiver) = this.op else { return None };
    let GetGlobalById { dst: owner, ic: 0, .. } = global.op else { return None };
    let GetById { dst: base, obj, ic: 1, .. } = parent.op else { return None };
    let GetById { dst: native, obj: from, ic: 2, .. } = method.op else { return None };
    let CallThis2 { callee, this_r, a0, a1, .. } = call.op else { return None };
    if (obj, from, native) != (owner, base, owner)
        || (callee, this_r, a0) != (native, base, receiver)
        || [native, base].contains(&receiver)
        || native == base
        || [native, base, receiver].contains(&a1)
        || u16::from(a1) >= params
        || !matches!(next.op, PutById { .. })
        || !ibex_bc::decode::distinct_inline_caches(code, ins)
    {
        return None;
    }
    let mut bits = next.pc as u32;
    if cfg!(target_arch = "x86_64")
        && let CallThis2 { dst, .. } = call.op
        && dst != receiver
        && let Some(n) = method_fields(&ins[5..], receiver)
        && std::env::var_os("IBEX_JIT_NO_PARENT_METHOD").is_none()
    {
        bits |= n << 8;
        if cfg!(unix) && std::env::var_os("IBEX_JIT_NO_PARENT_PROBE").is_none() {
            bits |= 1 << 16;
            if std::env::var_os("IBEX_JIT_NO_PARENT_HEADER").is_none() {
                bits |= 1 << 20;
            }
            // @ref LLP 0032.002#2.1 — the input shape can identify a
            // previously checked sequence of ordinary inline writes.
            if n <= 2 && std::env::var_os("IBEX_JIT_NO_PARENT_FIELDS").is_none() {
                bits |= 1 << 18;
                if !matches!(ins[5 + n as usize].op, LoadFalse(_)) {
                    bits |= 1 << 19;
                }
            }
            if std::env::var_os("IBEX_JIT_NO_APPEND_RETURN").is_none() {
                bits |= 1 << 17;
                // @ref LLP 0032.002#2.1 — allow an entirely guarded append and return.
                if std::env::var_os("IBEX_JIT_NO_APPEND_LEAF").is_none() {
                    bits |= 1 << 21;
                }
            }
        }
    }
    Some(bits)
}

// @ref LLP 0007.019#2.2 — one or more live inputs, then a literal or
// global member, then a method of the receiver. Preserve every temporary.
fn method_fields(ins: &[DecodedInst], receiver: u8) -> Option<u32> {
    let count = ins.iter().take_while(|d| matches!(d.op, PutById { .. })).count();
    if !(1..=4).contains(&count) {
        return None;
    }
    let mut ic = 3;
    for d in &ins[..count] {
        let PutById { obj, ic: site, .. } = d.op else { return None };
        if obj != receiver || site != ic {
            return None;
        }
        ic += 1;
    }
    let (first, rest) = ins[count..].split_first()?;
    let (value, rest) = match first.op {
        LoadFalse(dst) => (dst, rest),
        GetGlobalById { dst: owner, ic: from, .. } => {
            let (get, tail) = rest.split_first()?;
            let GetById { obj, dst, ic: site, .. } = get.op else { return None };
            if owner == receiver || obj != owner || from != ic || site != ic + 1 {
                return None;
            }
            ic += 2;
            (dst, tail)
        }
        _ => return None,
    };
    let [last, method, ..] = rest else { return None };
    let PutById { obj, val, ic: put, .. } = last.op else { return None };
    let CallProp0 { obj: base, ic: call, .. } = method.op else { return None };
    (value != receiver && (obj, val, put) == (receiver, value, ic)
        && (base, call) == (receiver, ic + 1)).then_some(count as u32)
}

// @ref LLP 0007.019#2.2 — one independent source per field, including
// exactly one zero-argument construction. All ICs are private, in order.
// Nibbles 1..4 copy arguments, 5..8 apply || 0, 9..13 encode literals,
// 14 reads Global.key, and 15 constructs the nested object.
fn mixed(ins: &[DecodedInst], params: u8, caches: u8) -> Option<u32> {
    let mut receivers = [false; 256];
    let mut next = 0;
    let mut count = 0;
    let mut nested = false;
    let mut bits = 0u32;
    let mut i = 0;
    while let Some(inst) = ins.get(i) {
        let temp = |r: u8| r >= params && !receivers[r as usize];
        let (value, tag) = match inst.op {
            LoadThis(r) if r >= params => {
                receivers[r as usize] = true;
                i += 1;
                continue;
            }
            RetUndef if nested && next == caches && i + 1 == ins.len() => return Some(bits),
            PutById { val, .. } if val < params => (val, 1 + val),
            Mov { dst, src } if src < params && temp(dst) => {
                let JTrue { cond, target } = ins.get(i + 1)?.op else {
                    return None;
                };
                if cond != dst
                    || !matches!(ins.get(i+2)?.op, LoadZero(d) if d == dst)
                    || target != ins.get(i + 3)?.pc
                {
                    return None;
                }
                i += 3;
                (dst, 5 + src)
            }
            GetGlobalById { dst: owner, ic, .. } if ic == next && temp(owner) => {
                next += 1;
                match ins.get(i + 1)?.op {
                    GetById { dst, obj, ic, .. } if obj == owner && ic == next && temp(dst) => {
                        next += 1;
                        i += 2;
                        (dst, 14)
                    }
                    LoadUndef(r) if !nested && Some(r) == owner.checked_add(1) && temp(r) => {
                        let Construct { dst, base, argc: 0 } = ins.get(i + 2)?.op else {
                            return None;
                        };
                        if base != owner || !temp(dst) {
                            return None;
                        }
                        nested = true;
                        i += 3;
                        (dst, 15)
                    }
                    _ => return None,
                }
            }
            _ => {
                let (r, tag) = match inst.op {
                    LoadZero(r) => (r, 9),
                    LoadNull(r) => (r, 10),
                    LoadTrue(r) => (r, 11),
                    LoadFalse(r) => (r, 12),
                    LoadUndef(r) => (r, 13),
                    _ => return None,
                };
                if !temp(r) {
                    return None;
                }
                i += 1;
                (r, tag)
            }
        };
        let PutById { obj, val, ic, .. } = ins.get(i)?.op else {
            return None;
        };
        if !receivers[obj as usize] || val != value || ic != next || count == 8 {
            return None;
        }
        bits |= u32::from(tag) << (count * 4);
        next += 1;
        count += 1;
        i += 1;
    }
    None
}

// @ref LLP 0007.019#2.2 — this.field = new Global[.key ...](literals).
// A zero mask is reserved for native construction. Each guest argument
// has a nonzero tag, so no guest call can recursively enter this plan.
fn nested(ins: &[DecodedInst], n: u8) -> Option<u32> {
    let [this, global, body @ .., construct, put, ret] = ins else {
        return None;
    };
    let LoadThis(receiver) = this.op else {
        return None;
    };
    let GetGlobalById {
        dst: mut owner,
        ic: 0,
        ..
    } = global.op
    else {
        return None;
    };
    let Construct {
        dst,
        base,
        argc: argc @ 0..=8,
    } = construct.op
    else {
        return None;
    };
    let PutById { obj, val, ic, .. } = put.op else {
        return None;
    };
    if receiver == owner
        || dst == receiver
        || (obj, val, ic) != (receiver, dst, n - 1)
        || !matches!(ret.op, RetUndef)
    {
        return None;
    }
    let (keys, loads) = body.split_at_checked(usize::from(n - 2))?;
    for (i, key) in keys.iter().enumerate() {
        let GetById { dst, obj, ic, .. } = key.op else {
            return None;
        };
        if obj != owner || receiver == dst || usize::from(ic) != i + 1 {
            return None;
        }
        owner = dst;
    }
    let [placeholder, args @ ..] = loads else {
        return None;
    };
    if owner != base
        || args.len() != usize::from(argc)
        || !matches!(placeholder.op, LoadUndef(r) if r != receiver && Some(r) == base.checked_add(1))
    {
        return None;
    }
    let mut bits = 0;
    for (i, arg) in args.iter().enumerate() {
        let (reg, tag) = match arg.op {
            LoadZero(r) => (r, 1),
            LoadI8 { dst, imm: 1 } => (dst, 2),
            LoadNull(r) => (r, 3),
            LoadUndef(r) => (r, 4),
            LoadTrue(r) => (r, 5),
            LoadFalse(r) => (r, 6),
            _ => return None,
        };
        if reg == receiver || usize::from(reg) != usize::from(base) + 2 + i {
            return None;
        }
        bits |= tag << (4 * i);
    }
    if bits == 0 && std::env::var_os("IBEX_JIT_NO_EMPTY_FIELD").is_some() {
        return None;
    }
    Some(bits)
}

// @ref LLP 0007.019#2.2 — a descending fold over this frame's arguments.
// Record the final return PC. The global and both writes are checked live.
fn argument_fold(ins: &[DecodedInst]) -> Option<u32> {
    let [
        rest,
        copy,
        tag,
        init,
        args,
        length,
        start,
        zero,
        test,
        leave,
        global,
        undef,
        read,
        tail,
        new,
        dec,
        back,
        ret,
    ] = ins
    else {
        return None;
    };
    let NewRestArray {
        dst: array,
        start: 0,
    } = rest.op
    else {
        return None;
    };
    let Mov { dst: base, src } = copy.op else {
        return None;
    };
    let CallBuiltin {
        dst: tagged,
        bid,
        base: input,
        argc: 1,
    } = tag.op
    else {
        return None;
    };
    let LoadNull(acc) = init.op else { return None };
    let Mov {
        dst: list,
        src: owner,
    } = args.op
    else {
        return None;
    };
    let GetLength { dst: len, obj } = length.op else {
        return None;
    };
    let AddI8N {
        dst: index,
        src: from,
        imm: -1,
    } = start.op
    else {
        return None;
    };
    if src != array
        || base != input
        || bid != BuiltinId::TagArgumentsObj as u16
        || owner != tagged
        || obj != list
        || from != len
        || tagged == acc
        || [list, len, index].contains(&acc)
        || list == len
        || list == index
    {
        return None;
    }

    let LoadZero(lo) = zero.op else { return None };
    let GetGlobalById {
        dst: ctor, ic: 0, ..
    } = global.op
    else {
        return None;
    };
    let placeholder = ctor.checked_add(1)?;
    let head = ctor.checked_add(2)?;
    let next = ctor.checked_add(3)?;
    if [acc, list, index]
        .into_iter()
        .any(|r| r == lo || (ctor..=next).contains(&r))
        || test.op
            != (JLeN {
                a: lo,
                b: index,
                target: global.pc,
            })
        || leave.op != (Jmp { target: ret.pc })
        || undef.op != LoadUndef(placeholder)
        || read.op
            != (GetByVal {
                dst: head,
                obj: list,
                key: index,
            })
        || tail.op
            != (Mov {
                dst: next,
                src: acc,
            })
        || new.op
            != (Construct {
                dst: acc,
                base: ctor,
                argc: 2,
            })
        || dec.op
            != (AddI8N {
                dst: index,
                src: index,
                imm: -1,
            })
        || back.op != (Jmp { target: zero.pc })
        || ret.op != Ret(acc)
    {
        return None;
    }
    u32::try_from(ret.pc).ok()
}

// @ref LLP 0007.019#2.2 — a fresh result receives independent arithmetic
// updates and is then returned. The first read identifies the input record,
// the first operation identifies the other input, and only the return is live.
fn record_updates(ins: &[DecodedInst], code: &[u8]) -> Option<u32> {
    let (ret, prefix) = ins.split_last()?;
    let Ret(result) = ret.op else { return None };
    let ctor = prefix
        .iter()
        .rposition(|d| matches!(d.op, Construct { dst, .. } if dst == result))?;
    let body = &prefix[ctor + 1..];
    let start = body.first()?.pc;
    let pair = matches!(body.get(1)?.op, GetById { .. });
    let width = if pair { 4 } else { 3 };
    let count = body.len() / width;
    if !(2..=8).contains(&count) || body.len() != width * count {
        return None;
    }
    let GetById { obj: left, .. } = body[0].op else {
        return None;
    };
    let first = body[width - 2];
    let right = if pair {
        let GetById { obj, .. } = body[1].op else {
            return None;
        };
        obj
    } else {
        match first.op {
            Add { b, .. } | Sub { b, .. } | Mul { b, .. } | Div { b, .. } => b,
            _ => return None,
        }
    };
    if result == left || result == right {
        return None;
    }
    let temp = |r| ![result, left, right].contains(&r);
    for group in body.chunks_exact(width) {
        let GetById {
            dst: a, obj, atom, ..
        } = group[0].op
        else {
            return None;
        };
        let op = group[width - 2];
        if group[0].len != 5 || obj != left || !temp(a) || op.opcode != first.opcode {
            return None;
        }
        let b = if pair {
            let GetById {
                dst,
                obj,
                atom: key,
                ..
            } = group[1].op
            else {
                return None;
            };
            if group[1].len != 5 || obj != right || key != atom || !temp(dst) || dst == a {
                return None;
            }
            dst
        } else {
            right
        };
        let (Add { dst, a: x, b: y }
        | Sub { dst, a: x, b: y }
        | Mul { dst, a: x, b: y }
        | Div { dst, a: x, b: y }) = op.op
        else {
            return None;
        };
        let put = group[width - 1];
        let PutById {
            obj,
            val,
            atom: key,
            ..
        } = put.op
        else {
            return None;
        };
        if op.len != 4
            || (x, y) != (a, b)
            || !temp(dst)
            || put.len != 5
            || obj != result
            || val != dst
            || key != atom
        {
            return None;
        }
    }
    // A write cache identifies the matching reads only if no other
    // instruction can populate it. Verification bounds the indices but
    // does not require distinct ones, including before the constructor.
    if !ibex_bc::decode::distinct_inline_caches(code, ins) {
        return None;
    }
    let depth = if left <= 1
        && right <= 1
        && std::env::var_os("IBEX_JIT_NO_RECORD_FACTORY").is_none()
    {
        record_prefix(&prefix[..=ctor], count).unwrap_or_default()
    } else {
        0
    };
    // @ref LLP 0007.019#2.2 — bit 17 selects the three-field factory path.
    let grouped = depth != 0 && count == 3 && std::env::var_os("IBEX_JIT_NO_RECORD_TRIPLE").is_none();
    // @ref LLP 0032.002#2.1 — the prepared entry can share the same verified body.
    let prepared = depth != 0 && std::env::var_os("IBEX_JIT_NO_PREPARED_FACTORY").is_none();
    let compact = depth != 0 && std::env::var_os("IBEX_JIT_NO_FACTORY_LINK").is_none();
    Some(start as u32 | ((count as u32) << 8) | ((pair as u32) << 16)
        | ((grouped as u32) << 17) | ((prepared as u32) << 18) | ((compact as u32) << 19)
        | (u32::from(depth) << 24))
}

// @ref LLP 0007.019#2.2 — a pure prefix over a global chain and zero
// literals can be retried from entry. Both input registers must survive.
fn record_prefix(prefix: &[DecodedInst], n: usize) -> Option<u8> {
    let (keys, tail) = prefix.split_at_checked(prefix.len().checked_sub(n + 2)?)?;
    let (first, rest) = keys.split_first()?;
    let GetGlobalById {
        dst: mut owner,
        ic: 0,
        ..
    } = first.op
    else {
        return None;
    };
    if owner < 2 {
        return None;
    }
    for (i, key) in rest.iter().enumerate() {
        let GetById { dst, obj, ic, .. } = key.op else {
            return None;
        };
        if obj != owner || dst < 2 || usize::from(ic) != i + 1 {
            return None;
        }
        owner = dst;
    }
    let [hole, zeros @ .., ctor] = tail else {
        return None;
    };
    if !matches!(hole.op, LoadUndef(r) if Some(r)==owner.checked_add(1))
        || !matches!(ctor.op, Construct {base, argc, ..} if base==owner && usize::from(argc)==n)
        || !zeros
            .iter()
            .enumerate()
            .all(|(i, d)| matches!(d.op, LoadZero(r) if usize::from(r)==usize::from(owner)+2+i))
    {
        return None;
    }
    u8::try_from(keys.len()).ok()
}

fn forward(ins: &[DecodedInst]) -> Option<u32> {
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
fn fields(ins: &[DecodedInst], n: u8) -> Option<u32> {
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

#[test]
fn mixed_fields_reject_clobbered_inputs_and_reused_caches() {
    #[rustfmt::skip]
    let code = [
        Opcode::LoadThis as u8, 2,
        Opcode::GetGlobalById8 as u8, 3, 5, 0,
        Opcode::LoadUndef as u8, 4,
        Opcode::Construct as u8, 5, 3, 0,
        Opcode::PutById8 as u8, 2, 5, 6, 1,
        Opcode::GetGlobalById8 as u8, 3, 7, 2,
        Opcode::GetById8 as u8, 5, 3, 8, 3,
        Opcode::PutById8 as u8, 2, 5, 9, 4,
        Opcode::PutById8 as u8, 2, 1, 10, 5,
        Opcode::RetUndef as u8,
    ];
    let check = |code: &[u8]| mixed(&decode_all(code).unwrap(), 2, 6);
    assert_eq!(check(&code), Some(0x2ef));
    for (i, operand) in [
        (1, 1), (3, 2), (7, 2), (9, 2), (10, 4), (11, 1), (14, 3),
        (16, 0), (18, 1), (20, 1), (22, 2), (23, 4), (25, 2), (30, 5),
    ] {
        let mut bad = code;
        bad[i] = operand;
        assert_eq!(check(&bad), None, "accepted operand {i}");
    }
}

#[test]
fn nested_constructor_preserves_receiver_arguments_and_cache_order() {
    fn check(receiver: u8, from: u8, ic: u8, arg: u8, result: u8) -> Option<u32> {
        #[rustfmt::skip]
        let code = [
            Opcode::LoadThis as u8, receiver,
            Opcode::GetGlobalById8 as u8, 7, 3, 0,
            Opcode::GetById8 as u8, 3, from, 14, ic,
            Opcode::LoadUndef as u8, 4,
            Opcode::LoadZero as u8, arg,
            Opcode::Construct as u8, 1, 3, 1,
            Opcode::PutById8 as u8, receiver, result, 9, 2,
            Opcode::RetUndef as u8,
        ];
        nested(&decode_all(&code).unwrap(), 3)
    }
    assert_eq!(check(2, 7, 1, 5, 1), Some(1));
    for r in [1, 3, 4, 5, 7] {
        assert_eq!(check(r, 7, 1, 5, 1), None);
    }
    assert_eq!(check(2, 2, 1, 5, 1), None);
    assert_eq!(check(2, 7, 0, 5, 1), None);
    assert_eq!(check(2, 7, 1, 3, 1), None);
    assert_eq!(check(2, 7, 1, 5, 7), None);
}

#[test]
fn argument_fold_requires_the_original_values_edges_and_call_window() {
    let [lo, hi] = (BuiltinId::TagArgumentsObj as u16).to_le_bytes();
    #[rustfmt::skip]
    let code = [
        Opcode::NewRestArray as u8, 0, 0,
        Opcode::Mov as u8, 5, 0,
        Opcode::CallBuiltin as u8, 1, lo, hi, 5, 1,
        Opcode::LoadNull as u8, 2,
        Opcode::Mov as u8, 3, 1,
        Opcode::GetLength as u8, 5, 3,
        Opcode::AddI8N as u8, 4, 5, 255,
        Opcode::LoadZero as u8, 6,
        Opcode::JLeN8 as u8, 6, 4, 6,
        Opcode::Jmp8 as u8, 25,
        Opcode::GetGlobalById8 as u8, 6, 8, 0,
        Opcode::LoadUndef as u8, 7,
        Opcode::GetByVal as u8, 8, 3, 4,
        Opcode::Mov as u8, 9, 2,
        Opcode::Construct as u8, 2, 6, 2,
        Opcode::AddI8N as u8, 4, 4, 255,
        Opcode::Jmp8 as u8, (-29i8) as u8,
        Opcode::Ret as u8, 2,
    ];
    let check = |bytes: &[u8]| argument_fold(&decode_all(bytes).unwrap());
    assert_eq!(check(&code), Some(55));
    for (offset, value) in [
        (2, 1),
        (10, 0),
        (13, 1),
        (15, 2),
        (18, 3),
        (21, 3),
        (23, 1),
        (25, 2),
        (29, 4),
        (31, 23),
        (35, 1),
        (37, 8),
        (40, 2),
        (41, 3),
        (44, 4),
        (46, 4),
        (48, 1),
        (52, 1),
        (54, (-27i8) as u8),
        (56, 3),
    ] {
        let mut bad = code;
        bad[offset] = value;
        assert_eq!(check(&bad), None, "byte {offset}");
    }
}

#[test]
fn record_updates_need_distinct_caches_even_before_the_constructor() {
    let mut code = vec![Opcode::GetGlobalById8 as u8, 3, 0, 0];
    code.extend([Opcode::GetById8 as u8, 3, 3, 1, 1]);
    code.extend([Opcode::Construct as u8, 2, 3, 0]);
    for i in [0, 1] {
        code.extend([Opcode::GetById8 as u8, 3, 0, i + 2, 2 + i * 2]);
        code.extend([Opcode::Mul as u8, 3, 3, 1]);
        code.extend([Opcode::PutById8 as u8, 2, 3, i + 2, 3 + i * 2]);
    }
    code.extend([Opcode::Ret as u8, 2]);
    let plan = |bytes: &[u8]| record_updates(&decode_all(bytes).unwrap(), bytes);
    assert!(plan(&code).is_some());
    code[8] = 3;
    assert_eq!(plan(&code), None);
}

#[test]
fn record_factory_requires_intact_inputs_and_a_zero_argument_window() {
    fn check(dst: u8, from: u8, ic: u8, zero: u8, argc: u8) -> Option<u8> {
        #[rustfmt::skip]
        let code = [
            Opcode::GetGlobalById8 as u8, dst, 3, 0,
            Opcode::GetById8 as u8, 3, from, 14, ic,
            Opcode::LoadUndef as u8, 4,
            Opcode::LoadZero as u8, 5,
            Opcode::LoadZero as u8, zero,
            Opcode::Construct as u8, 2, 3, argc,
        ];
        record_prefix(&decode_all(&code).unwrap(), 2)
    }
    assert_eq!(check(7, 7, 1, 6, 2), Some(2));
    assert_eq!(check(1, 1, 1, 6, 2), None);
    assert_eq!(check(7, 2, 1, 6, 2), None);
    assert_eq!(check(7, 7, 0, 6, 2), None);
    assert_eq!(check(7, 7, 1, 5, 2), None);
    assert_eq!(check(7, 7, 1, 6, 1), None);
}

#[test]
fn super_prefix_requires_the_same_receiver_method_argument_and_private_caches() {
    #[rustfmt::skip]
    let code = [
        Opcode::LoadThis as u8, 7,
        Opcode::GetGlobalById8 as u8, 4, 3, 0,
        Opcode::GetById8 as u8, 3, 4, 5, 1,
        Opcode::GetById8 as u8, 4, 3, 6, 2,
        Opcode::CallThis2 as u8, 2, 4, 3, 7, 1,
        Opcode::PutById8 as u8, 7, 0, 7, 3,
        Opcode::RetUndef as u8,
    ];
    let check = |code: &[u8]| super_prefix(&decode_all(code).unwrap(), code, 2);
    assert_eq!(check(&code), Some(22));
    for (offset, register) in [
        (1, 4), (3, 3), (5, 4), (7, 7), (8, 3), (10, 4), (12, 2), (13, 4),
        (15, 4), (18, 3), (19, 4), (20, 1), (21, 4), (26, 2),
    ] {
        let mut bad = code;
        bad[offset] = register;
        assert_eq!(check(&bad), None, "byte {offset}");
    }
}

#[test]
fn append_calls_recover_every_temporary_and_preserve_the_argument() {
    #[rustfmt::skip]
    let code = [
        Opcode::LoadThis as u8, 4,
        Opcode::GetById8 as u8, 1, 4, 7, 0,
        Opcode::GetById8 as u8, 2, 1, 8, 1,
        Opcode::CallThis1 as u8, 0, 2, 1, 4,
        Opcode::GetById8 as u8, 1, 4, 9, 2,
        Opcode::GetById8 as u8, 2, 1, 8, 3,
        Opcode::CallThis1 as u8, 0, 2, 1, 4,
        Opcode::RetUndef as u8,
    ];
    let check = |code: &[u8]| append_calls(&decode_all(code).unwrap(), code);
    assert_eq!(check(&code), Some(12 | 27 << 8));
    for (offset, register) in [
        (1, 1), (3, 4), (4, 3), (6, 1), (8, 4), (9, 4), (13, 4),
        (14, 1), (15, 2), (16, 0), (26, 0),
    ] {
        let mut bad = code;
        bad[offset] = register;
        assert_eq!(check(&bad), None, "byte {offset}");
    }
    for (offset, register) in [(18, 4), (19, 2), (23, 1), (25, 5), (28, 4), (31, 0)] {
        let mut bad = code;
        bad[offset] = register;
        assert_eq!(check(&bad), Some(12), "byte {offset}");
    }
}

#[test]
fn return_append_requires_an_intact_path_and_private_continuation() {
    #[rustfmt::skip]
    let code = [
        Opcode::LoadThis as u8, 4,
        Opcode::GetGlobalById8 as u8, 3, 5, 0,
        Opcode::GetById8 as u8, 2, 3, 6, 1,
        Opcode::GetById as u8, 1, 2, 7, 0, 2,
        Opcode::GetById8 as u8, 2, 1, 8, 3,
        Opcode::CallThis1 as u8, 0, 2, 1, 4,
        Opcode::GetById8 as u8, 1, 4, 9, 4,
        Opcode::GetById8 as u8, 2, 1, 8, 5,
        Opcode::CallThis1 as u8, 0, 2, 1, 4,
        Opcode::RetUndef as u8,
    ];
    let check = |code: &[u8]| append_calls(&decode_all(code).unwrap(), code);
    assert_eq!(check(&code), Some(37 | 4 << 16 | 27 << 24));
    for (offset, register) in [
        (3, 4), (5, 6), (7, 4), (8, 2), (10, 0), (12, 4), (13, 1), (16, 5),
        (18, 1), (18, 4), (19, 3), (21, 6), (23, 4), (24, 1), (25, 2),
        (26, 1), (28, 4), (29, 1), (31, 1), (33, 1), (34, 3), (36, 7), (41, 3),
    ] {
        let mut bad = code;
        bad[offset] = register;
        assert_eq!(check(&bad), None, "byte {offset}");
    }
}

#[test]
fn append_wrapper_preserves_the_original_first_argument() {
    #[rustfmt::skip]
    let code = [
        Opcode::LoadThis as u8, 3,
        Opcode::GetById8 as u8, 2, 3, 7, 0,
        Opcode::CallProp1_8 as u8, 1, 2, 0, 8, 1,
        Opcode::RetUndef as u8,
    ];
    let check = |code: &[u8]| append_wrapper(&decode_all(code).unwrap());
    assert!(check(&code));
    for (offset, register) in [(1, 0), (3, 0), (4, 1), (6, 1), (9, 3), (10, 2), (12, 0)] {
        let mut bad = code;
        bad[offset] = register;
        assert!(!check(&bad), "byte {offset}");
    }
}

#[test]
#[cfg(target_arch = "x86_64")]
fn parent_call_preserves_parameters_and_all_lookup_temporaries() {
    #[rustfmt::skip]
    let code = [
        Opcode::LoadThis as u8, 10,
        Opcode::GetGlobalById8 as u8, 4, 1, 0,
        Opcode::GetById8 as u8, 3, 4, 2, 1,
        Opcode::PutById8 as u8, 10, 3, 3, 2,
        Opcode::PutById8 as u8, 10, 0, 4, 3,
        Opcode::GetGlobalById8 as u8, 9, 5, 4,
        Opcode::GetById8 as u8, 5, 9, 6, 5,
        Opcode::GetById8 as u8, 4, 5, 7, 6,
        Opcode::LoadThis as u8, 6,
        Opcode::Mov as u8, 7, 1,
        Opcode::Mov as u8, 8, 0,
        Opcode::Call as u8, 3, 4, 3,
        Opcode::RetUndef as u8,
    ];
    let check = |code: &[u8]| parent_call(&decode_all(code).unwrap(), code, 2);
    assert_eq!(check(&code), Some(43 | 21 << 8 | 4 << 16));
    for (offset, register) in [
        (1, 0), (3, 10), (7, 10), (8, 2), (12, 3), (13, 1), (18, 3),
        (20, 2), (22, 1), (24, 3), (26, 4), (27, 8), (31, 5), (32, 4),
        (34, 3), (36, 5), (38, 6), (39, 2), (41, 9), (42, 8), (45, 3), (46, 2),
    ] {
        let mut bad = code;
        bad[offset] = register;
        assert_eq!(check(&bad), None, "byte {offset}");
    }
}

#[test]
fn parent_method_needs_private_writes_and_a_preserved_receiver() {
    #[rustfmt::skip]
    let code = [
        Opcode::PutById8 as u8, 7, 0, 7, 3,
        Opcode::LoadFalse as u8, 2,
        Opcode::PutById8 as u8, 7, 2, 8, 4,
        Opcode::CallProp0_8 as u8, 2, 7, 9, 5,
        Opcode::RetUndef as u8,
    ];
    let check = |code: &[u8]| method_fields(&decode_all(code).unwrap(), 7);
    assert_eq!(check(&code), Some(1));
    for (offset, register) in [(1, 0), (4, 2), (6, 7), (8, 0), (9, 0), (11, 3), (14, 0), (16, 4)] {
        let mut bad = code;
        bad[offset] = register;
        assert_eq!(check(&bad), None, "byte {offset}");
    }
}

#[cfg(all(test, target_arch = "aarch64", target_os = "macos"))]
#[test]
fn field_reads_need_the_original_inputs_and_both_return_paths() {
    use Opcode as Op;
    let indexed = [
        Op::LoadThis as u8, 3,
        Op::GetById8 as u8, 2, 3, 0, 0,
        Op::GetByVal as u8, 1, 2, 0,
        Op::Ret as u8, 1,
    ];
    let check = |code: &[u8]| short_read(&decode_all(code).unwrap(), 1, 1);
    assert_eq!(check(&indexed), Some(FIELD_ARRAY_READ));
    for (offset, register) in [(1, 0), (3, 0), (4, 0), (9, 3), (10, 2), (12, 3)] {
        let mut bad = indexed;
        bad[offset] = register;
        assert_eq!(check(&bad), None, "byte {offset}");
    }
    let choice = [
        Op::LoadThis as u8, 4,
        Op::GetById8 as u8, 1, 4, 0, 0,
        Op::GetGlobalById8 as u8, 3, 1, 1,
        Op::GetById8 as u8, 2, 3, 2, 2,
        Op::Eq as u8, 1, 1, 2,
        Op::JFalse8 as u8, 1, 10,
        Op::GetById8 as u8, 0, 4, 3, 3,
        Op::Jmp8 as u8, 7,
        Op::GetById8 as u8, 0, 4, 4, 4,
        Op::Ret as u8, 0,
    ];
    let plan = |code: &[u8]| object_method::comparison(&decode_all(code).unwrap(), 5);
    assert_eq!(plan(&choice), Some(FIELD_CHOICE));
    for (offset, value) in [
        (3, 4), (8, 1), (12, 1), (12, 4), (15, 1), (17, 4), (21, 2),
        (22, 3), (24, 2), (25, 1), (29, 2), (31, 2), (32, 1), (36, 4),
    ] {
        let mut bad = choice;
        bad[offset] = value;
        assert_eq!(plan(&bad), None, "byte {offset}");
    }
}
