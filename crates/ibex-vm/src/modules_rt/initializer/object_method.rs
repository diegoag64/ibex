//! @ref LLP 0007.019#2.2 — read-only method plans require an object receiver.
use super::*;

/// The dispatch guard has already excluded primitive and nullish receivers.
/// On an object the single-argument Object.assign intrinsic is the identity.
/// Only fold the exact OrdinaryCallBindThis prologue emitted by spill.rs.
pub(super) fn decode(code: &[u8]) -> Option<Vec<DecodedInst>> {
    let mut ins = decode_all(code).ok()?;
    if let [load, check, global, jump, convert, body, ..] = ins.as_slice()
        && let LoadThis(this) = load.op
        && matches!(check.op, JNotNullish { cond, target } if cond == this && target == convert.pc)
        && matches!(global.op, LoadGlobal(r) if r == this)
        && matches!(jump.op, Jmp { target } if target == body.pc)
        && let CallBuiltin { dst, bid, base, argc: 1 } = convert.op
        && bid == BuiltinId::ObjectAssign as u16 && dst == this && base == this
    {
        // Keep original PCs for branch validation in comparison.
        ins.drain(1..5);
    }
    Some(ins)
}

const FIELD_EQ: u8 = 20;
const FIELD_NE: u8 = 21;

// @ref LLP 0007.019#2.2 — keep the field live across the global lookup.
// Only the two-arm form needs the original receiver after that first read.
pub(super) fn comparison(ins: &[DecodedInst], caches: u16) -> Option<u8> {
    let [load, field, global, member, cmp, tail @ ..] = ins else { return None };
    let LoadThis(this) = load.op else { return None };
    let GetById { dst: lhs, obj, ic: 0, .. } = field.op else { return None };
    let GetGlobalById { dst: owner, ic: 1, .. } = global.op else { return None };
    let GetById { dst: rhs, obj: from, ic: 2, .. } = member.op else { return None };
    let (a, b, dst, kind) = match cmp.op {
        Eq { a, b, dst } | StrictEq { a, b, dst } => (a, b, dst, FIELD_EQ),
        Neq { a, b, dst } | StrictNeq { a, b, dst } => (a, b, dst, FIELD_NE),
        _ => return None,
    };
    if obj != this || from != owner || lhs == owner || lhs == rhs || a != lhs || b != rhs {
        return None;
    }
    if let [ret] = tail {
        return (caches == 3 && matches!(ret.op, Ret(r) if r == dst)).then_some(kind);
    }
    let [branch, yes, jump, no, ret] = tail else { return None };
    let Ret(out) = ret.op else { return None };
    let arm = |ins: &DecodedInst, cache| {
        matches!(ins.op, GetById { dst, obj, ic, .. } if ic == cache && obj == this && dst == out)
    };
    (caches == 5 && kind == FIELD_EQ && ![lhs, owner, rhs, dst].contains(&this)
        && matches!(branch.op, JFalse { cond, target } if cond == dst && target == no.pc)
        && matches!(jump.op, Jmp { target } if target == ret.pc)
        && arm(yes, 3) && arm(no, 4))
        .then_some(FIELD_CHOICE)
}

#[test]
fn comparison_requires_both_live_operands_and_the_returned_boolean() {
    use Opcode as Op;
    let code = [
        Op::LoadThis as u8, 1,
        Op::GetById8 as u8, 0, 1, 1, 0,
        Op::GetGlobalById8 as u8, 2, 2, 1,
        Op::GetById8 as u8, 1, 2, 3, 2,
        Op::Neq as u8, 0, 0, 1,
        Op::Ret as u8, 0,
    ];
    let plan = |code: &[u8]| comparison(&decode(code).unwrap(), 3);
    assert_eq!(plan(&code), Some(FIELD_NE));
    assert_eq!(comparison(&decode(&code).unwrap(), 5), None);
    for (offset, value) in [
        (4, 2), (6, 1), (10, 0), (13, 1), (15, 1), (18, 1), (19, 0), (21, 1),
    ] {
        let mut bad = code;
        bad[offset] = value;
        assert_eq!(plan(&bad), None, "byte {offset}");
    }
    let mut bad = code;
    bad[8] = 0;
    bad[13] = 0;
    assert_eq!(plan(&bad), None);
    let mut bad = code;
    bad[12] = 0;
    bad[19] = 0;
    assert_eq!(plan(&bad), None);
}

#[test]
fn field_negation_must_read_the_receiver_and_return_the_negated_value() {
    use Opcode as Op;
    let code = [
        Op::LoadThis as u8, 2,
        Op::GetById8 as u8, 1, 2, 0, 0,
        Op::Not as u8, 0, 1,
        Op::Ret as u8, 0,
    ];
    let ins = decode(&code).unwrap();
    assert_eq!(short_read(&ins, 0, 1), Some(FIELD_NOT));
    assert_eq!(short_read(&ins, 1, 1), None);
    assert_eq!(short_read(&ins, 0, 2), None);
    for (offset, register) in [(4, 1), (6, 1), (9, 2), (11, 1)] {
        let mut bad = code;
        bad[offset] = register;
        assert_eq!(short_read(&decode(&bad).unwrap(), 0, 1), None, "byte {offset}");
    }
}

#[test]
fn only_the_identity_conversion_can_be_skipped() {
    use Opcode as Op;
    let code = [
        Op::LoadThis as u8, 3,
        Op::JNotNullish8 as u8, 3, 7,
        Op::LoadGlobal as u8, 3,
        Op::Jmp8 as u8, 8,
        Op::CallBuiltin as u8, 3, 14, 0, 3, 1,
        Op::GetById8 as u8, 2, 3, 0, 0,
        Op::GetByVal as u8, 1, 2, 0,
        Op::Ret as u8, 1,
    ];
    let plan = |code: &[u8]| short_read(&decode(code).unwrap(), 1, 1);
    assert_eq!(plan(&code), Some(FIELD_ARRAY_READ));
    for offset in [3, 4, 6, 8, 10, 11, 13, 14] {
        let mut changed = code;
        changed[offset] -= 1;
        assert_eq!(plan(&changed), None, "byte {offset}");
    }
}

const FIELD_LT: u8 = 24;
const FIELD_GT: u8 = 25;
const ARG_SELECT: u8 = 26;

// @ref LLP 0007.019#2.2 — keep both arguments live across the method call.
pub(super) fn select(ins: &[DecodedInst], caches: u16) -> Option<u8> {
    match ins {
        [first, second, cmp, ret] if caches == 2 => {
            let GetById { dst: lhs, obj: 0, ic: 0, .. } = first.op else { return None };
            let GetById { dst: rhs, obj: 1, ic: 1, .. } = second.op else { return None };
            if lhs == 1 || lhs == rhs {
                return None;
            }
            let Ret(out) = ret.op else { return None };
            match cmp.op {
                Lt { dst, a, b } if (dst, a, b) == (out, lhs, rhs) => Some(FIELD_LT),
                Gt { dst, a, b } if (dst, a, b) == (out, lhs, rhs) => Some(FIELD_GT),
                _ => None,
            }
        }
        [load, call, branch, yes, jump, no, ret] if caches == 1 => {
            let LoadThis(this) = load.op else { return None };
            let CallProp2 { dst, obj, a0: 0, a1: 1, ic: 0, .. } = call.op else { return None };
            let Ret(out) = ret.op else { return None };
            (this >= 2 && dst >= 2 && obj == this
                && matches!(branch.op, JFalse { cond, target } if cond == dst && target == no.pc)
                && matches!(yes.op, Mov { dst, src: 0 } if dst == out)
                && matches!(jump.op, Jmp { target } if target == ret.pc)
                && matches!(no.op, Mov { dst, src: 1 } if dst == out))
                .then_some(ARG_SELECT)
        }
        _ => None,
    }
}

#[test]
fn comparing_fields_requires_both_original_objects_and_both_loaded_values() {
    use Opcode as Op;
    let mut code = [
        Op::GetById8 as u8, 2, 0, 0, 0,
        Op::GetById8 as u8, 3, 1, 1, 1,
        Op::Gt as u8, 2, 2, 3,
        Op::Ret as u8, 2,
    ];
    let plan = |code: &[u8]| select(&decode(code).unwrap(), 2);
    assert_eq!(plan(&code), Some(FIELD_GT));
    code[10] = Op::Lt as u8;
    assert_eq!(plan(&code), Some(FIELD_LT));
    assert_eq!(select(&decode(&code).unwrap(), 1), None);
    for (offset, value) in [
        (1, 1), (2, 1), (4, 1), (6, 2), (7, 0), (9, 0), (10, Op::Eq as u8),
        (11, 3), (12, 3), (13, 2), (15, 3),
    ] {
        let mut bad = code;
        bad[offset] = value;
        assert_eq!(plan(&bad), None, "byte {offset}");
    }
}

#[test]
fn selecting_an_argument_requires_original_arguments_and_exact_branches() {
    use Opcode as Op;
    let code = [
        Op::LoadThis as u8, 4,
        Op::CallProp2_8 as u8, 3, 4, 0, 1, 0, 0,
        Op::JFalse8 as u8, 3, 8,
        Op::Mov as u8, 2, 0,
        Op::Jmp8 as u8, 5,
        Op::Mov as u8, 2, 1,
        Op::Ret as u8, 2,
    ];
    let plan = |code: &[u8]| select(&decode(code).unwrap(), 1);
    assert_eq!(plan(&code), Some(ARG_SELECT));
    assert_eq!(select(&decode(&code).unwrap(), 2), None);
    for (offset, value) in [
        (1, 3), (3, 0), (4, 3), (5, 1), (6, 0), (8, 1), (10, 4), (11, 3),
        (13, 3), (14, 1), (16, 2), (18, 3), (19, 0), (21, 1),
    ] {
        let mut bad = code;
        bad[offset] = value;
        assert_eq!(plan(&bad), None, "byte {offset}");
    }
    let mut bad = code;
    bad[1] = 1;
    bad[4] = 1;
    assert_eq!(plan(&bad), None);
    bad = code;
    bad[3] = 0;
    bad[10] = 0;
    assert_eq!(plan(&bad), None);
}
