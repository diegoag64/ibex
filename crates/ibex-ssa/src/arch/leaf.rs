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
