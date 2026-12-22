//! Classify interpreter shortcuts at first verification.
//! The tag describes the body, never a receiver shape, field value or capture.

use super::constructor;
use crate::abi::FuncExecMeta;
use ibex_bc::{
    ModuleView, Opcode,
    decode::{DecodedInst, DecodedOp::*, decode_all, distinct_inline_caches},
    edit_distance, interval_search, nullish_walk,
};

// Shared with dispatch_cached_fields.h. A zero tag always enters the interpreter.
const FIELD: u8 = 27;
const LENGTH: u8 = 28;
const ELEMENT: u8 = 29;
const EQUAL_CHOICE: u8 = 30;
const UNEQUAL_CHOICE: u8 = 31;
const FIELD_MASK: u8 = 32;
const EDIT_ROW: u8 = 33;
const INTERVAL: u8 = 34;
const NULLISH_WALK: u8 = 35;
const ARG_LENGTH: u8 = 36;
const ARG_ELEMENT: u8 = 37;
const ARG_FIELD: u8 = 38;
const ARG_NONNULL_FIELD: u8 = 39;
const RETURN_FALSE: u8 = 40;
const RETURN_TRUE: u8 = 41;
const RETURN_UNDEFINED: u8 = 42;
const NUMBER_TEST: u8 = 43;
const FIRST_UNIT_TEST: u8 = 44;
const RECORD_DIFF: u8 = 45;
const INDEXED_BOUND: u8 = 46;
const GUARDED_RETURN: u8 = 47;
const UNUSED_ARGUMENT: u8 = 48;
const COPY_KEYS: u8 = 49;
const FILTER_KEYS: u8 = 50;
const RECORD_EQUAL: u8 = 51;

// @ref LLP 0001#8 — a taken test returns immediately. A prefix of
// unescaped local cells is safe only when it leaves the input intact.
fn guarded_return(code: &[u8]) -> Option<u32> {
    use ibex_bc::decode::decode_inst;

    let mut test = decode_inst(code, 0).ok()?;
    let mut cells = 0;
    if let LoadUndef(value) = test.op {
        if value == 0 {
            return None;
        }
        test = decode_inst(code, test.len).ok()?;
        while let NewCell { dst, src } = test.op {
            if dst == 0 || dst == value || src != value || cells == 8 {
                return None;
            }
            cells += 1;
            test = decode_inst(code, test.pc + test.len).ok()?;
        }
    }
    let (target, bit) = match test.op {
        JTrue { cond: 0, target } => (target, 1),
        JFalse { cond: 0, target } => (target, 0),
        _ => return None,
    };
    (target > test.pc && matches!(decode_inst(code, target).ok()?.op, RetUndef))
        .then_some((cells << 1) | bit)
}

// @ref LLP 0007.019#2.2 — recognize a complete side-effect-free return
// or just the non-null arm of a guarded read. All other inputs run the body.
fn projection(code: &[u8], argc: u16) -> Option<u8> {
    use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_OBJECT};

    let all = decode_all(code).ok()?;
    match all.as_slice() {
        [inst] if matches!(inst.op, RetUndef) => Some(RETURN_UNDEFINED),
        [read, ret] => {
            let Ret(out) = ret.op else { return None };
            match read.op {
                GetLength { dst, obj: 0 } if dst == out && argc == 1 => Some(ARG_LENGTH),
                GetByVal {
                    dst,
                    obj: 0,
                    key: 1,
                } if dst == out && argc == 2 => Some(ARG_ELEMENT),
                GetById {
                    dst, obj: 0, ic: 0, ..
                } if dst == out && argc >= 1 => Some(ARG_FIELD),
                LoadFalse(dst) if dst == out => Some(RETURN_FALSE),
                LoadTrue(dst) if dst == out => Some(RETURN_TRUE),
                _ => None,
            }
        }
        [ty, nn, ..] if argc != 0 => {
            let JTypeOf { src: 0, tag, .. } = ty.op else {
                return None;
            };
            if tag != (TYPEOF_TAG_OBJECT | TYPEOF_TAG_NEGATE) {
                return None;
            }
            // Only trace the plain-object arm. Optional chaining may
            // jump into the read or fall through it and skip a default.
            let (get, tail) = match nn.op {
                JNotNullish { cond: 0, target } if target > nn.pc => {
                    let at = all.iter().position(|i| i.pc == target)?;
                    all[at..].split_first()?
                }
                JNullish { cond: 0, .. } => {
                    let [get, jump, ..] = &all[2..] else {
                        return None;
                    };
                    let Jmp { target } = jump.op else { return None };
                    if target <= jump.pc {
                        return None;
                    }
                    let at = all.iter().position(|i| i.pc == target)?;
                    (get, &all[at..])
                }
                _ => return None,
            };
            let [test, again, ret, ..] = tail else {
                return None;
            };
            let GetById {
                dst,
                obj: 0,
                atom,
                ic: 0,
            } = get.op
            else {
                return None;
            };
            let GetById {
                dst: result,
                obj: 0,
                atom: same,
                ic: 1,
            } = again.op
            else {
                return None;
            };
            (dst != 0
                && atom == same
                && matches!(test.op, JNullish { cond, .. } if cond == dst)
                && matches!(ret.op, Ret(out) if out == result)
                && distinct_inline_caches(code, &all))
            .then_some(ARG_NONNULL_FIELD)
        }
        _ => None,
    }
}

// @ref LLP 0007.019#2.2 — a bit represents a first argument or initial
// code unit in 32..128. The unchanged input is the only live value at
// each block entry. Forward edges make a single pass sufficient.
fn integer_test(code: &[u8]) -> Option<(u8, u128)> {
    let decoded = decode_all(code).ok()?;
    let (kind, input, tests) = match decoded.as_slice() {
        [zero, call, rest @ ..] if matches!(zero.op, LoadZero(_)) => {
            let LoadZero(z) = zero.op else { return None };
            let CallProp1 {
                dst,
                obj: 0,
                a0,
                ic: 0,
                ..
            } = call.op
            else {
                return None;
            };
            if z == 0 || a0 != z {
                return None;
            }
            (FIRST_UNIT_TEST, dst, rest)
        }
        [loads, rest @ ..] if matches!(loads.op, GetUpvals { dst: 1.., .. }) => {
            (NUMBER_TEST, 0, rest)
        }
        tests => (NUMBER_TEST, 0, tests),
    };
    // Each incoming bit has exactly one successor unless it returns.
    // Ignore unreachable code, including non-ASCII fallback calls.
    let mut reach = [0u128; 64];
    if tests.is_empty() || tests.len() > reach.len() {
        return None;
    }
    reach[0] = (1u128 << 96) - 1;
    let mut yes = 0;
    let forward = |i, target| {
        tests
            .binary_search_by_key(&target, |ins| ins.pc)
            .ok()
            .filter(|&j| j > i)
    };
    for (i, inst) in tests.iter().enumerate() {
        let bits = reach[i];
        if bits == 0 {
            continue;
        }
        let (literal, bound) = match inst.op {
            Jmp { target } => {
                reach[forward(i, target)?] |= bits;
                continue;
            }
            LoadTrue(dst) | LoadFalse(dst) if tests.get(i + 1)?.op == Ret(dst) => {
                if matches!(inst.op, LoadTrue(_)) {
                    yes |= bits;
                }
                continue;
            }
            LoadI8 { dst, imm } => (dst, i32::from(imm)),
            LoadI32 { dst, imm } => (dst, imm),
            _ => return None,
        };
        if literal == input {
            return None;
        }
        let below = (1u128 << (bound.clamp(32, 128) - 32)) - 1;
        let equal = if (32..128).contains(&bound) {
            below + 1
        } else {
            0
        };
        let (dst, a, b, hit) = match tests.get(i + 1)?.op {
            JLess { a, b, target } if a == input && b == literal && i + 2 < tests.len() => {
                reach[forward(i + 1, target)?] |= bits & below;
                reach[i + 2] |= bits & !below;
                continue;
            }
            Lt { dst, a, b } => (dst, a, b, below),
            Le { dst, a, b } => (dst, a, b, below | equal),
            Ge { dst, a, b } => (dst, a, b, !below),
            Gt { dst, a, b } => (dst, a, b, !(below | equal)),
            StrictEq { dst, a, b } => (dst, a, b, equal),
            StrictNeq { dst, a, b } => (dst, a, b, !equal),
            _ => return None,
        };
        if dst == input || a != input || b != literal {
            return None;
        }
        // Short-circuit edges can target a branch or return which still
        // reads this comparison. Resolve those edges before joining paths.
        for (truth, path) in [(false, bits & !hit), (true, bits & hit)] {
            if path == 0 {
                continue;
            }
            let mut j = i + 2;
            loop {
                let op = tests.get(j)?.op;
                match op {
                    Ret(r) if r == dst => {
                        if truth {
                            yes |= path;
                        }
                        break;
                    }
                    JTrue { cond, target } | JFalse { cond, target } if cond == dst => {
                        j = if matches!(op, JTrue { .. }) == truth {
                            forward(j, target)?
                        } else {
                            j + 1
                        };
                    }
                    _ => {
                        reach[j] |= path;
                        break;
                    }
                }
            }
        }
    }
    Some((kind, yes))
}

pub(super) fn classify(
    f: &mut FuncExecMeta,
    code: &[u8],
    view: &ModuleView<'_>,
    no_handlers: bool,
    id: u32,
) {
    // @ref LLP 0007.019#2.2 — preserve the method atoms or the default mask.
    // Only the actual property caches can prove the stores at construction time.
    if no_handlers
        && f.pad0 == 0
        && code.len() <= 192
        && f.flags & !ibex_bc::FUNC_FLAG_NEEDS_ARGC == 0
    {
        let plan = match code.first().copied().and_then(Opcode::from_u8) {
            Some(Opcode::LoadThis)
                if (1..=8).contains(&f.num_params) && f.num_params == f.num_ics =>
            {
                decode_all(code)
                    .ok()
                    .and_then(|ins| constructor::fields(&ins, f.num_params as u8))
                    .map(|mask| {
                        let kind = if mask == 0 {
                            constructor::DIRECT
                        } else {
                            constructor::FIELDS
                        };
                        (kind, mask)
                    })
            }
            Some(Opcode::NewRestArray) if f.num_params == 0 && f.num_ics == 2 => decode_all(code)
                .ok()
                .and_then(|ins| constructor::forward(&ins))
                .map(|keys| (constructor::FORWARD, keys)),
            _ => None,
        };
        if let Some((kind, data)) = plan {
            f.pad0 = kind;
            f.pad1 = data;
            return;
        }
    }

    if f.pad0 == 0
        && f.flags
            & !(ibex_bc::FUNC_FLAG_NO_PROTOTYPE
                | ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR
                | ibex_bc::FUNC_FLAG_NEEDS_ARGC)
            == 0
        && classify_copy(f, code, view, id).is_some()
    {
        return;
    }

    let ordinary = no_handlers
        && f.pad0 == 0
        && f.flags & !(ibex_bc::FUNC_FLAG_NO_PROTOTYPE | ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR) == 0;
    if ordinary
        && f.num_params > 0
        && code.first().is_some_and(|&op| {
            op == Opcode::LoadUndef as u8
                || op == Opcode::JTrue8 as u8
                || op == Opcode::JFalse8 as u8
        })
        && let Some(data) = guarded_return(code)
    {
        f.pad0 = GUARDED_RETURN;
        f.pad1 = data;
        return;
    }
    if ordinary
        && (4..=8).contains(&f.num_params)
        && f.num_ics == 2
        && (24..=100).contains(&code.len())
        && code[0] == Opcode::ShlI8 as u8
        && indexed_bound(f, code).is_some()
    {
        return;
    }
    if ordinary
        && f.num_params > 0
        && (12..=200).contains(&code.len())
        && (code[0] == Opcode::LoadI8 as u8
            || code[0] == Opcode::LoadZero as u8
            || (code[0] == Opcode::GetUpvals as u8 && code[4] == Opcode::LoadI8 as u8))
        && let Some((kind, mask)) = integer_test(code)
    {
        f.pad0 = kind;
        f.pad1 = (mask >> 64) as u32;
        f.loop_operands = (mask as u64).to_le_bytes();
        return;
    }
    if ordinary
        && f.num_params <= 2
        && (code.len() <= 8
            || (code.len() <= 160
                && code.first().is_some_and(|&op| {
                    op == Opcode::JTypeOf8 as u8 || op == Opcode::JTypeOf as u8
                })))
        && let Some(kind) = projection(code, f.num_params)
    {
        f.pad0 = kind;
        return;
    }
    if code.len() > 40 || code.first() != Some(&(Opcode::LoadThis as u8)) {
        if ordinary
            && f.num_ics >= 4
            && (classify_comparison(f, code).is_some() || classify_equal(f, code).is_some())
        {
            return;
        }
        if ordinary && let Some(pc) = unused_argument(code, f) {
            f.pad0 = UNUSED_ARGUMENT;
            f.pad1 = pc;
            return;
        }
        classify_loop(f, code, view);
        return;
    }
    // @ref LLP 0007.019#2.2 — no abrupt completions or exception edges.
    if !ordinary || f.num_params > 1 || !(1..=4).contains(&f.num_ics) {
        return;
    }
    let Ok(ins) = decode_all(code) else { return };
    if f.num_params == 0
        && let Some(plan) = flag_method(&ins)
    {
        f.pad0 = FIELD_MASK;
        f.pad1 = plan;
    } else if f.num_ics <= 3
        && let Some(kind) = read_kind(&ins, f.num_params)
    {
        f.pad0 = kind;
        f.pad1 = 0;
    }
}

fn classify_loop(f: &mut FuncExecMeta, code: &[u8], view: &ModuleView<'_>) {
    // Cheap filter only. Verify the complete data flow at instruction boundaries.
    if !(22..=8192).contains(&code.len())
        || !code.windows(5).any(|w| {
            (w[0] == Opcode::GetByVal as u8
                && (w[4] == Opcode::JNullish8 as u8 || w[4] == Opcode::JNullish as u8))
                || (w[0] == Opcode::Sub as u8 && w[4] == Opcode::ShrI8 as u8)
                || (w[0] == Opcode::Call as u8 && w[3] == 3 && w[4] == Opcode::PutByVal as u8)
        })
    {
        return;
    }
    let Ok(all) = decode_all(code) else { return };
    for (at, head) in all.iter().enumerate() {
        // @ref LLP 0004#indexed-array-loops — the target Sub supplies the
        // first destination. Remember the other eight in program order.
        if at >= 18 && head.opcode == Opcode::JLess8 && all[at - 18].opcode == Opcode::Sub {
            let body = &all[at - 18..at];
            if let Some(search) = interval_search::recognize(
                head.pc,
                head.len,
                head.op,
                std::array::from_fn(|i| (body[i].pc, body[i].op)),
            ) {
                f.pad0 = INTERVAL;
                f.pad1 = (head.pc as u32) << 16
                    | u32::from(search.array) << 8
                    | u32::from(search.needle);
                f.loop_operands.copy_from_slice(&search.temps[1..]);
                return;
            }
        }
        if !matches!(head.opcode, Opcode::JLess8 | Opcode::JLessN8)
            || !matches!(all.get(at + 2).map(|i| i.op), Some(GetByVal { .. }))
        {
            continue;
        }
        // @ref LLP 0004#indexed-array-loops — both optional tests have
        // three operands each. Keep all destinations for a precise restart.
        if at > 0
            && all[at - 1].opcode == Opcode::GetLength
            && let Some(walk) = nullish_walk::recognize(&all, at - 1, |i| (i.pc, i.op))
        {
            f.pad0 = NULLISH_WALK;
            f.pad1 = (head.pc as u32) << 16
                | u32::from(walk.bound) << 8
                | u32::from(walk.state.is_some())
                | u32::from(walk.check.is_some()) << 1;
            f.loop_operands[..2].copy_from_slice(&[walk.entries, walk.value]);
            f.loop_operands[2..5].copy_from_slice(&walk.state.unwrap_or_default());
            f.loop_operands[5..].copy_from_slice(&walk.check.unwrap_or_default());
            return;
        }
        // @ref LLP 0004#byte-edit-distance-rows — replay the final column.
        let ops = all[at..].iter().map(|i| (i.pc, i.op));
        if let Some(row) = edit_distance::recognize(view, ops, |_| false) {
            if distinct_inline_caches(code, &all) {
                f.pad0 = EDIT_ROW;
                f.pad1 = (head.pc as u32) << 16
                    | u32::from(row.global_ic) << 8
                    | u32::from(row.method_ic);
                f.loop_operands = [
                    row.matrix,
                    row.query,
                    row.letter,
                    row.column,
                    row.limit,
                    row.previous,
                    row.current,
                    row.minimum,
                ];
            }
            return;
        }
    }
}

// @ref LLP 0007.019#2.2 — the low bit selects a global slot
// instead of a closure capture. Load its current value on each call.
const GLOBAL_MASK: u32 = 1;
const AND_BITS: u32 = 2;
const OR_BITS: u32 = 4;

fn flag_method(ins: &[DecodedInst]) -> Option<u32> {
    let [load, first, second, operation, rest @ ..] = ins else {
        return None;
    };
    let LoadThis(this) = load.op else { return None };
    let (read, mask, source) = match (first.op, second.op) {
        (GetUpval { dst, idx: 0 }, read) => (read, dst, 0),
        (read, GetGlobalById { dst, ic: 1, .. }) => (read, dst, GLOBAL_MASK),
        _ => return None,
    };
    let GetById {
        dst: field,
        obj,
        atom,
        ic: 0,
    } = read
    else {
        return None;
    };
    if obj != this || mask == this || field == this || mask == field {
        return None;
    }
    let (result, op) = match operation.op {
        BitAnd { dst, a, b } if a == field && b == mask => (dst, AND_BITS),
        BitOr { dst, a, b } if a == field && b == mask => (dst, OR_BITS),
        _ => return None,
    };
    if result == this {
        return None;
    }
    match rest {
        [put, ret] if ret.op == RetUndef => {
            let PutById {
                obj,
                val,
                atom: key,
                ic,
            } = put.op
            else {
                return None;
            };
            (obj == this && val == result && key == atom && u32::from(ic) == 1 + source)
                .then_some(source | op)
        }
        [zero, test, branch, get, value, eq, ret] if source == GLOBAL_MASK && op == AND_BITS => {
            let LoadZero(z) = zero.op else { return None };
            let GetById {
                dst: left,
                obj,
                atom: key,
                ic: 2,
            } = get.op
            else {
                return None;
            };
            let GetGlobalById {
                dst: right, ic: 3, ..
            } = value.op
            else {
                return None;
            };
            let Ret(out) = ret.op else { return None };
            (z!=result && z!=this && this!=out && left!=right && obj==this && key==atom
              && matches!(test.op, Neq {dst,a,b} | StrictNeq{dst,a,b} if dst==out && a==result && b==z)
              && matches!(branch.op, JTrue{cond,target} if cond==out && target==ret.pc)
              && matches!(eq.op, Eq{dst,a,b} | StrictEq{dst,a,b} if dst==out && a==left && b==right))
                .then_some(GLOBAL_MASK)
        }
        _ => None,
    }
}

fn read_kind(ins: &[DecodedInst], params: u16) -> Option<u8> {
    let [load, body @ .., ret] = ins else {
        return None;
    };
    let (LoadThis(this), Ret(out)) = (load.op, ret.op) else {
        return None;
    };
    let arm = |ins: &DecodedInst, cache| matches!(ins.op, GetById { dst, obj, ic, .. } if obj == this && ic == cache && dst == out);
    match body {
        [get] if arm(get, 0) => Some(FIELD),
        [get, read] => {
            let GetById {
                dst: field,
                obj,
                ic: 0,
                ..
            } = get.op
            else {
                return None;
            };
            if obj != this {
                return None;
            }
            match read.op {
                GetLength { dst, obj } if obj == field && dst == out => Some(LENGTH),
                // Neither write can replace the incoming index.
                GetByVal { dst, obj, key: 0 }
                    if params == 1 && this != 0 && field != 0 && obj == field && dst == out =>
                {
                    Some(ELEMENT)
                }
                _ => None,
            }
        }
        [up, get, branch, yes, jump, no] => {
            let GetUpval { dst: tag, idx: 0 } = up.op else {
                return None;
            };
            let GetById {
                dst: value,
                obj,
                ic: 0,
                ..
            } = get.op
            else {
                return None;
            };
            if tag == this
                || value == tag
                || value == this
                || obj != this
                || !arm(yes, 1)
                || !arm(no, 2)
                || !matches!(jump.op, Jmp { target } if target == ret.pc)
            {
                return None;
            }
            match branch.op {
                JStrictNeq { a, b, target } if a == value && b == tag && target == no.pc => {
                    Some(EQUAL_CHOICE)
                }
                JStrictEq { a, b, target } if a == value && b == tag && target == no.pc => {
                    Some(UNEQUAL_CHOICE)
                }
                _ => None,
            }
        }
        // (this.field & mask) !== 0 || this.field === tag. The first
        // read must leave the receiver and both captures live. A plain
        // data hit makes the second read of that same key redundant.
        [up, get, and, zero, test, jump, again, eq] => {
            let GetUpvals {
                dst: 0,
                start: 0,
                count: 2,
            } = up.op
            else {
                return None;
            };
            let GetById {
                dst,
                obj,
                ic: 0,
                atom,
            } = get.op
            else {
                return None;
            };
            let LoadZero(z) = zero.op else { return None };
            (this > 1
                && obj == this
                && dst == out
                && out > 1
                && out != this
                && ![this, out, 0].contains(&z)
                && matches!(and.op, BitAnd { dst, a, b: 1 } if dst == out && a == out)
                && matches!(test.op, StrictNeq { dst, a, b } if dst == out && a == out && b == z)
                && matches!(jump.op, JTrue { cond, target } if cond == out && target == ret.pc)
                && arm(again, 1)
                && matches!(again.op, GetById { atom: key, .. } if key == atom)
                && matches!(eq.op, StrictEq { dst, a, b: 0 } if dst == out && a == out))
            .then_some(FIELD_MASK)
        }
        _ => None,
    }
}

// @ref LLP 0032.003#2.3 — share the structural proof with the baseline
// compiler. The interpreter retains register numbers and code offsets
// only. Shapes, string identities and callees are checked on every visit.
fn classify_copy(f: &mut FuncExecMeta, code: &[u8], view: &ModuleView<'_>, id: u32) -> Option<()> {
    use ibex_bc::liveness::{Inst, compute_liveness};
    use ibex_bc::record_copy;
    if f.num_ics == 0
        || !(40..=1024).contains(&code.len())
        || !code.contains(&(Opcode::PutByVal as u8))
        || !code.windows(6).any(|w| {
            w[0] == Opcode::CallBuiltin as u8
                && w[5] == 1
                && matches!(
                    u16::from_le_bytes([w[2], w[3]]),
                    record_copy::IS_FAST_ARRAY | record_copy::FOR_IN_KEYS
                )
        })
    {
        return None;
    }
    let all = decode_all(code).ok()?;
    if !distinct_inline_caches(code, &all)
        || all.iter().any(|ins| {
            ins.pc != 0 && matches!(ins.op, NewRestArray { .. }) || ins.op.jump_target() == Some(0)
        })
    {
        return None;
    }
    let live_at = |after| {
        let handlers = view.function_handlers(id)?;
        if handlers.iter().any(|h| h.handler_pc == 0) {
            return None;
        }
        let insts: Vec<_> = all
            .iter()
            .map(|i| Inst {
                pc: i.pc,
                len: i.len,
                op: i.op,
            })
            .collect();
        let (live, _, by_pc) = compute_liveness(&insts, &handlers, f.num_regs);
        live.get(*by_pc.get(&after)?).copied()
    };
    for (at, start) in all.iter().enumerate() {
        let plan = match start.op {
            CallProp1 { .. } => record_copy::recognize(&all, at, live_at),
            CallBuiltin {
                bid: record_copy::FOR_IN_KEYS,
                ..
            } => record_copy::filtered(&all, at, live_at),
            _ => None,
        };
        let Some(plan) = plan else { continue };
        let exit = all.get(plan.exit)?.pc;
        let mut data = [0u8; 8];
        data[0] = plan.source;
        data[1] = plan.dest;
        if let Some(filter) = plan.filter {
            if filter.binding.is_some() {
                continue;
            }
            f.pad0 = FILTER_KEYS;
            data[2] = filter.receiver;
            data[3] = filter.method;
            data[4..6].copy_from_slice(&(filter.first as u16).to_le_bytes());
            data[6] = filter.count;
        } else {
            if let Some((reg, sid)) = plan.extract {
                data[2] = reg;
                data[3] = 1;
                data[4..6].copy_from_slice(&u16::try_from(sid).ok()?.to_le_bytes());
            }
            f.pad0 = COPY_KEYS;
        }
        f.pad1 = ((start.pc as u32) << 16) | exit as u32;
        f.loop_operands = data;
        return Some(());
    }
    None
}

// @ref LLP 0001#8 — use the complete control flow to prove that a
// temporary argument is dead after the call. Only ordinary callers
// without handlers are eligible. Verify the callee separately at use.
fn unused_argument(code: &[u8], f: &FuncExecMeta) -> Option<u32> {
    use ibex_bc::liveness::{Inst, compute_liveness};
    if code.len() > 1024
        || !code
            .windows(9)
            .any(|w| w[0] == Opcode::Add as u8 && w[4] == Opcode::Call2 as u8 && w[1] == w[8])
    {
        return None;
    }
    let insts: Vec<_> = decode_all(code)
        .ok()?
        .into_iter()
        .map(|i| Inst {
            pc: i.pc,
            len: i.len,
            op: i.op,
        })
        .collect();
    for (i, pair) in insts.windows(2).enumerate() {
        let Add { dst, .. } = pair[0].op else {
            continue;
        };
        let Call2 { callee, a0, a1, .. } = pair[1].op else {
            continue;
        };
        if dst == a1 && dst != a0 && dst != callee && u16::from(dst) >= f.num_params {
            let (_, after, _) = compute_liveness(&insts, &[], f.num_regs);
            return (!after[i + 1].contains(dst)).then_some(pair[0].pc as u32);
        }
    }
    None
}

// @ref LLP 0004#enumerable-record-comparisons — the second loop must
// test key membership and jump over an increment. Avoid building a CFG
// until the verified function contains both this shape and two key walks.
fn classify_comparison(f: &mut FuncExecMeta, code: &[u8]) -> Option<()> {
    use ibex_bc::liveness::{Inst, compute_liveness};
    use ibex_bc::record_diff::recognize;
    if !(80..=1024).contains(&code.len())
        || !code.windows(5).any(|w| {
            w[0] == Opcode::In as u8
                && (w[4] == Opcode::JTrue8 as u8 || w[4] == Opcode::JTrue as u8)
        })
    {
        return None;
    }
    let decoded = decode_all(code).ok()?;
    if !distinct_inline_caches(code, &decoded)
        || decoded
            .windows(4)
            .filter(|w| matches!(w[0].op, GetLength { .. }) && matches!(w[3].op, GetByVal { .. }))
            .count()
            < 2
    {
        return None;
    }
    let insts: Vec<_> = decoded
        .into_iter()
        .map(|i| Inst {
            pc: i.pc,
            len: i.len,
            op: i.op,
        })
        .collect();
    let (live, _, _) = compute_liveness(&insts, &[], f.num_regs);
    for at in 0..insts.len() {
        if !matches!(insts[at].op, GetGlobalById { .. }) {
            continue;
        }
        let Some(scan) = recognize(&insts, f.num_regs, &live, at) else {
            continue;
        };
        let [a, b] = scan.calls.each_ref().map(|call| call.source);
        let flags = scan.fused
            | u8::from(scan.skip.is_some()) << 2
            | u8::from(a.field.is_some()) << 3
            | u8::from(b.field.is_some()) << 4;
        let span = u8::try_from(scan.exit - scan.second_pc).ok()?;
        f.loop_operands = [
            a.base,
            b.base,
            a.field.unwrap_or_default().1,
            b.field.unwrap_or_default().1,
            scan.calls[0].method_ic,
            u8::try_from(scan.calls[0].method).ok()?,
            u8::try_from(scan.skip.unwrap_or_default()).ok()?,
            flags,
        ];
        f.pad1 = (scan.second_pc as u32) << 16 | u32::from(span) << 8 | u32::from(scan.counter);
        f.pad0 = RECORD_DIFF;
        return Some(());
    }
    None
}

// @ref LLP 0001#3.4 — read a packed record, return an argument on one
// or two sentinel values, otherwise bound the sum by another argument.
// Keep the inputs and first read alive until the last use. Each branch
// must skip exactly one return. The executor guards both live lookups.
fn indexed_bound(f: &mut FuncExecMeta, code: &[u8]) -> Option<()> {
    let all = decode_all(code).ok()?;
    if !distinct_inline_caches(code, &all) {
        return None;
    }
    let params = f.num_params;
    let param = |r| u16::from(r) < params;
    let [scale, load, test, early, next, ..] = all.as_slice() else {
        return None;
    };
    let ShlI8 {
        dst: key,
        src: index,
        imm: shift,
    } = scale.op
    else {
        return None;
    };
    let GetByVal {
        dst: first,
        obj,
        key: k,
    } = load.op
    else {
        return None;
    };
    let JStrictNeqI8 {
        a,
        imm: tag,
        target,
    } = test.op
    else {
        return None;
    };
    let Ret(left) = early.op else { return None };
    if !param(index)
        || !param(obj)
        || !param(left)
        || param(key)
        || param(first)
        || k != key
        || a != first
        || target != next.pc
    {
        return None;
    }
    let mut tail = &all[4..];
    let (offset, other, right) = if let [again, add, load, test, early, next, ..] = tail
        && let ShlI8 {
            dst: temp,
            src,
            imm,
        } = again.op
    {
        let AddI8N {
            dst,
            src: base,
            imm: offset,
        } = add.op
        else {
            return None;
        };
        let GetByVal {
            dst: read,
            obj: view,
            key,
        } = load.op
        else {
            return None;
        };
        let JStrictNeqI8 {
            a,
            imm: tag2,
            target,
        } = test.op
        else {
            return None;
        };
        let Ret(right) = early.op else { return None };
        if src != index
            || imm != shift
            || base != temp
            || offset <= 0
            || key != dst
            || view != obj
            || a != read
            || target != next.pc
            || !param(right)
            || [temp, dst, read].iter().any(|&r| r == first || param(r))
        {
            return None;
        }
        tail = &tail[5..];
        (offset as u8, tag2, right)
    } else {
        (0, 0, left)
    };
    let [get, method, add, call, ret] = tail else {
        return None;
    };
    let GetGlobalById {
        dst: global, ic: g, ..
    } = get.op
    else {
        return None;
    };
    let GetById {
        dst: fun,
        obj: recv,
        ic: m,
        ..
    } = method.op
    else {
        return None;
    };
    let (Add { dst: sum, a, b } | AddN { dst: sum, a, b }) = add.op else {
        return None;
    };
    let CallThis2 {
        dst,
        callee,
        this_r,
        a0,
        a1,
    } = call.op
    else {
        return None;
    };
    let Ret(out) = ret.op else { return None };
    if recv != global
        || this_r != global
        || callee != fun
        || a0 != sum
        || dst != out
        || global == fun
        || global == sum
        || fun == sum
        || global == first
        || fun == first
        || [global, fun, sum].iter().any(|&r| param(r))
        || b != first
        || !param(a)
        || !param(a1)
    {
        return None;
    }
    f.loop_operands = [obj, index, shift & 31, offset, left, right, g, m];
    f.pad1 = u32::from_le_bytes([tag as u8, other as u8, a, a1]);
    f.pad0 = INDEXED_BOUND;
    Some(())
}

// @ref LLP 0004#enumerable-record-comparisons — a terminal key scan can
// skip only the path to a constant return. All call targets remain live.
fn classify_equal(f: &mut FuncExecMeta, code: &[u8]) -> Option<()> {
    use ibex_bc::liveness::{RegSet, op_use_def};
    if !(76..=1024).contains(&code.len())
        || code[code.len() - 2] != Opcode::Ret as u8
        || code[code.len() - 4] != Opcode::LoadTrue as u8
    {
        return None;
    }
    let all = decode_all(code).ok()?;
    if !distinct_inline_caches(code, &all) {
        return None;
    }
    let tail = all.get(all.len().checked_sub(25)?..)?;
    let [
        first,
        global,
        second,
        len_a,
        len_b,
        compare,
        no,
        ret_no,
        zero,
        length,
        less,
        out,
        get,
        has,
        absent,
        read_a,
        read_b,
        same,
        branch,
        fail,
        ret_fail,
        step,
        back,
        yes,
        ret_yes,
    ] = tail
    else {
        return None;
    };
    let CallProp1 {
        dst: keys, a0: a, ..
    } = first.op
    else {
        return None;
    };
    let GetGlobalById {
        dst: owner, ic: g, ..
    } = global.op
    else {
        return None;
    };
    let CallProp1 {
        dst: other,
        obj,
        a0: b,
        ic: m,
        ..
    } = second.op
    else {
        return None;
    };
    let GetLength { dst: x, obj: ka } = len_a.op else {
        return None;
    };
    let GetLength { dst: y, obj: kb } = len_b.op else {
        return None;
    };
    let LoadZero(i) = zero.op else { return None };
    let GetLength { dst: n, obj: from } = length.op else {
        return None;
    };
    let GetByVal {
        dst: key,
        obj: array,
        key: index,
    } = get.op
    else {
        return None;
    };
    let CallProp2 {
        dst: test,
        obj: pred,
        a0: left,
        a1: right,
        ic: h,
        ..
    } = has.op
    else {
        return None;
    };
    let GetByVal {
        dst: u,
        obj: aa,
        key: ak,
    } = read_a.op
    else {
        return None;
    };
    let GetByVal {
        dst: v,
        obj: bb,
        key: bk,
    } = read_b.op
    else {
        return None;
    };
    let Call2 {
        dst: eq,
        callee,
        a0,
        a1,
    } = same.op
    else {
        return None;
    };
    let less_ok = matches!(less.op, JLess{a,b,target} | JLessN{a,b,target}
        if a == i && b == n && target == get.pc);
    let step_ok = matches!(step.op, IncDec{dst,old:src,delta:1} | AddI8N{dst,src,imm:1}
        if dst == i && src == i);
    let returns = |at: &DecodedInst, ret: &DecodedInst, truth| {
        let Ret(r) = ret.op else { return false };
        at.op == if truth { LoadTrue(r) } else { LoadFalse(r) }
    };
    if obj != owner
        || keys != ka
        || other != kb
        || keys != from
        || keys != array
        || i != index
        || compare.op
            != (JStrictEq {
                a: x,
                b: y,
                target: zero.pc,
            })
        || !returns(no, ret_no, false)
        || !less_ok
        || out.op != (Jmp { target: yes.pc })
        || left != b
        || right != key
        || absent.op
            != (JFalse {
                cond: test,
                target: fail.pc,
            })
        || aa != a
        || bb != b
        || ak != key
        || bk != key
        || u != a0
        || v != a1
        || branch.op
            != (JTrue {
                cond: eq,
                target: step.pc,
            })
        || !returns(fail, ret_fail, false)
        || !step_ok
        || back.op != (Jmp { target: length.pc })
        || !returns(yes, ret_yes, true)
    {
        return None;
    }
    // Preserve the inputs until the terminal branch. The key array
    // must survive the setup and both it and the index survive the loop.
    let mut defs = RegSet::EMPTY;
    for ins in &tail[..19] {
        defs.union_with(op_use_def(ins.op, f.num_regs).1);
    }
    if [a, b, pred, callee].iter().any(|&r| defs.contains(r))
        || [owner, other, x, y, i, n, key, test, u, v, eq].contains(&keys)
        || [n, key, test, u, v, eq].contains(&i)
        || x == other
        || x == y
        || key == test
        || key == u
        || u == v
    {
        return None;
    }
    f.loop_operands = [
        b,
        pred,
        h,
        callee,
        g,
        m,
        u8::try_from(fail.pc - first.pc).ok()?,
        u8::try_from(yes.pc - first.pc).ok()?,
    ];
    f.pad1 = first.pc as u32;
    f.pad0 = RECORD_EQUAL;
    Some(())
}
