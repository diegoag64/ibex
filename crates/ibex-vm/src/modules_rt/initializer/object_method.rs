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

// @ref LLP 0007.019#2.2 — share verified method tags with the ARM64 emitter.
impl FuncExecMeta {
    pub const FIELD_PUSH: u8 = FIELD_PUSH;
    pub const FORWARD_ARRAY_READ: u8 = FORWARD_ARRAY_READ;
    pub const ARRAY_READ: u8 = FIELD_ARRAY_READ;
    pub const FIELD_CHOICE: u8 = FIELD_CHOICE;
    pub const FIELD_EQ: u8 = FIELD_EQ;
    pub const FIELD_NE: u8 = FIELD_NE;
}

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

pub(super) const LIMIT_GUARD: u8 = 27;

// @ref LLP 0007.019#2.2 — the fallthrough reads no captures. A class
// method's restrictions on construction do not affect a property call.
pub(super) fn limit_guard(f: &FuncExecMeta, code: &[u8]) -> bool {
    let allowed = ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR | ibex_bc::FUNC_FLAG_NO_PROTOTYPE;
    f.num_params == 1 && f.num_ics >= 3 && f.flags & !allowed == 0
        && returns_within_limit(code)
        && std::env::var_os("IBEX_JIT_NO_LIMIT_GUARD").is_none()
}

fn returns_within_limit(code: &[u8]) -> bool {
    let Some(ins) = decode(code) else { return false };
    let [load, field, add, child, limit, check, jump, .., ret] = ins.as_slice() else { return false };
    let LoadThis(this) = load.op else { return false };
    let GetById { dst: pos, obj, ic: 0, .. } = field.op else { return false };
    let Add { dst: sum, a, b: 0 } = add.op else { return false };
    let GetById { dst: owner, obj: from, ic: 1, .. } = child.op else { return false };
    let GetById { dst: len, obj: base, ic: 2, .. } = limit.op else { return false };
    this != 0 && pos != 0 && this != pos && this != sum && owner != sum && len != sum
        && (obj, a, from, base) == (this, pos, this, owner)
        && matches!(check.op, JLess { a, b, .. } if (a, b) == (len, sum))
        && matches!(jump.op, Jmp { target } if target == ret.pc)
        && matches!(ret.op, RetUndef)
        && ibex_bc::decode::distinct_inline_caches(code, &ins)
}

#[test]
fn limit_guard_requires_live_inputs_private_caches_and_a_forward_return() {
    use Opcode as Op;
    let code = [
        Op::LoadThis as u8, 5,
        Op::GetById8 as u8, 2, 5, 3, 0,
        Op::Add as u8, 1, 2, 0,
        Op::GetById8 as u8, 3, 5, 2, 1,
        Op::GetById8 as u8, 2, 3, 5, 2,
        Op::JLess8 as u8, 2, 1, 6,
        Op::Jmp8 as u8, 8,
        Op::CallProp1_8 as u8, 2, 5, 1, 9, 3,
        Op::RetUndef as u8,
    ];
    assert!(returns_within_limit(&code));
    for (offset, value) in [
        (1, 0), (3, 0), (3, 5), (4, 1), (6, 1), (8, 5), (9, 3), (10, 4),
        (12, 1), (13, 2), (15, 2), (17, 1), (18, 5), (20, 1), (22, 3),
        (23, 3), (26, 2), (32, 0), (32, 1), (32, 2),
    ] {
        let mut bad = code;
        bad[offset] = value;
        assert!(!returns_within_limit(&bad), "byte {offset}");
    }
}

#[test]
fn limit_guard_respects_growth_coercion_getters_and_fuel() {
    use crate::{RunOutcome, Vm, VmConfig};
    let src = r#"
        class Writer {
          check(n) {
            const end = this.pos + n;
            if (this.view.byteLength < end) this.grow(end);
          }
          grow(n) { this.need = n; }
        }
        const w = new Writer(), buf = new ArrayBuffer(16);
        w.pos = 7; w.view = new DataView(buf); w.need = 0;
        for (let i = 0; i < 80; ++i) if (w.check(9) !== undefined) throw 1;
        if (w.need) throw 2;
        w.check(10);
        if (w.need !== 17) throw 3;
        let reads = 0;
        Object.defineProperty(DataView.prototype, "byteLength", {
          get() { ++reads; return 6; }
        });
        w.check(1);
        if (reads !== 1 || w.need !== 8) throw 4;
        w.view = { byteLength: 10 };
        for (let i = 0; i < 40; ++i) w.check(3);
        w.check(3.5);
        if (w.need !== 10.5) throw 5;
        w.check({ valueOf() { ++reads; w.view = { byteLength: 0 }; return 2; } });
        if (reads !== 2 || w.need !== 9) throw 6;
        w.check(NaN);
        if (w.need !== 9) throw 7;
        Object.defineProperty(w, "pos", { get() { ++reads; throw 8; } });
        try { w.check(1); throw 9; } catch (e) { if (e !== 8 || reads !== 3) throw e; }
        Writer.prototype.check = function () { return 11; };
        globalThis.answer = w.check(5);
    "#;
    let code = ibex_compile::compile_source(src, &ibex_compile::CompileOptions::classic_script())
        .unwrap();
    for step in [1, 2, 7, u64::MAX] {
        let run = |classify| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                ..VmConfig::default()
            }).unwrap();
            if classify {
                vm.jit_hotness_threshold = 2;
                vm.jit_compile_hook = Some(Box::new(|_, _, _| None));
            }
            let mut result = vm.run_module_stepped(code.clone()).unwrap();
            let mut stops = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                stops.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            assert_eq!(vm.get_global("answer").as_f64(), Some(11.0));
            assert_eq!(
                vm.modules[0].funcs.iter().filter(|f| f.pad0 == LIMIT_GUARD).count(),
                usize::from(classify && std::env::var_os("IBEX_JIT_NO_LIMIT_GUARD").is_none())
            );
            (stops, vm.fuel_spent())
        };
        assert_eq!(run(true), run(false));
    }
}
