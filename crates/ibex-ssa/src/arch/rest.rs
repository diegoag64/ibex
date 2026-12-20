//! @ref LLP 0032.002#2.4 — forward a rest argument to a relative array read.
use super::{CodeBuf, aarch64_enc::Arm64Asm, leaf};
use ibex_bc::decode::{DecodedInst, DecodedOp::*};
use ibex_value::{SmallValue, Value as JsValue};
use ibex_vm::{jit_rt::JitHelperId, vm::Vm};

// Sample only live, same-module closures. Neither decoding nor emission
// can collect. The entry reloads both captures and checks both IDs.
fn capture(vm: &Vm, module: u32, parent: JsValue, slot: u8) -> Option<(JsValue, u32)> {
    let cl = leaf::closure(vm, module, parent)?;
    if u16::from(slot) >= cl.header.aux() {
        return None;
    }
    // SAFETY: the live closure has header.aux() trailing SmallValues.
    let sv = unsafe {
        vm.heap
            .ptr_to_raw(parent.as_ptr()?)
            .add(crate::abi::CL_OFF_UPVALS)
            .cast::<SmallValue>()
            .add(slot as usize)
            .read()
    };
    let value = sv.unpack_inline().ok()?;
    Some((value, leaf::closure(vm, module, value)?.header.extra))
}

#[cold]
pub(crate) fn emit(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Vec<u8>> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let f = view.function_meta(id)?;
    let allowed = ibex_bc::FUNC_FLAG_NEEDS_ARGC
        | ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR
        | ibex_bc::FUNC_FLAG_NO_PROTOTYPE;
    if f.exc_count != 0
        || f.flags & !allowed != 0
        || f.num_params != 2
        || f.num_ics != 2
        || f.code_len > 96
        || std::env::var_os("IBEX_JIT_NO_REST_INDEX").is_some()
    {
        return None;
    }
    let selector_slot = forward_path(code)?;
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if fp.mod_id != module
        || fp.argc != 3
        || leaf::closure(vm, module, fp.closure)?.header.extra != id
    {
        return None;
    }
    let (selector, select_id) = capture(vm, module, fp.closure, selector_slot)?;
    let (_, select) = leaf::verified_leaf(vm, module, select_id)?;
    let method_slot = array_selector(&select)?;
    let (_, method_id) = capture(vm, module, selector, method_slot)?;
    let (_, method) = leaf::verified_leaf(vm, module, method_id)?;
    let s = view.function_meta(select_id)?;
    let t = view.function_meta(method_id)?;
    if s.num_params != 0
        || s.num_ics != 2
        || t.num_params != 1
        || t.num_ics != 0
        || !relative_index(&method)
    {
        return None;
    }

    let mut buf = CodeBuf::new();
    let mut asm = Arm64Asm::new(&mut buf);
    asm.mov_imm64(3, u64::from(select_id) | (u64::from(method_id) << 32));
    asm.mov_imm64(4, u64::from(selector_slot) | (u64::from(method_slot) << 8));
    asm.ldr_x(16, 0, crate::abi::VM_OFF_JIT_HELPERS as u32);
    asm.ldr_x(16, 16, JitHelperId::RestIndex as u32 * 8);
    asm.buf.emit_u32(0xd61f_0200); // br x16
    #[cfg(test)]
    EMITTED.set(true);
    Some(buf.finish().ok()?.0)
}

// Follow the path for a numeric first argument, an array receiver and a
// successful selector. Track values through register reuse. Off-path code
// must leave both lookup caches private to the calls being forwarded.
fn forward_path(ins: &[DecodedInst]) -> Option<u8> {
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
fn array_selector(ins: &[DecodedInst]) -> Option<u8> {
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
fn relative_index(ins: &[DecodedInst]) -> bool {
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

#[cfg(test)]
thread_local! {
    pub(crate) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) const EXAMPLE: &str = r#"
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
        print(calls);
    "#;

#[test]
fn rest_index_rejects_clobbered_values_and_redirected_branches() {
    let code = ibex_compile::compile_source(
        EXAMPLE,
        &ibex_compile::CompileOptions {
            is_script: true,
            ..Default::default()
        },
    )
    .unwrap();
    let view = ibex_bc::verify_module_header(&code).unwrap();
    let bodies: Vec<_> = (0..view.header.num_functions)
        .map(|id| {
            let f = view.function_meta(id).unwrap();
            ibex_bc::decode_all(view.function_code(&f).unwrap()).unwrap()
        })
        .collect();
    let wrapper = bodies
        .iter()
        .find(|ins| forward_path(ins).is_some())
        .unwrap();
    let selector = bodies
        .iter()
        .find(|ins| array_selector(ins).is_some())
        .unwrap();
    let method = bodies.iter().find(|ins| relative_index(ins)).unwrap();

    let mut bad = wrapper.clone();
    let Some(NewRestArray { dst, .. }) = bad.first_mut().map(|ins| &mut ins.op) else {
        panic!()
    };
    *dst = 1;
    assert!(forward_path(&bad).is_none());
    for inst in 0..wrapper.len() {
        let mut bad = wrapper.clone();
        match &mut bad[inst].op {
            CallProp1 { ic, .. } => *ic = 1,
            CallProp2 { a1, .. } => *a1 = 1,
            JNotNullish { target, .. } => *target = 0,
            GetByVal { .. } => bad[inst].op = wrapper[0].op,
            _ => continue,
        }
        assert!(forward_path(&bad).is_none());
    }
    let mut bad = selector.clone();
    let GetUpval {
        dst: method_reg, ..
    } = bad[1].op
    else {
        panic!()
    };
    let CallThis1 { dst, .. } = &mut bad[4].op else {
        panic!()
    };
    *dst = method_reg;
    assert!(array_selector(&bad).is_none());

    let mut bad = method.clone();
    let JLess { target, .. } = &mut bad[3].op else {
        panic!()
    };
    *target = method[8].pc;
    assert!(!relative_index(&bad));
    let mut bad = method.clone();
    let LoadThis(base) = method[1].op else {
        panic!()
    };
    let GetLength { dst, .. } = &mut bad[5].op else {
        panic!()
    };
    *dst = base;
    assert!(!relative_index(&bad));
}
