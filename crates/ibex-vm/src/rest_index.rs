//! @ref LLP 0032.002#2.4 — prove relative array reads through a rest argument.
//! Also classify simple captured string writes for the interpreter.
//! No IC, heap address or function identity is needed for these local proofs.
use ibex_bc::decode::{DecodedInst, DecodedOp::*};

#[cfg(not(feature = "jit"))]
const WRAPPER: u8 = 52;
#[cfg(not(feature = "jit"))]
const SELECTOR: u8 = 53;
#[cfg(not(feature = "jit"))]
const RELATIVE: u8 = 54;
#[cfg(not(feature = "jit"))]
const APPEND_STRING: u8 = 55;

#[cfg(not(feature = "jit"))]
pub(crate) fn classify(f: &mut crate::abi::FuncExecMeta, code: &[u8], handlers: u16) {
    use ibex_bc::{Opcode, decode::decode_all};
    const FLAGS: u16 = ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR | ibex_bc::FUNC_FLAG_NO_PROTOTYPE;
    if handlers != 0 || code.len() > 96 || f.aot_fn.is_some() {
        return;
    }
    let Some(op) = code.first().and_then(|b| Opcode::from_u8(*b)) else {
        return;
    };
    match (op, f.num_params, f.num_ics) {
        (Opcode::GetUpval, 1, 0)
            if f.flags & !FLAGS == 0 && code.get(3) == Some(&(Opcode::LoadNull as u8)) =>
        {
            if let Ok(ins) = decode_all(code)
                && let Some(slot) = string_update(&ins)
            {
                f.pad0 = APPEND_STRING;
                f.pad1 = u32::from(slot);
            }
        }
        (Opcode::NewRestArray, 2, 2) if f.flags & !(FLAGS | ibex_bc::FUNC_FLAG_NEEDS_ARGC) == 0 => {
            if let Ok(ins) = decode_all(code)
                && let Some(slot) = forward_path(&ins)
                && let Some(ret) = ins.last()
            {
                f.pad0 = WRAPPER;
                f.pad1 = u32::from(slot) | ((ret.pc as u32) << 8);
            }
        }
        (Opcode::LoadThis, 0, 2) if f.flags & !FLAGS == 0 && f.num_regs <= 16 => {
            if let Ok(ins) = decode_all(code)
                && let Some(slot) = array_selector(&ins)
            {
                f.pad0 = SELECTOR;
                f.pad1 = u32::from(slot);
            }
        }
        (Opcode::LoadThis, 1, 0) if f.flags & !FLAGS == 0 && f.num_regs <= 16 => {
            if let Ok(ins) = decode_all(code)
                && relative_index(&ins)
            {
                f.pad0 = RELATIVE;
            }
        }
        _ => {}
    }
}
// Follow the path for a numeric first argument, an array receiver and a
// successful selector. Track values through register reuse. Off-path code
// must leave both lookup caches private to the calls being forwarded.
pub fn forward_path(ins: &[DecodedInst]) -> Option<u8> {
    #[derive(Copy, Clone, PartialEq)]
    enum Value {
        Unknown,
        Number,
        One,
        Truthy,
        Receiver,
        Rest,
        Capture(u8),
        Selected,
        Result,
    }
    use Value::*;
    let (first, mut tail) = ins.split_first()?;
    let NewRestArray { dst, start: 2 } = first.op else {
        return None;
    };
    let mut reg = [Unknown; 256];
    reg[0] = Number;
    reg[1] = Receiver;
    reg[dst as usize] = Rest;
    let mut selector = None;
    let mut applied = false;
    while let Some((inst, next)) = tail.split_first() {
        tail = next;
        let read = |r: u8| reg[r as usize];
        let (dst, value) = match inst.op {
            Mov { dst, src } => (dst, read(src)),
            GetUpval { dst, idx } => (dst, Capture(idx)),
            GetUpvals { dst, start, count } => {
                for i in 0..count {
                    reg[dst.checked_add(i)? as usize] = Capture(start.checked_add(i)?);
                }
                continue;
            }
            LoadI8 { dst, imm: 1 } => (dst, One),
            BitOr { dst, a, b } if read(a) == Number && read(b) == One => (dst, Truthy),
            JFalse { cond, .. } if read(cond) == Truthy => continue,
            JNotNullish { cond, target } if matches!(read(cond), Receiver | Selected) => {
                let skip = tail.iter().position(|i| i.pc == target)?;
                if !tail[..skip]
                    .iter()
                    .all(|i| matches!(i.op, LoadUndef(_) | Jmp { .. } | GetByVal { .. }))
                {
                    return None;
                }
                tail = &tail[skip..];
                continue;
            }
            CallProp1 {
                dst,
                obj,
                a0,
                ic: 0,
                ..
            } if selector.is_none() && read(a0) == Receiver => {
                let Capture(idx) = read(obj) else { return None };
                selector = Some(idx);
                (dst, Selected)
            }
            CallProp2 {
                dst,
                obj,
                a0,
                a1,
                ic: 1,
                ..
            } if !applied && read(obj) == Selected && read(a0) == Receiver && read(a1) == Rest => {
                applied = true;
                (dst, Result)
            }
            Ret(r) if read(r) == Result && tail.is_empty() => return selector,
            _ => return None,
        };
        reg[dst as usize] = value;
    }
    None
}

// On an actual array, a call to the original Array.isArray returns true.
// The other branch never runs and must not share the two property caches.
pub fn array_selector(ins: &[DecodedInst]) -> Option<u8> {
    let [this, capture, global, member, call, test, tail @ ..] = ins else {
        return None;
    };
    let LoadThis(this) = this.op else { return None };
    let GetUpval { dst: method, idx } = capture.op else {
        return None;
    };
    let GetGlobalById {
        dst: owner, ic: 0, ..
    } = global.op
    else {
        return None;
    };
    let GetById {
        dst: check,
        obj,
        ic: 1,
        ..
    } = member.op
    else {
        return None;
    };
    let CallThis1 {
        dst,
        callee,
        this_r,
        a0,
    } = call.op
    else {
        return None;
    };
    let JTrue { cond, target } = test.op else {
        return None;
    };
    (this != method
        && ![this, method].contains(&owner)
        && ![this, method, owner].contains(&check)
        && obj == owner
        && callee == check
        && this_r == owner
        && a0 == this
        && dst != method
        && cond == dst
        && tail
            .iter()
            .all(|i| matches!(i.op, JTypeOf { .. } | Ret(_) | RetUndef))
        && tail.iter().any(|i| i.pc == target && i.op == Ret(method)))
    .then_some(idx)
}

// Prove both arms of this[i < 0 ? this.length + i : i]. The index
// register may be reused only after the last read on each arm.
pub fn relative_index(ins: &[DecodedInst]) -> bool {
    let [a, b, zero, test, pos, len, add, jump, copy, get, ret] = ins else {
        return false;
    };
    let LoadThis(array) = a.op else { return false };
    let LoadThis(base) = b.op else { return false };
    let LoadZero(z) = zero.op else { return false };
    let GetLength { dst: n, obj } = len.op else {
        return false;
    };
    let GetByVal {
        dst,
        obj: from,
        key,
    } = get.op
    else {
        return false;
    };
    ![array, base, z, n].contains(&0)
        && ![array, base].contains(&z)
        && n != base
        && key != base
        && obj == array
        && from == base
        && test.op
            == (JLess {
                a: 0,
                b: z,
                target: len.pc,
            })
        && pos.op == (Jmp { target: copy.pc })
        && add.op
            == (Add {
                dst: key,
                a: n,
                b: 0,
            })
        && jump.op == (Jmp { target: get.pc })
        && copy.op == (Mov { dst: key, src: 0 })
        && ret.op == Ret(dst)
}

#[cfg(all(test, not(feature = "jit")))]
#[test]
fn forwarding_rechecks_captures_builtins_and_fuel() {
    use crate::{RunOutcome, Vm, VmConfig};
    let src = r#"
        "use strict";
        function forward(name, select) {
            return (flag, obj, ...args) => (flag | 1) && obj == null
                ? undefined : (select.call(obj) ?? obj[name]).apply(obj, args);
        }
        function pick(method) {
            return function () {
                if (Array.isArray(this) || typeof this === "string") return method;
            };
        }
        function item(i) { return this[i < 0 ? this.length + i : i]; }
        const choose = pick(item), read = forward("at", choose);
        const a = [5, "middle", 7];
        const numbers = [8, 9];
        if (read(0, numbers, -1) !== 9) throw 0;
        for (let i = 0; i < 80; ++i) {
            if (read(0, a, -1) !== 7 || read(1, a, 0) !== 5) throw 1;
        }
        if (read(0, a, -2) !== "middle" || read(0, a, 1, 4) !== "middle") throw 16;
        let calls = 0;
        const other = forward("at", pick(function () { ++calls; return 42; }));
        if (other(1, a, 0) !== 42 || calls !== 1) throw 2;
        if (read(0, null, 0) !== undefined || read(0, "abcd", -1) !== "d") throw 3;
        if (read(0, a, -4) !== undefined || read(0, a, 3) !== undefined) throw 4;
        const flag = { valueOf() { ++calls; a[0] = 8; return 0; } };
        if (read(flag, a, 0) !== 8 || calls !== 2) throw 5;
        if (read(0, a, { valueOf() { ++calls; return -1; } }) !== 7 || calls !== 4) throw 6;
        a[1.5] = 9;
        if (read(0, a, 1.5) !== 9) throw 7;
        delete a[1];
        const proto = Object.create(Array.prototype);
        Object.defineProperty(proto, "1", {get() { ++calls; return 11; }});
        Object.setPrototypeOf(a, proto);
        if (read(0, a, 1) !== 11 || calls !== 5) throw 8;
        const original = Array.isArray;
        Array.isArray = function () { ++calls; return false; };
        a.at = () => 12;
        if (read(0, a, 0) !== 12 || calls !== 6) throw 9;
        Array.isArray = original;
        item.apply = function () { ++calls; return 13; };
        if (read(0, a, 0) !== 13 || calls !== 7) throw 10;
        delete item.apply;
        Object.defineProperty(choose, "call", {get() { ++calls; throw 14; }});
        try { read(0, a, 0); throw 15; } catch (e) { if (e !== 14) throw e; }

        globalThis.answer=calls;
 "#;
    let code = ibex_compile::compile_source(
        src,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |enabled: bool, step: u64, stress: bool| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        vm.load_module(code.clone()).unwrap();
        vm.verify_all_modules().unwrap();
        let funcs = &mut vm.modules[0].funcs;
        for proof in [WRAPPER, SELECTOR, RELATIVE] {
            assert!(funcs.iter().any(|f| f.pad0 == proof));
        }
        if !enabled {
            for f in funcs.iter_mut() {
                f.pad0 = 0;
            }
        }
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        let mut paused = Vec::new();
        let mut result = vm.run_loaded_module_stepped().unwrap();
        while matches!(result, RunOutcome::OutOfFuel) {
            paused.push(vm.fuel_spent());
            assert!(paused.len() < 5000);
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        paused.push(vm.fuel_spent());
        assert_eq!(vm.get_global("answer").as_f64(), Some(8.0));
        paused
    };
    for step in [1, 2, 3, 7, 23, u64::MAX] {
        assert_eq!(
            run(true, step, false),
            run(false, step, false),
            "step {step}"
        );
    }
    assert_eq!(run(true, u64::MAX, true), run(false, u64::MAX, true));
}

// @ref LLP 0007.015#2.3 — replace a primitive string in one closed-over cell.
#[cfg(not(feature = "jit"))]
fn string_update(ins: &[DecodedInst]) -> Option<u8> {
    let [get, null, test, load, add, store, yes, ret] = ins else {
        return None;
    };
    let GetUpval { dst: cell, idx } = get.op else {
        return None;
    };
    let LoadNull(n) = null.op else { return None };
    let LoadCell {
        dst: left,
        cell: read,
    } = load.op
    else {
        return None;
    };
    let Add { dst: joined, a, b } = add.op else {
        return None;
    };
    let LoadTrue(value) = yes.op else { return None };
    (cell != 0
        && n != 0
        && n != cell
        && read == cell
        && left != cell
        && left != 0
        && a == left
        && b == 0
        && joined != cell
        && test.op
            == (JStrictEq {
                a: 0,
                b: n,
                target: yes.pc,
            })
        && store.op == (StoreCell { cell, val: joined })
        && ret.op == Ret(value))
    .then_some(idx)
}

#[cfg(all(test, not(feature = "jit")))]
#[test]
fn append_rechecks_captures_hooks_and_fuel() {
    use crate::{RunOutcome, Vm, VmConfig};
    let src = r#"
        "use strict";
        function sink() {
            let text = "";
            return {
                write(s) { if (s !== null) text += s; return true; },
                read() { return text; }
            };
        }
        // Passing the cursor keeps the increment generic.
        function send(out, a, i) {
            for (; i < a.length - 1; ++i) out.write(a[i]);
        }
        let a = [], expected = "";
        for (let j = 0; j < 160; ++j) {
            a.push("abcdefghijklmno");
            expected += "abcdefghijklmno";
        }
        a.push("omitted");
        const out = sink(), other = sink();
        send(out, a, 0);
        if (out.read() !== expected) throw 1;
        const copy = out.read();
        send(out, ["A", "B", null, "C", "🚀", 4, "D", "end"], 0);
        if (copy !== expected || out.read() !== expected + "ABC🚀4D") throw 2;
        out.write = other.write;
        let calls = 0;
        Object.defineProperty(a, "37", {get() { ++calls; return "abcdefghijklmno"; }});
        send(out, a, 0);
        if (other.read() !== expected || calls !== 1) throw 3;
        Object.defineProperty(out, "write", {get() { ++calls; return other.write; }});
        send(out, ["1", "2", "3"], 0);
        if (other.read() !== expected + "12" || calls !== 3) throw 4;
        globalThis.answer = calls;
 "#;
    let code = ibex_compile::compile_source(
        src,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let run = |enabled: bool, step: u64, stress: bool| {
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        vm.load_module(code.clone()).unwrap();
        vm.verify_all_modules().unwrap();
        let funcs = &mut vm.modules[0].funcs;
        assert!(funcs.iter().any(|f| f.pad0 == APPEND_STRING));
        if !enabled {
            for f in funcs.iter_mut() {
                if f.pad0 == APPEND_STRING {
                    f.pad0 = 0;
                }
            }
        }
        vm.heap.gc_stress = stress;
        vm.state.gc_stress = u32::from(stress);
        let mut paused = Vec::new();
        let mut result = vm.run_loaded_module_stepped().unwrap();
        while matches!(result, RunOutcome::OutOfFuel) {
            paused.push(vm.fuel_spent());
            assert!(paused.len() < 5000);
            result = vm.resume_with_fuel(step).unwrap();
        }
        assert!(matches!(result, RunOutcome::Completed(_)));
        paused.push(vm.fuel_spent());
        assert_eq!(vm.get_global("answer").as_f64(), Some(3.0));
        paused
    };
    for step in [1, 2, 3, 7, 23, u64::MAX] {
        assert_eq!(
            run(true, step, false),
            run(false, step, false),
            "step {step}"
        );
    }
    assert_eq!(run(true, u64::MAX, true), run(false, u64::MAX, true));
}
