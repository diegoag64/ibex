//! Entries of compiled functions, with arguments and results in registers between them.
//!
//! @ref LLP 0024#121-register-entries — who writes which half of the frame

use crate::analyze::FuncAnalysis;
use crate::lazy_captures::{LazyCaptures, store_all};
use std::fmt::Write;

/// The three ways into a compiled function: `_run` runs the body in a ready frame, `_reg` is called
/// by compiled code and finishes the frame itself, the plain name is called by the runtime.
pub(crate) fn emit(out: &mut String, prefix: &str, fa: &FuncAnalysis, lazy: &LazyCaptures, cold: &str) {
    const ARGS: &str = "uint64_t a0, uint64_t a1, uint64_t a2, uint64_t a3";
    let name = format!("{prefix}_fn_{}", fa.fn_id);
    let nregs = fa.meta.num_regs as usize;
    let slots = nregs.max(4);
    let _ = writeln!(out, "static __attribute__((noinline)) {cold}AotRes {name}_run(VmState *vm, CallFrame *fp, {ARGS}) {{");
    let _ = writeln!(out, "    uint64_t ret = ETAG_UNDEFINED; int32_t st = {name}_body(vm, fp, &ret, a0, a1, a2, a3);");
    if !lazy.is_empty() {
        // The interpreter resumes a paused frame from `fp->regs`.
        out.push_str("    if (__builtin_expect(st == DISPATCH_BUDGET, 0)) {\n    const uint8_t *cage = vm->cage_base;\n");
        store_all(out, lazy);
        out.push_str("    }\n");
    }
    out.push_str("    return (AotRes){ ret, st };\n}\n");
    let regs: Vec<String> = (0..4).map(|i| if i < nregs { format!("fp->regs[{i}]") } else { "ETAG_UNDEFINED".into() }).collect();
    let _ = writeln!(out, "IBEX_AOT_FN_LINK {cold}int32_t {name}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{");
    let _ = writeln!(out, "    AotRes r = {name}_run(vm, fp, {}); if (r.status == DISPATCH_OK) *out_ret = r.value; return (int32_t)r.status;\n}}", regs.join(", "));
    if fa.meta.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR != 0 {
        return;
    }
    let _ = writeln!(out, "__attribute__((visibility(\"hidden\"))) AotRes {name}_reg(VmState *vm, CallFrame *fp, uint64_t cv, uint64_t tv, {ARGS}) {{");
    out.push_str("    CallFrame *next = fp + 1; uint64_t *nr = fp->regs + fp->num_regs; uint32_t budget = vm->fuel_budget_left;\n");
    let _ = writeln!(out, "    if (__builtin_expect(next >= vm->frames_end || (size_t)(vm->reg_stack_end - nr) < {slots}u || budget <= 1u || vm->aot_depth >= IBEX_AOT_MAX_DEPTH || vm->funcs[{}u].code == NULL, 0)) return ibex_aot_reg_slow(vm, fp, cv, tv, a0, a1, a2, a3);", fa.fn_id);
    out.push_str("    vm->fuel_budget_left = budget - 1u; vm->aot_depth++;\n    nr[0] = a0; nr[1] = a1; nr[2] = a2; nr[3] = a3;\n");
    if slots > 4 {
        let _ = writeln!(out, "    {prefix}_fill_undef(nr, 4u, {slots}u);");
    }
    let _ = writeln!(out, "    next->regs = nr; next->closure = cv; next->this_val = tv; next->fn_id = {}u; next->num_regs = {slots}u; next->mod_id = vm->cur_module_id;", fa.fn_id);
    let _ = writeln!(out, "    vm->fp = next; return {name}_run(vm, next, a0, a1, a2, a3);\n}}\n");
}
