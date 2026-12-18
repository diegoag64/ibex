//! @ref LLP 0032.003#2.3 — verify an array walk and its captured string accumulator.
use crate::abi::{VAL_ETAG_FALSE, VAL_ETAG_TRUE, VAL_ETAG_UNDEFINED};
use crate::snapshot::{IcHint, classify_live_pic};
use ibex_aot::analyze::{RegSet, op_use_def};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_heap::{CellHeader, CellKind};
use ibex_vm::builtin_ids::BuiltinId;
use ibex_vm::vm::Vm;

pub(crate) struct Append {
    pub capture: u8,
    pub result: u64,
}

// Recognize a single captured += with an optional null check and a
// constant return. Follow only the non-null path, guarded on string input.
pub(crate) fn accumulator(code: &[DecodedInst]) -> Option<Append> {
    let Op::GetUpval { dst: cell, idx } = code.first()?.op else {
        return None;
    };
    if cell == 0 {
        return None;
    }
    let mut body = &code[1..];
    if let [null, cmp, skip, rest @ ..] = body
        && let Op::LoadNull(n) = null.op
        && let Op::StrictNeq { dst, a: 0, b } = cmp.op
        && let Op::JFalse { cond, .. } = skip.op
        && b == n
        && cond == dst
        && ![n, dst].iter().any(|&r| r == cell || r == 0)
    {
        body = rest;
    } else if let [null, skip, rest @ ..] = body
        && let Op::LoadNull(n) = null.op
        && let Op::JStrictEq { a: 0, b, .. } = skip.op
        && n == b
        && n != 0
        && n != cell
    {
        body = rest;
    }
    let [load, add, store, tail @ ..] = body else {
        return None;
    };
    let Op::LoadCell {
        dst: lhs,
        cell: src,
    } = load.op
    else {
        return None;
    };
    let Op::Add { dst: sum, a, b: 0 } = add.op else {
        return None;
    };
    if src != cell
        || lhs == 0
        || lhs == cell
        || a != lhs
        || sum == cell
        || store.op != (Op::StoreCell { cell, val: sum })
    {
        return None;
    }
    let result = match tail {
        [ret] if ret.op == Op::RetUndef => VAL_ETAG_UNDEFINED,
        [lit, ret] => {
            let Op::Ret(r) = ret.op else { return None };
            match lit.op {
                Op::LoadTrue(d) if d == r => VAL_ETAG_TRUE,
                Op::LoadFalse(d) if d == r => VAL_ETAG_FALSE,
                Op::LoadUndef(d) if d == r => VAL_ETAG_UNDEFINED,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Append {
        capture: idx,
        result,
    })
}

pub(crate) fn method_id(vm: &Vm, module: u32, id: u32, recv: u8, ic: u8) -> Option<u32> {
    let pic = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(id as usize)?
        .get(ic as usize)?;
    let IcHint::MonoOwnInline { shape_id, slot } = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if vm.active_module != module || u32::from(recv) >= fp.argc || u16::from(recv) >= fp.num_regs {
        return None;
    }
    let base = (fp.regs as usize).checked_sub(vm.roots.reg_stack.as_ptr() as usize)? / 8;
    let receiver = *vm.roots.reg_stack.get(base + usize::from(recv))?;
    let ptr = receiver.as_ptr().filter(|_| receiver.is_object())?;
    // SAFETY: this live argument is rooted throughout compilation on the mutator.
    let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Object) || header.extra != shape_id || slot >= header.aux() {
        return None;
    }
    let method = ibex_vm::object::read_own_slot(vm, ptr, u32::from(slot));
    Some(super::leaf::closure(vm, module, method)?.header.extra)
}

pub(crate) enum Step {
    Unit,
    Postfix(u8),
}

// @ref LLP 0032.009#15 — only the expanded increment writes scratch registers.
pub(crate) fn unit_step(step: &[DecodedInst], index: u8) -> Option<Step> {
    Some(match step {
        [inc]
            if inc.op
                == (Op::IncDec {
                    dst: index,
                    old: index,
                    delta: 1,
                }) =>
        {
            Step::Unit
        }
        [inc]
            if inc.op
                == (Op::AddI8N {
                    dst: index,
                    src: index,
                    imm: 1,
                }) =>
        {
            Step::Unit
        }
        [save, one, inc]
            if let Op::Mov { dst: base, src } = save.op
                && src == index
                && one.op
                    == (Op::LoadI8 {
                        dst: base.checked_add(1)?,
                        imm: 1,
                    })
                && inc.op
                    == (Op::CallBuiltin {
                        dst: index,
                        bid: BuiltinId::BigIntStep as u16,
                        base,
                        argc: 2,
                    }) =>
        {
            Step::Postfix(base)
        }
        _ => return None,
    })
}

/// Register roles and interpreter continuation PCs for one call per element.
pub(crate) struct MethodLoop {
    pub header: usize,
    pub array: u8,
    pub index: u8,
    pub len: u8,
    pub skip: i32,
    pub recv: u8,
    pub callee: u8,
    pub atom: u16,
    pub ic: u8,
    pub arg: u8,
    pub out: u8,
    pub step: Step,
    #[cfg(target_arch = "x86_64")]
    pub exit: usize,
    #[cfg(target_arch = "x86_64")]
    pub elem: usize,
    #[cfg(target_arch = "x86_64")]
    pub call: usize,
    pub back: usize,
}

pub(crate) fn select(body: &[DecodedInst]) -> Option<MethodLoop> {
    if !(8..=11).contains(&body.len()) {
        return None;
    }
    let Op::GetLength {
        dst: len,
        obj: array,
    } = body.first()?.op
    else {
        return None;
    };
    let (skip, rest) = match &body[1..] {
        [adjust, rest @ ..]
            if adjust.op
                == (Op::AddI8N {
                    dst: len,
                    src: len,
                    imm: -1,
                }) =>
        {
            (1, rest)
        }
        rest => (0, rest),
    };
    let [test, exit, method, elem, call, step @ .., back] = rest else {
        return None;
    };
    let (Op::JLess {
        a: index,
        b,
        target,
    }
    | Op::JLessN {
        a: index,
        b,
        target,
    }) = test.op
    else {
        return None;
    };
    if b != len || target != method.pc || !matches!(exit.op, Op::Jmp { .. } | Op::Jmp32 { .. }) {
        return None;
    }
    let Op::GetById {
        dst: callee,
        obj: recv,
        atom,
        ic,
    } = method.op
    else {
        return None;
    };
    let Op::GetByVal { dst: arg, obj, key } = elem.op else {
        return None;
    };
    let Op::CallThis1 {
        dst: out,
        callee: f,
        this_r,
        a0,
    } = call.op
    else {
        return None;
    };
    if (obj, key, f, this_r, a0) != (array, index, callee, recv, arg) || arg == callee {
        return None;
    }
    let step = unit_step(step, index)?;
    let mut defs = RegSet::EMPTY;
    for di in &body[..body.len() - 2] {
        defs.union_with(op_use_def(di.op, 256).1);
    }
    if defs.contains(index)
        || defs.contains(recv)
        || defs.contains(array)
        || index == recv
        || index == array
        || recv == array
    {
        return None;
    }
    Some(MethodLoop {
        header: body[0].pc,
        array,
        index,
        len,
        skip,
        recv,
        callee,
        atom,
        ic,
        arg,
        out,
        step,
        #[cfg(target_arch = "x86_64")]
        exit: exit.pc,
        #[cfg(target_arch = "x86_64")]
        elem: elem.pc,
        #[cfg(target_arch = "x86_64")]
        call: call.pc,
        back: back.pc,
    })
}

#[cfg(all(test, target_arch = "aarch64", target_os = "macos"))]
#[test]
fn append_resumes_before_changed_method_and_non_string_input() {
    // Cross a sampling boundary in one walk. A conversion can replace
    // the method, so the following iteration must reload it. The final
    // calls also exercise retirement with and without stress collection.
    let src = r#"
        function emit(dst, items) {
            let i = 0;
            for (; i < items.length - 1; ++i) dst.add(items[i]);
            dst.add(items[i]);
            return i;
        }
        function writer() {
            let text = "";
            return {
                add(x) { if (x !== null) text += x; return true; },
                get() { return text; }
            };
        }
        const w = writer();
        const pieces = new Array(17003).fill("a");
        pieces[16000] = "春";
        pieces[16600] = null;
        delete pieces[16601];
        pieces[16990] = { toString() {
            print(w.get().length);
            w.add = x => print("new", x);
            return "!";
        }};
        print(emit(w, pieces), w.get().length, w.get().slice(-410));
    "#;
    let enabled = [
        "IBEX_JIT_NO_APPEND",
        "IBEX_JIT_NO_REGIONS",
        "IBEX_JIT_NO_BASELINE",
    ]
    .iter()
    .all(|key| std::env::var_os(key).is_none());
    super::region_tests::compare_refill(src, enabled.then_some(true), 2, 16_399);
}
