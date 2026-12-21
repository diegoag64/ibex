//! @ref LLP 0032.002#2.4 — only inline verified ordinary functions.
use ibex_bc::decode::{DecodedInst, decode_all};
use ibex_bc::format::FunctionMeta;
use ibex_heap::{CellKind, ClosureCell};
use ibex_value::Value;
use ibex_vm::vm::Vm;

pub(crate) const INLINE_REGS: u16 = 16;

pub(crate) fn eligible(meta: &FunctionMeta) -> bool {
    meta.code_len <= 96 && ordinary_frame(meta)
}

pub(crate) fn ordinary_frame(meta: &FunctionMeta) -> bool {
    meta.exc_count == 0 && ordinary_flags(meta)
}

pub(crate) fn ordinary_flags(meta: &FunctionMeta) -> bool {
    use ibex_bc::{
        FUNC_FLAG_ASYNC, FUNC_FLAG_CLASS_CTOR, FUNC_FLAG_GENERATOR, FUNC_FLAG_NEEDS_ARGC,
    };
    const SPECIAL: u16 =
        FUNC_FLAG_CLASS_CTOR | FUNC_FLAG_GENERATOR | FUNC_FLAG_ASYNC | FUNC_FLAG_NEEDS_ARGC;
    meta.flags & SPECIAL == 0
}

pub(crate) fn verified_leaf(vm: &Vm, module: u32, child: u32) -> Option<(u16, Vec<DecodedInst>)> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(child)?;
    if !eligible(&meta)
        || meta.num_regs > INLINE_REGS
        || m.funcs.get(child as usize)?.code.is_null()
    {
        return None;
    }
    let body = decode_all(view.function_code(&meta)?).ok()?;
    if body.len() > 24 {
        return None;
    }
    Some((meta.num_regs, body))
}

pub(crate) fn closure(vm: &Vm, module: u32, v: Value) -> Option<&ClosureCell> {
    let ptr = v.as_ptr().filter(|_| v.is_object())?;
    let raw = vm.heap.ptr_to_raw(ptr);
    // SAFETY: the live object is rooted while compiling. Check the kind
    // before reading closure fields and reject cross-module targets.
    let header = unsafe { &*raw.cast::<ibex_heap::CellHeader>() };
    if header.kind() != Some(CellKind::Closure) {
        return None;
    }
    let cl = unsafe { &*raw.cast::<ClosureCell>() };
    (cl.module_id == module).then_some(cl)
}

// @ref LLP 0032.002#2.4 — a method compares its original arguments and
// returns one of them. Neither the receiver nor the test may overwrite them.
pub(crate) fn selector(meta: &FunctionMeta, code: &[DecodedInst]) -> Option<(u8, u16)> {
    use ibex_bc::decode::DecodedOp as Op;
    let [start, call, branch, yes, jump, no, ret] = code else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::CallProp2 {
        obj,
        ic,
        atom,
        dst,
        a0: 0,
        a1: 1,
    } = call.op
    else {
        return None;
    };
    let Op::Ret(out) = ret.op else { return None };
    if meta.num_params != 2
        || obj != this
        || this < 2
        || dst < 2
        || branch.op
            != (Op::JFalse {
                cond: dst,
                target: no.pc,
            })
        || yes.op != (Op::Mov { dst: out, src: 0 })
        || no.op != (Op::Mov { dst: out, src: 1 })
        || jump.op != (Op::Jmp { target: ret.pc })
        || std::env::var_os("IBEX_JIT_NO_CHOOSE").is_some()
    {
        return None;
    }
    Some((ic, atom))
}

// Inspect both reads in order. The first can replace its own input,
// but the second receiver must still be the original second argument.
pub(crate) fn compare_fields(
    vm: &Vm,
    module: u32,
    child: u32,
) -> Option<(u16, u8, u8, crate::hir::CmpOp)> {
    use crate::hir::CmpOp;
    use ibex_bc::decode::DecodedOp as Op;
    let view = vm.modules.get(module as usize)?.view();
    let callee = view.function_meta(child)?;
    if callee.flags != 0 || callee.num_params != 2 || callee.num_upvalues != 0 {
        return None;
    }
    let (slots, body) = verified_leaf(vm, module, child)?;
    let [left, right, cmp, last] = body.as_slice() else {
        return None;
    };
    let Op::GetById {
        obj: 0,
        ic: li,
        dst: l,
        ..
    } = left.op
    else {
        return None;
    };
    let Op::GetById {
        obj: 1,
        ic: ri,
        dst: r,
        ..
    } = right.op
    else {
        return None;
    };
    let (cc, output, x, y) = match cmp.op {
        Op::Lt { dst, a, b } => (CmpOp::Lt, dst, a, b),
        Op::Gt { dst, a, b } => (CmpOp::Gt, dst, a, b),
        Op::Le { dst, a, b } => (CmpOp::Le, dst, a, b),
        Op::Ge { dst, a, b } => (CmpOp::Ge, dst, a, b),
        _ => return None,
    };
    // The first read must leave the second argument intact.
    if li == ri || l == 1 || l == r || (x, y) != (l, r) || last.op != Op::Ret(output) {
        return None;
    }
    Some((slots, li, ri, cc))
}
