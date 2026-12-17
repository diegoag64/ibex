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
        // Keep original PCs for branch validation in field_choice.
        ins.drain(1..5);
    }
    Some(ins)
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
    let plan = |code: &[u8]| array_read(&decode(code).unwrap(), 1, 1);
    assert_eq!(plan(&code), Some(FIELD_ARRAY_READ));
    for offset in [3, 4, 6, 8, 10, 11, 13, 14] {
        let mut changed = code;
        changed[offset] -= 1;
        assert_eq!(plan(&changed), None, "byte {offset}");
    }
}
