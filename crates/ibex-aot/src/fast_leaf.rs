//! Speculative zero-frame-overhead fast-leaf AOT call inlining.
//!
//! Generates `static __attribute__((always_inline)) inline int {prefix}_fast_leaf_{fn_id}(...)`
//! for small, loop-free, exception-free leaf functions (including arithmetic, bitwise ops,
//! upvalue/cell reads, forward branches, comparisons, read-only `GetById`/`GetGlobalById` PIC
//! hits, and rollback-safe unpublished-nursery allocations: `NewObjectWithBuffer`, all-numeric
//! `NewArrayWithBuffer`, and guarded zero-argument built-in `Array()`).
//! On any non-fast operand, PIC miss, or nursery/GC-stress fallback, `FL_BAIL()` rolls back
//! `vm->nursery_ptr` to its entry watermark and returns `0` with ZERO observable side effects
//! (never mutating pre-existing heap cells, `budget`, or `vm` state), allowing the caller to
//! fall through seamlessly to the exact standard `CallFrame` path.
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — sound speculative AOT leaf inlining

use crate::analyze::{DecodedOp, FuncAnalysis, op_use_def};
use crate::loop_opt::canonical_f64_bits;
use ibex_bc::ModuleView;
use std::collections::BTreeMap;
use std::fmt::Write;
#[cfg(test)] #[path = "fast_leaf_tests.rs"] mod extra_tests;

/// Maximum bytecode byte length for a speculative fast-leaf function.
pub const MAX_FAST_LEAF_CODE_LEN: u32 = 220;

/// Maximum decoded instruction count for a speculative fast-leaf function.
pub const MAX_FAST_LEAF_INSTS: usize = 88;

/// Maximum virtual register count for a speculative fast-leaf function.
pub const MAX_FAST_LEAF_REGS: u16 = 24;

/// Maximum fast-leaf dispatch entries inlined directly at each callsite.
pub const MAX_INLINE_FAST_LEAVES: usize = 8;

/// Maximum fast-leaf functions routed through the shared per-module `{prefix}_dispatch_fast_leaf`
/// helper (zero per-callsite code bloat on large multi-function bundles).
pub const MAX_DISPATCH_FAST_LEAVES: usize = 128;

/// Maximum zero-frame fast-leaf constructors routed through `{prefix}_dispatch_fast_ctor`.
pub const MAX_DISPATCH_FAST_CTORS: usize = 64;

/// Flags disqualifying a function from being constructed on the zero-frame `fast_ctor` path.
const FAST_CTOR_DISQUALIFY_FLAGS: u16 = ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR
    | ibex_bc::FUNC_FLAG_ASYNC
    | ibex_bc::FUNC_FLAG_GENERATOR
    | ibex_bc::FUNC_FLAG_DERIVED_CTOR
    | ibex_bc::FUNC_FLAG_NEEDS_ARGC;

/// Returns `true` when `op` is supported by the speculative fast-leaf emitter
/// (forward-only jumps; `PutOwnBySlot` is validated separately against freshly allocated
/// nursery objects so pre-existing heap state is never mutated).
fn is_fast_leaf_op(op: &DecodedOp, pc: usize) -> bool {
    match *op {
        DecodedOp::Ret(_)
        | DecodedOp::RetUndef
        | DecodedOp::Mov { .. }
        | DecodedOp::LoadUndef(_)
        | DecodedOp::LoadNull(_)
        | DecodedOp::LoadTrue(_)
        | DecodedOp::LoadFalse(_)
        | DecodedOp::LoadZero(_)
        | DecodedOp::LoadI8 { .. }
        | DecodedOp::LoadI32 { .. }
        | DecodedOp::LoadConstF64 { .. }
        | DecodedOp::LoadStr { .. }
        | DecodedOp::LoadGlobal(_)
        | DecodedOp::LoadThis(_)
        | DecodedOp::GetUpval { .. }
        | DecodedOp::GetUpvals { .. }
        | DecodedOp::LoadCell { .. }
        | DecodedOp::Add { .. }
        | DecodedOp::AddN { .. }
        | DecodedOp::Sub { .. }
        | DecodedOp::SubN { .. }
        | DecodedOp::Mul { .. }
        | DecodedOp::MulN { .. }
        | DecodedOp::Div { .. }
        | DecodedOp::DivN { .. }
        | DecodedOp::Mod { .. }
        | DecodedOp::Neg { .. }
        | DecodedOp::AddI8N { .. }
        | DecodedOp::IncDec { .. }
        | DecodedOp::BitAndI8N { .. }
        | DecodedOp::BitAndU16N { .. }
        | DecodedOp::ShlI8 { .. }
        | DecodedOp::ShrI8 { .. }
        | DecodedOp::UShrI8 { .. }
        | DecodedOp::BitAnd { .. }
        | DecodedOp::BitOr { .. }
        | DecodedOp::BitXor { .. }
        | DecodedOp::BitNot { .. }
        | DecodedOp::Shl { .. }
        | DecodedOp::Shr { .. }
        | DecodedOp::UShr { .. }
        | DecodedOp::Not { .. }
        | DecodedOp::TypeOf { .. }
        | DecodedOp::Eq { .. }
        | DecodedOp::Neq { .. }
        | DecodedOp::StrictEq { .. }
        | DecodedOp::StrictNeq { .. }
        | DecodedOp::Lt { .. }
        | DecodedOp::Le { .. }
        | DecodedOp::Gt { .. }
        | DecodedOp::Ge { .. }
        | DecodedOp::GetGlobalById { .. }
        | DecodedOp::GetById { .. }
        | DecodedOp::PutById { .. }
        | DecodedOp::GetByVal { .. }
        | DecodedOp::GetByIdx { .. }
        | DecodedOp::GetLength { .. }
        | DecodedOp::NewObjectWithBuffer { .. }
        | DecodedOp::PutOwnBySlot { .. } => true,

        DecodedOp::CallBuiltin { bid: 550, argc: 2, .. } => true,

        DecodedOp::Jmp { target }
        | DecodedOp::Jmp32 { target }
        | DecodedOp::JTrue { target, .. }
        | DecodedOp::JFalse { target, .. }
        | DecodedOp::JNullish { target, .. }
        | DecodedOp::JNotNullish { target, .. }
        | DecodedOp::JTypeOf { target, .. }
        | DecodedOp::JLess { target, .. }
        | DecodedOp::JLessN { target, .. }
        | DecodedOp::JLeN { target, .. }
        | DecodedOp::JStrictEq { target, .. }
        | DecodedOp::JStrictNeq { target, .. }
        | DecodedOp::JStrictEqI8 { target, .. }
        | DecodedOp::JStrictNeqI8 { target, .. } => target > pc,

        _ => false,
    }
}

// Mirrors ibex-vm/src/modules_rt.rs::ensure_arr_template (len <= 16, all F64).
fn is_fast_numeric_array_template(view: &ModuleView<'_>, tid: u16) -> bool {
    view.arr_template_bounded(tid, 16)
        .is_some_and(|e| e.iter().all(|c| matches!(c, ibex_bc::LiteralConst::F64(_))))
}

fn is_global_array_zero_arg_alloc(view: &ModuleView<'_>, fa: &FuncAnalysis, idx: usize) -> bool {
    let mut reg = match fa.insts[idx].op {
        DecodedOp::Construct { base, argc: 0, .. } => base,
        DecodedOp::Call0 { callee, .. } => callee,
        _ => return false,
    };
    let mut i = idx;
    while i > 0 {
        if fa.label_pcs.contains(&fa.insts[i].pc) { return false; }
        i -= 1;
        let op = fa.insts[i].op;
        if op.jump_target().is_some() { return false; }
        match op {
            DecodedOp::GetGlobalById { dst: gdst, atom, .. } if gdst == reg => {
                return view.string_entry(u32::from(atom)).is_some_and(|se| !se.is_two_byte && se.raw == b"Array");
            }
            DecodedOp::Mov { dst: mdst, src } if mdst == reg => reg = src,
            _ if op_use_def(op, fa.meta.num_regs).1.contains(reg) => return false,
            _ => {}
        }
    }
    false
}

/// True when the entry basic block unavoidably feeds `LoadStr` into numeric-only `Add`.
fn has_guaranteed_string_add_bail(fa: &FuncAnalysis) -> bool {
    let mut str_mask: u32 = 0;
    for inst in &fa.insts {
        if fa.label_pcs.contains(&inst.pc) || inst.op.jump_target().is_some() { return false; }
        match inst.op {
            DecodedOp::LoadStr { dst, .. } if dst < 24 => str_mask |= 1u32 << dst,
            DecodedOp::Mov { dst, src } if dst < 24 && src < 24 => {
                if (str_mask & (1u32 << src)) != 0 { str_mask |= 1u32 << dst; } else { str_mask &= !(1u32 << dst); }
            }
            DecodedOp::Add { a, b, .. } if a < 24 && b < 24 && (str_mask & ((1u32 << a) | (1u32 << b))) != 0 => return true,
            op => for r in op_use_def(op, fa.meta.num_regs).1.iter() { if r < 24 { str_mask &= !(1u32 << r); } },
        }
    }
    false
}

fn is_fast_leaf_op_in_func(view: Option<&ModuleView<'_>>, fa: &FuncAnalysis, idx: usize) -> bool {
    let inst = &fa.insts[idx];
    if is_fast_leaf_op(&inst.op, inst.pc) {
        return true;
    }
    let Some(view) = view else { return false; };
    match inst.op {
        DecodedOp::NewArrayWithBuffer { tid, .. } => is_fast_numeric_array_template(view, tid),
        _ => is_global_array_zero_arg_alloc(view, fa, idx),
    }
}

fn op_allocates_in_fast_leaf(op: &DecodedOp) -> bool {
    matches!(
        op,
        DecodedOp::NewObjectWithBuffer { .. }
            | DecodedOp::NewArrayWithBuffer { .. }
            | DecodedOp::PutById { .. }
            | DecodedOp::PutOwnBySlot { .. }
            | DecodedOp::Construct { .. }
            | DecodedOp::Call0 { .. }
    )
}

/// Ops that can NEVER execute `FL_BAIL()`, safe to run after a committed `PutById`.
fn is_infallible_post_mutation_op(op: &DecodedOp) -> bool {
    matches!(
        op,
        DecodedOp::Ret(_)
            | DecodedOp::RetUndef
            | DecodedOp::Mov { .. }
            | DecodedOp::LoadUndef(_)
            | DecodedOp::LoadNull(_)
            | DecodedOp::LoadTrue(_)
            | DecodedOp::LoadFalse(_)
            | DecodedOp::LoadZero(_)
            | DecodedOp::LoadI8 { .. }
            | DecodedOp::LoadI32 { .. }
            | DecodedOp::LoadConstF64 { .. }
            | DecodedOp::LoadThis(_)
            | DecodedOp::Jmp { .. }
            | DecodedOp::Jmp32 { .. }
    )
}

/// Returns `true` when `fa` is eligible for speculative zero-frame fast-leaf emission.
///
/// Exactness invariant: every eligible function is loop-free, handler-free, and has no nested JS
/// calls (a guarded zero-argument built-in `Array()` allocation and literal nursery allocations
/// charge 0 extra fuel), so its exact deterministic fuel cost is strictly `1` (the call entry).
/// Pre-existing heap mutation (`PutById`) is permitted at most once per execution path and
/// ONLY as a tail-commit point after which every reachable op is strictly infallible (no
/// `FL_BAIL()` is reachable after any heap write commits). `PutOwnBySlot` is only permitted
/// on nursery objects freshly allocated in the same straight-line block and rolled back on bailout.
pub fn is_fast_leaf_candidate(view: &ModuleView<'_>, fa: &FuncAnalysis) -> bool {
    if fa.has_loops
        || !fa.handlers.is_empty()
        || (fa.meta.flags & (ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_NEEDS_ARGC)) != 0
        || fa.meta.code_len > MAX_FAST_LEAF_CODE_LEN
        || fa.insts.len() > MAX_FAST_LEAF_INSTS
        || fa.meta.num_regs > MAX_FAST_LEAF_REGS
        || fa.meta.num_params > 3
        || has_guaranteed_string_add_bail(fa)
    {
        return false;
    }
    let mut pc_to_idx = BTreeMap::new();
    for (idx, inst) in fa.insts.iter().enumerate() {
        pc_to_idx.insert(inst.pc, idx);
    }
    let mut mutated_before = vec![false; fa.insts.len()];
    let mut fresh_mask: u32 = 0;
    for (idx, inst) in fa.insts.iter().enumerate() {
        if fa.label_pcs.contains(&inst.pc) {
            fresh_mask = 0;
        }
        if !is_fast_leaf_op_in_func(Some(view), fa, idx) {
            return false;
        }
        let cur_mut = mutated_before[idx];
        if cur_mut && !is_infallible_post_mutation_op(&inst.op) {
            return false;
        }
        let mut post_mut = cur_mut;
        match inst.op {
            DecodedOp::PutById { obj, val, .. } => {
                if obj >= 24 || val >= 24 {
                    return false;
                }
                post_mut = true;
            }
            DecodedOp::CallBuiltin { dst, base, .. } => {
                if dst >= 24 || base as usize + 1 >= 24 {
                    return false;
                }
                fresh_mask &= !(1u32 << dst);
            }
            DecodedOp::NewObjectWithBuffer { dst, .. } => {
                if dst >= 24 {
                    return false;
                }
                fresh_mask |= 1u32 << dst;
            }
            DecodedOp::PutOwnBySlot { obj, .. } => {
                if obj >= 24 || (fresh_mask & (1u32 << obj)) == 0 {
                    return false;
                }
            }
            DecodedOp::Mov { dst, src } => {
                if dst >= 24 || src >= 24 {
                    return false;
                }
                if (fresh_mask & (1u32 << src)) != 0 {
                    fresh_mask |= 1u32 << dst;
                } else {
                    fresh_mask &= !(1u32 << dst);
                }
            }
            DecodedOp::Ret(_) | DecodedOp::RetUndef | DecodedOp::Jmp { .. } | DecodedOp::Jmp32 { .. } => {
                fresh_mask = 0;
            }
            _ => {
                let (_, defs) = op_use_def(inst.op, fa.meta.num_regs);
                for r in defs.iter() {
                    if r >= 24 {
                        return false;
                    }
                    fresh_mask &= !(1u32 << r);
                }
            }
        }
        if post_mut {
            match inst.op {
                DecodedOp::Ret(_) | DecodedOp::RetUndef => {}
                DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => {
                    if let Some(&tidx) = pc_to_idx.get(&target) {
                        mutated_before[tidx] = true;
                    }
                }
                _ => {
                    if idx + 1 < mutated_before.len() {
                        mutated_before[idx + 1] = true;
                    }
                }
            }
        }
    }
    true
}

/// Returns `true` when `fa` is eligible for zero-frame speculative constructor emission (`fast_ctor`).
///
/// Exactness invariant:
/// - Loop-free, handler-free, non-derived constructible function (`<= 4` params, `<= 24` regs)
///   without nested JS calls. Rollback-safe unpublished-nursery allocations (`NewObjectWithBuffer`,
///   numeric `NewArrayWithBuffer`, and guarded zero-argument built-in `Array()`) preserve the exact
///   deterministic fuel cost of `1` (the outer `Construct` entry).
/// - Requires either `FUNC_FLAG_CLASS_CTOR` or a `LoadThis` + `PutById` pattern so plain non-ctor
///   helper functions never inflate the per-module ctor table.
/// - Rejects constructors with more than 12 `PutById`s onto fresh objects (the nursery `ObjectCell`
///   has 12 inline slots; a 13th field would unconditionally bail and waste allocation + rollback).
/// - `PutById` onto a register proven by forward-CFG intersection to hold freshly bump-allocated
///   nursery `this` or `NewObjectWithBuffer` is rollback-safe via `vm->nursery_ptr = _fl_np0`
///   (and caller `_np0`) on `FL_BAIL()` (inline-slot `PIC_OWN_INLINE` / `PIC_ADD_INLINE` only;
///   zero card-table writes).
/// - Any `PutById` onto a non-fresh object is still restricted to a tail-commit point.
///
/// @ref LLP 0004#settled-decisions-post-blind-panel — sound speculative zero-frame fast_ctor inlining
pub fn is_fast_ctor_candidate(fa: &FuncAnalysis) -> bool {
    is_fast_ctor_candidate_inner(None, fa)
}

pub fn is_fast_ctor_candidate_in(view: &ModuleView<'_>, fa: &FuncAnalysis) -> bool {
    is_fast_ctor_candidate_inner(Some(view), fa)
}

fn is_fast_ctor_candidate_inner(view: Option<&ModuleView<'_>>, fa: &FuncAnalysis) -> bool {
    if fa.has_loops
        || !fa.handlers.is_empty()
        || (fa.meta.flags & FAST_CTOR_DISQUALIFY_FLAGS) != 0
        || fa.meta.code_len > MAX_FAST_LEAF_CODE_LEN
        || fa.insts.len() > MAX_FAST_LEAF_INSTS
        || fa.meta.num_regs > MAX_FAST_LEAF_REGS
        || fa.meta.num_params > 4
        || has_guaranteed_string_add_bail(fa)
    {
        return false;
    }
    let has_class_ctor = (fa.meta.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) != 0;
    let mut saw_load_this = false;
    let mut fresh_puts: usize = 0;
    let n = fa.insts.len();
    let mut pc_to_idx = BTreeMap::new();
    for (idx, inst) in fa.insts.iter().enumerate() {
        pc_to_idx.insert(inst.pc, idx);
    }
    let mut mutated_before = vec![false; n];
    let mut fresh_in: Vec<Option<u32>> = vec![None; n];
    let mut reachable = vec![false; n];
    if n > 0 {
        reachable[0] = true;
        fresh_in[0] = Some(0);
    }
    let jump_target = |op: &DecodedOp| -> Option<(usize, bool)> {
        match *op {
            DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => Some((target, true)),
            DecodedOp::JTrue { target, .. }
            | DecodedOp::JFalse { target, .. }
            | DecodedOp::JNullish { target, .. }
            | DecodedOp::JNotNullish { target, .. }
            | DecodedOp::JTypeOf { target, .. }
            | DecodedOp::JLess { target, .. }
            | DecodedOp::JLessN { target, .. }
            | DecodedOp::JLeN { target, .. }
            | DecodedOp::JStrictEq { target, .. }
            | DecodedOp::JStrictNeq { target, .. }
            | DecodedOp::JStrictEqI8 { target, .. }
            | DecodedOp::JStrictNeqI8 { target, .. } => Some((target, false)),
            _ => None,
        }
    };
    for (idx, inst) in fa.insts.iter().enumerate() {
        if !is_fast_leaf_op_in_func(view, fa, idx) {
            return false;
        }
        if !reachable[idx] {
            continue;
        }
        let cur_mut = mutated_before[idx];
        if cur_mut && !is_infallible_post_mutation_op(&inst.op) {
            return false;
        }
        let mut post_mut = cur_mut;
        let mut fresh_mask = fresh_in[idx].unwrap_or(0);
        match inst.op {
            DecodedOp::LoadThis(dst) => {
                if dst >= 24 {
                    return false;
                }
                saw_load_this = true;
                fresh_mask |= 1u32 << dst;
            }
            DecodedOp::NewObjectWithBuffer { dst, .. } => {
                if dst >= 24 {
                    return false;
                }
                fresh_mask |= 1u32 << dst;
            }
            DecodedOp::PutById { obj, val, .. } => {
                if obj >= 24 || val >= 24 {
                    return false;
                }
                if (fresh_mask & (1u32 << obj)) != 0 {
                    fresh_puts += 1;
                    if fresh_puts > 12 {
                        return false;
                    }
                } else {
                    post_mut = true;
                }
            }
            DecodedOp::PutOwnBySlot { obj, .. } => {
                if obj >= 24 || (fresh_mask & (1u32 << obj)) == 0 {
                    return false;
                }
            }
            DecodedOp::Mov { dst, src } => {
                if dst >= 24 || src >= 24 {
                    return false;
                }
                if (fresh_mask & (1u32 << src)) != 0 {
                    fresh_mask |= 1u32 << dst;
                } else {
                    fresh_mask &= !(1u32 << dst);
                }
            }
            DecodedOp::CallBuiltin { dst, base, .. } => {
                if dst >= 24 || base as usize + 1 >= 24 {
                    return false;
                }
                fresh_mask &= !(1u32 << dst);
            }
            DecodedOp::Ret(_) | DecodedOp::RetUndef => {}
            _ => {
                let (_, defs) = op_use_def(inst.op, fa.meta.num_regs);
                for r in defs.iter() {
                    if r >= 24 {
                        return false;
                    }
                    fresh_mask &= !(1u32 << r);
                }
            }
        }
        let mut prop = |succ: usize| {
            reachable[succ] = true;
            fresh_in[succ] = Some(match fresh_in[succ] {
                Some(prev) => prev & fresh_mask,
                None => fresh_mask,
            });
            if post_mut {
                mutated_before[succ] = true;
            }
        };
        match inst.op {
            DecodedOp::Ret(_) | DecodedOp::RetUndef => {}
            _ => {
                if let Some((target, uncond)) = jump_target(&inst.op) {
                    if let Some(&tidx) = pc_to_idx.get(&target) {
                        prop(tidx);
                    }
                    if !uncond && idx + 1 < n {
                        prop(idx + 1);
                    }
                } else if idx + 1 < n {
                    prop(idx + 1);
                }
            }
        }
    }
    has_class_ctor || (saw_load_this && fresh_puts > 0)
}

/// Emit an inline pure fast truthiness check storing `0`/`1` into `out_var`, or
/// immediately bailing from the fast leaf on unhandled tags (BigInt/Symbol).
fn emit_fast_truthy(out: &mut String, reg: u8, out_var: &str) {
    let _ = writeln!(out, "    uint32_t {out_var};");
    let _ = writeln!(out, "    if (r{reg} < FIRST_TAG_BITS) {{ double _td = u64_to_f64(r{reg}); {out_var} = (_td != 0.0 && _td == _td) ? 1u : 0u; }}");
    let _ = writeln!(out, "    else if (r{reg} == ETAG_TRUE) {{ {out_var} = 1u; }}");
    let _ = writeln!(out, "    else if (r{reg} == ETAG_FALSE || r{reg} == ETAG_UNDEFINED || r{reg} == ETAG_NULL || r{reg} == ETAG_EMPTY) {{ {out_var} = 0u; }}");
    let _ = writeln!(out, "    else if ((r{reg} & PTAG_MASK) == PTAG_STRING) {{ uint32_t _tl; memcpy(&_tl, cage + (uint32_t)r{reg} + 4, 4); {out_var} = _tl != 0u; }}");
    let _ = writeln!(out, "    else if ((r{reg} & PTAG_MASK) == PTAG_OBJECT) {{ {out_var} = 1u; }}");
    let _ = writeln!(out, "    else {{ FL_BAIL(); }}");
}

/// Emit an always-inline speculative fast-leaf helper.
///
/// Returns `1` and writes `*out_ret` on fast-path completion, or returns `0` immediately
/// with zero side effects (rolling back any speculative nursery bump) so the caller falls
/// True iff `fa` is emitted with `IBEX_AOT_FL_INLINE` (`static always_inline`), making it safe
/// to define in a shared multi-shard header without duplicate strong symbols.
pub fn is_always_inline_leaf(fa: &FuncAnalysis) -> bool {
    fa.meta.code_len <= 24
        && !fa.insts.iter().any(|i| {
            op_allocates_in_fast_leaf(&i.op) || matches!(i.op, DecodedOp::GetGlobalById { .. })
        })
}

/// through to the standard `CallFrame` path.
pub fn emit_fast_leaf_helper(
    out: &mut String,
    view: &ModuleView<'_>,
    fa: &FuncAnalysis,
    prefix: &str,
) {
    emit_fast_leaf_inner(out, view, fa, prefix, false);
}

/// Emit a zero-frame speculative constructor helper (`{prefix}_fast_ctor_{fn_id}`).
pub fn emit_fast_ctor_helper(
    out: &mut String,
    view: &ModuleView<'_>,
    fa: &FuncAnalysis,
    prefix: &str,
) {
    emit_fast_leaf_inner(out, view, fa, prefix, true);
}

fn emit_fast_leaf_inner(
    out: &mut String,
    view: &ModuleView<'_>,
    fa: &FuncAnalysis,
    prefix: &str,
    is_ctor: bool,
) {
    let fn_id = fa.fn_id;
    let nregs = fa.meta.num_regs as usize;
    let has_alloc = fa.insts.iter().any(|i| op_allocates_in_fast_leaf(&i.op));
    let always_inline = !is_ctor && is_always_inline_leaf(fa);
    let fn_attr = if always_inline {
        "IBEX_AOT_FL_INLINE"
    } else {
        "IBEX_AOT_LEAF_LINK __attribute__((unused))"
    };
    if is_ctor {
        let _ = writeln!(
            out,
            "{fn_attr} int {prefix}_fast_ctor_{fn_id}(VmState *vm, uint8_t *cage, uint32_t cl_off, Pic4 *ics, uint64_t this_v, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t a3, uint64_t *out_ret) {{"
        );
        let _ = writeln!(
            out,
            "    (void)vm; (void)cage; (void)cl_off; (void)ics; (void)this_v; (void)a0; (void)a1; (void)a2; (void)a3;"
        );
    } else {
        let _ = writeln!(
            out,
            "{fn_attr} int {prefix}_fast_leaf_{fn_id}(VmState *vm, uint8_t *cage, uint32_t cl_off, Pic4 *ics, uint64_t this_v, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t *out_ret) {{"
        );
        let _ = writeln!(
            out,
            "    (void)vm; (void)cage; (void)cl_off; (void)ics; (void)this_v; (void)a0; (void)a1; (void)a2;"
        );
    }
    if has_alloc {
        let _ = writeln!(out, "    uint32_t _fl_np0 = vm->nursery_ptr;");
        let _ = writeln!(out, "#define FL_BAIL() do {{ vm->nursery_ptr = _fl_np0; return 0; }} while (0)");
    } else {
        let _ = writeln!(out, "#define FL_BAIL() return 0");
    }
    for r in 0..nregs {
        let init = match r {
            0 => "a0",
            1 => "a1",
            2 => "a2",
            3 if is_ctor => "a3",
            _ => "ETAG_UNDEFINED",
        };
        let _ = writeln!(out, "    uint64_t r{r} = {init};");
    }

    // Intra-basic-block Same-Object GetById Shape CSE:
    // Because fast-leaf NEVER invokes a slow path, GC, or mutation, once `r{obj}` is
    // verified as `PTAG_OBJECT` + `CELL_OBJECT` in the current straight-line block,
    // its `(obj_ptr, shape_id, inline_cap)` stays unconditionally valid until a label
    // or a write to `r{obj}`!
    let mut cached_objs: BTreeMap<u8, usize> = BTreeMap::new();
    let mut next_cse_id: usize = 0;

    for (i, inst) in fa.insts.iter().enumerate() {
        let pc = inst.pc;
        if fa.label_pcs.contains(&pc) {
            cached_objs.clear();
            let _ = writeln!(out, "L_fl_pc_{pc}: ;");
        }
        if crate::literal::emit_branch(out, view, fa, i, true) {
            continue;
        }
        match inst.op {
            DecodedOp::Ret(reg) => {
                let _ = writeln!(out, "    *out_ret = r{reg}; return 1;");
                cached_objs.clear();
            }
            DecodedOp::RetUndef => {
                let _ = writeln!(out, "    *out_ret = ETAG_UNDEFINED; return 1;");
                cached_objs.clear();
            }
            DecodedOp::Mov { dst, src } => {
                let _ = writeln!(out, "    r{dst} = r{src};");
            }
            DecodedOp::LoadUndef(dst) => {
                let _ = writeln!(out, "    r{dst} = ETAG_UNDEFINED;");
            }
            DecodedOp::LoadNull(dst) => {
                let _ = writeln!(out, "    r{dst} = ETAG_NULL;");
            }
            DecodedOp::LoadTrue(dst) => {
                let _ = writeln!(out, "    r{dst} = ETAG_TRUE;");
            }
            DecodedOp::LoadFalse(dst) => {
                let _ = writeln!(out, "    r{dst} = ETAG_FALSE;");
            }
            DecodedOp::LoadZero(dst) => {
                let _ = writeln!(out, "    r{dst} = UINT64_C(0);");
            }
            DecodedOp::LoadI8 { dst, imm } => {
                let bits = (imm as f64).to_bits();
                let _ = writeln!(out, "    r{dst} = UINT64_C(0x{bits:016x});");
            }
            DecodedOp::LoadI32 { dst, imm } => {
                let bits = (imm as f64).to_bits();
                let _ = writeln!(out, "    r{dst} = UINT64_C(0x{bits:016x});");
            }
            DecodedOp::LoadConstF64 { dst, idx } => {
                let bits = canonical_f64_bits(view.const_f64(idx).unwrap_or(f64::NAN));
                let _ = writeln!(out, "    r{dst} = UINT64_C(0x{bits:016x});");
            }
            DecodedOp::LoadStr { dst, sid } => {
                let _ = writeln!(
                    out,
                    "    {{ uint32_t _sp = vm->mod_strings[{sid}u]; if (__builtin_expect(_sp == 0u, 0)) FL_BAIL(); r{dst} = PTAG_STRING | (uint64_t)_sp; }}"
                );
            }
            DecodedOp::LoadGlobal(dst) => {
                let _ = writeln!(out, "    r{dst} = PTAG_OBJECT | (uint64_t)vm->global_obj;");
            }
            DecodedOp::LoadThis(dst) => {
                let _ = writeln!(out, "    r{dst} = this_v;");
            }
            DecodedOp::GetUpval { dst, idx } => {
                let _ = writeln!(
                    out,
                    "    {{ uint32_t _sv; memcpy(&_sv, cage + cl_off + 24u + (size_t){idx}u * 4u, 4); r{dst} = unpack_sv(cage, _sv); }}"
                );
            }
            DecodedOp::GetUpvals { dst, start, count } => {
                for i in 0..(count as usize) {
                    let _ = writeln!(
                        out,
                        "    {{ uint32_t _sv; memcpy(&_sv, cage + cl_off + 24u + (size_t){}u * 4u, 4); r{} = unpack_sv(cage, _sv); }}",
                        start as usize + i,
                        dst as usize + i
                    );
                }
            }
            DecodedOp::LoadCell { dst, cell } => {
                // Pass-4 verifier + IBS0 snapshot validation guarantee `r{cell}` is a live `CELL_UPVAL_CELL`.
                let _ = writeln!(
                    out,
                    "    {{ uint32_t _sv; memcpy(&_sv, cage + (uint32_t)r{cell} + OFF_UPVAL_VALUE, 4); r{dst} = unpack_sv(cage, _sv); }}"
                );
            }

            DecodedOp::Add { dst, a, b } | DecodedOp::AddN { dst, a, b } => {
                emit_fl_bin_arith(out, dst, a, b, "+");
            }
            DecodedOp::Sub { dst, a, b } | DecodedOp::SubN { dst, a, b } => {
                emit_fl_bin_arith(out, dst, a, b, "-");
            }
            DecodedOp::Mul { dst, a, b } | DecodedOp::MulN { dst, a, b } => {
                emit_fl_bin_arith(out, dst, a, b, "*");
            }
            DecodedOp::Div { dst, a, b } | DecodedOp::DivN { dst, a, b } => {
                emit_fl_bin_arith(out, dst, a, b, "/");
            }
            DecodedOp::Mod { dst, a, b } => {
                let _ = writeln!(
                    out,
                    "    if (__builtin_expect(!((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)), 0)) FL_BAIL();"
                );
                let _ = writeln!(
                    out,
                    "    r{dst} = f64_to_u64(fmod(u64_to_f64(r{a}), u64_to_f64(r{b})));"
                );
            }
            DecodedOp::Neg { dst, src } => {
                let _ = writeln!(
                    out,
                    "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();"
                );
                let _ = writeln!(out, "    r{dst} = f64_to_u64(-u64_to_f64(r{src}));");
            }
            DecodedOp::IncDec { dst, old, delta } => {
                let _ = writeln!(out, "    if (__builtin_expect(r{old} >= FIRST_TAG_BITS, 0)) FL_BAIL();");
                if delta == 0 {
                    if dst != old {
                        let _ = writeln!(out, "    r{dst} = r{old};");
                    }
                } else {
                    let _ = writeln!(out, "    r{dst} = f64_to_u64(u64_to_f64(r{old}) + (double)({delta}));");
                }
            }
            DecodedOp::AddI8N { dst, src, imm } => {
                let _ = writeln!(
                    out,
                    "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();"
                );
                let _ = writeln!(
                    out,
                    "    r{dst} = f64_to_u64(u64_to_f64(r{src}) + (double)({imm}));"
                );
            }
            DecodedOp::BitAndI8N { dst, src, imm } => {
                let _ = writeln!(out, "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ double _da = u64_to_f64(r{src}); r{dst} = f64_to_u64((double)(js_to_i32(_da) & (int32_t)({imm}))); }}");
            }
            DecodedOp::BitAndU16N { dst, src, imm } => {
                let _ = writeln!(out, "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ double _da = u64_to_f64(r{src}); r{dst} = f64_to_u64((double)(js_to_i32(_da) & (int32_t)({imm}u))); }}");
            }
            DecodedOp::ShlI8 { dst, src, imm } => {
                let _ = writeln!(out, "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ double _da = u64_to_f64(r{src}); r{dst} = f64_to_u64((double)(int32_t)((uint32_t)js_to_i32(_da) << {}u)); }}", imm & 31);
            }
            DecodedOp::ShrI8 { dst, src, imm } => {
                let _ = writeln!(out, "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ double _da = u64_to_f64(r{src}); r{dst} = f64_to_u64((double)(js_to_i32(_da) >> {}u)); }}", imm & 31);
            }
            DecodedOp::UShrI8 { dst, src, imm } => {
                let _ = writeln!(out, "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ double _da = u64_to_f64(r{src}); r{dst} = f64_to_u64((double)(((uint32_t)js_to_i32(_da)) >> {}u)); }}", imm & 31);
            }
            DecodedOp::BitAnd { dst, a, b } => {
                emit_fl_bit_binop(out, dst, a, b, "(double)(js_to_i32(_da) & js_to_i32(_db))");
            }
            DecodedOp::BitOr { dst, a, b } => {
                emit_fl_bit_binop(out, dst, a, b, "(double)(js_to_i32(_da) | js_to_i32(_db))");
            }
            DecodedOp::BitXor { dst, a, b } => {
                emit_fl_bit_binop(out, dst, a, b, "(double)(js_to_i32(_da) ^ js_to_i32(_db))");
            }
            DecodedOp::Shl { dst, a, b } => {
                emit_fl_bit_binop(
                    out,
                    dst,
                    a,
                    b,
                    "(double)(int32_t)((uint32_t)js_to_i32(_da) << ((uint32_t)js_to_i32(_db) & 31u))",
                );
            }
            DecodedOp::Shr { dst, a, b } => {
                emit_fl_bit_binop(
                    out,
                    dst,
                    a,
                    b,
                    "(double)(js_to_i32(_da) >> ((uint32_t)js_to_i32(_db) & 31u))",
                );
            }
            DecodedOp::UShr { dst, a, b } => {
                emit_fl_bit_binop(
                    out,
                    dst,
                    a,
                    b,
                    "(double)(((uint32_t)js_to_i32(_da)) >> ((uint32_t)js_to_i32(_db) & 31u))",
                );
            }
            DecodedOp::BitNot { dst, src } => {
                let _ = writeln!(
                    out,
                    "    if (__builtin_expect(!(r{src} < FIRST_TAG_BITS), 0)) FL_BAIL();"
                );
                let _ = writeln!(
                    out,
                    "    r{dst} = f64_to_u64((double)(~js_to_i32(u64_to_f64(r{src}))));"
                );
            }
            DecodedOp::Not { dst, src } => {
                out.push_str("    {\n");
                emit_fast_truthy(out, src, "_nt");
                let _ = writeln!(out, "    r{dst} = _nt ? ETAG_FALSE : ETAG_TRUE; }}");
            }
            DecodedOp::TypeOf { dst, src } => {
                let _ = writeln!(out, "    r{dst} = inline_typeof_val(vm, cage, r{src});");
            }

            DecodedOp::Eq { dst, a, b } => emit_fl_num_cmp(out, dst, a, b, "=="),
            DecodedOp::Neq { dst, a, b } => emit_fl_num_cmp(out, dst, a, b, "!="),
            DecodedOp::Lt { dst, a, b } => emit_fl_num_cmp(out, dst, a, b, "<"),
            DecodedOp::Le { dst, a, b } => emit_fl_num_cmp(out, dst, a, b, "<="),
            DecodedOp::Gt { dst, a, b } => emit_fl_num_cmp(out, dst, a, b, ">"),
            DecodedOp::Ge { dst, a, b } => emit_fl_num_cmp(out, dst, a, b, ">="),
            DecodedOp::StrictEq { dst, a, b } => emit_fl_strict_eq(out, dst, a, b, false),
            DecodedOp::StrictNeq { dst, a, b } => emit_fl_strict_eq(out, dst, a, b, true),

            DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => {
                let _ = writeln!(out, "    goto L_fl_pc_{target};");
                cached_objs.clear();
            }
            DecodedOp::JTrue { cond, target } => {
                out.push_str("    {\n");
                emit_fast_truthy(out, cond, "_jt");
                let _ = writeln!(out, "    if (_jt) goto L_fl_pc_{target}; }}");
            }
            DecodedOp::JFalse { cond, target } => {
                out.push_str("    {\n");
                emit_fast_truthy(out, cond, "_jf");
                let _ = writeln!(out, "    if (!_jf) goto L_fl_pc_{target}; }}");
            }
            DecodedOp::JNullish { cond, target } => {
                let _ = writeln!(
                    out,
                    "    if (r{cond} == ETAG_UNDEFINED || r{cond} == ETAG_NULL) goto L_fl_pc_{target};"
                );
            }
            DecodedOp::JNotNullish { cond, target } => {
                let _ = writeln!(
                    out,
                    "    if (r{cond} != ETAG_UNDEFINED && r{cond} != ETAG_NULL) goto L_fl_pc_{target};"
                );
            }
            DecodedOp::JTypeOf { src, tag, target } => {
                let _ = writeln!(
                    out,
                    "    if (inline_typeof_matches(vm, cage, r{src}, {tag}u)) goto L_fl_pc_{target};"
                );
            }
            DecodedOp::JLess { a, b, target } | DecodedOp::JLessN { a, b, target } => {
                let _ = writeln!(
                    out,
                    "    if (__builtin_expect(!((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)), 0)) FL_BAIL();"
                );
                let _ = writeln!(
                    out,
                    "    if (u64_to_f64(r{a}) < u64_to_f64(r{b})) goto L_fl_pc_{target};"
                );
            }
            DecodedOp::JLeN { a, b, target } => {
                let _ = writeln!(
                    out,
                    "    if (__builtin_expect(!((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)), 0)) FL_BAIL();"
                );
                let _ = writeln!(
                    out,
                    "    if (u64_to_f64(r{a}) <= u64_to_f64(r{b})) goto L_fl_pc_{target};"
                );
            }
            DecodedOp::JStrictEq { a, b, target } => {
                emit_fl_jstrict(out, a, b, target, false);
            }
            DecodedOp::JStrictNeq { a, b, target } => {
                emit_fl_jstrict(out, a, b, target, true);
            }
            DecodedOp::JStrictEqI8 { a, imm, target } => {
                let _ = writeln!(out, "    if (r{a} < FIRST_TAG_BITS && u64_to_f64(r{a}) == (double)({imm})) goto L_fl_pc_{target};");
            }
            DecodedOp::JStrictNeqI8 { a, imm, target } => {
                let _ = writeln!(out, "    if (!(r{a} < FIRST_TAG_BITS && u64_to_f64(r{a}) == (double)({imm}))) goto L_fl_pc_{target};");
            }

            DecodedOp::GetLength { dst, obj } => {
                let _ = writeln!(out, "    if ((r{obj} & PTAG_MASK) == PTAG_OBJECT) {{");
                let _ = writeln!(out, "        const uint8_t *_o = cage + (uint32_t)r{obj}; uint32_t _m; memcpy(&_m, _o, 4); uint32_t _k = _m & 0xffu;");
                let _ = writeln!(out, "        if (__builtin_expect(_k == CELL_ARRAY, 1)) {{ uint32_t _l; memcpy(&_l, _o + 4, 4); r{dst} = f64_to_u64((double)_l); }}");
                let _ = writeln!(out, "        else if (_k == CELL_TYPED_ARRAY && (_m & FLAG_TA_AUTO_LEN) == 0u) {{ uint32_t _ab, _tp, _ta_h; memcpy(&_ab, _o + 8, 4); memcpy(&_tp, _o + 32, 4); memcpy(&_ta_h, _o + 24, 4); if (_ab == 0u || _tp != 0u) FL_BAIL(); uint32_t _am, _aept; memcpy(&_am, cage + _ab, 4); memcpy(&_aept, cage + _ab + 16, 4); const uint8_t *_ep; uint32_t _el; if ((_am & 0xffu) != CELL_ARRAY_BUFFER || (_am & FLAG_AB_RESIZABLE) != 0u || _aept != _ta_h || !ept_resolve_buffer_ro(vm, _aept, &_ep, &_el)) FL_BAIL(); uint32_t _l; memcpy(&_l, _o + 4, 4); r{dst} = f64_to_u64((double)_l); }} else FL_BAIL();");
                let _ = writeln!(out, "    }} else if ((r{obj} & PTAG_MASK) == PTAG_STRING) {{");
                let _ = writeln!(out, "        uint32_t _l; memcpy(&_l, cage + (uint32_t)r{obj} + 4, 4); r{dst} = f64_to_u64((double)_l);");
                let _ = writeln!(out, "    }} else FL_BAIL();");
            }

            DecodedOp::NewArrayWithBuffer { dst, tid } => {
                let _ = writeln!(out, "    if (__builtin_expect(!inline_new_array_buf_fast(vm, cage, {tid}u, &r{dst}), 0)) FL_BAIL();");
            }

            DecodedOp::NewObjectWithBuffer { dst, tid } => {
                let _ = writeln!(out, "    {{ ObjTmplEntry *_te = &vm->obj_tmpls[{tid}u];");
                let _ = writeln!(out, "      if (__builtin_expect(vm->gc_stress || !_te->ready || (uint64_t)vm->nursery_ptr + (uint64_t)_te->alloc_bytes > (uint64_t)vm->nursery_end, 0)) FL_BAIL();");
                let _ = writeln!(out, "      uint32_t _off = vm->nursery_ptr; vm->nursery_ptr = _off + _te->alloc_bytes;");
                let _ = writeln!(out, "      uint8_t *_p = cage + _off; uint16_t _ic = _te->inline_cap;");
                let _ = writeln!(out, "      uint32_t _m = CELL_OBJECT | ((uint32_t)_ic << 16), _z = 0u, _pr = vm->object_proto;");
                let _ = writeln!(out, "      memcpy(_p, &_m, 4); memcpy(_p + 4, &_te->shape_id, 4); memcpy(_p + 8, &_z, 4); memcpy(_p + 12, &_pr, 4);");
                let _ = writeln!(out, "      copy_slots_fast(_p + 16, _te->slots, _ic);");
                let _ = writeln!(out, "      r{dst} = PTAG_OBJECT | (uint64_t)_off; }}");
            }

            DecodedOp::PutOwnBySlot { obj, slot, val } => {
                let _ = writeln!(out, "    if (__builtin_expect((r{obj} & PTAG_MASK) != PTAG_OBJECT, 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ uint32_t _off = (uint32_t)r{obj}; uint8_t *_o = cage + _off;");
                let _ = writeln!(out, "      uint32_t _m; memcpy(&_m, _o, 4); uint32_t _sv;");
                let _ = writeln!(out, "      if (__builtin_expect((_m & (0xffu | FLAG_FROZEN | FLAG_IMMUTABLE_PROTO)) != CELL_OBJECT || {slot}u >= (_m >> 16) || !try_pack_sv_fast(vm, cage, r{val}, &_sv), 0)) FL_BAIL();");
                let _ = writeln!(out, "      memcpy(_o + 16 + (size_t){slot}u * 4u, &_sv, 4); check_write_barrier(vm, cage, _off, _sv); }}");
            }

            DecodedOp::GetByVal { dst, obj, key } => {
                let _ = writeln!(out, "    if (__builtin_expect(((r{obj} & PTAG_MASK) != PTAG_OBJECT) | (r{key} >= FIRST_TAG_BITS), 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ const uint8_t *_vo = cage + (uint32_t)r{obj}; uint32_t _vm; memcpy(&_vm, _vo, 4); uint32_t _vk = _vm & 0xffu;");
                let _ = writeln!(out, "      double _kd = u64_to_f64(r{key}); if (__builtin_expect(!(_kd >= 0.0 && _kd <= 2147483647.0), 0)) FL_BAIL();");
                let _ = writeln!(out, "      int32_t _si = (int32_t)_kd; if (__builtin_expect((double)_si != _kd, 0)) FL_BAIL();");
                let _ = writeln!(out, "      uint32_t _idx = (uint32_t)_si, _vlen; memcpy(&_vlen, _vo + 4, 4);");
                let _ = writeln!(out, "      if (_vk == CELL_ARRAY && _idx < _vlen) {{");
                let _ = writeln!(out, "          uint32_t _st; memcpy(&_st, _vo + 12, 4); if (__builtin_expect(_st == 0u, 0)) FL_BAIL(); uint16_t _ek = (uint16_t)(_vm >> 16);");
                let _ = writeln!(out, "          if (_ek == 0u) {{ uint32_t _dl; memcpy(&_dl, cage + _st + 8, 4); if (__builtin_expect(_idx >= _dl, 0)) FL_BAIL(); double _dv; memcpy(&_dv, cage + _st + 16 + (size_t)_idx * 8u, 8); r{dst} = f64_to_u64(_dv); }}");
                let _ = writeln!(out, "          else {{ uint32_t _sl; memcpy(&_sl, cage + _st + 8, 4); if (__builtin_expect(_idx >= _sl, 0)) FL_BAIL(); uint32_t _sv; memcpy(&_sv, cage + _st + 16 + (size_t)_idx * 4u, 4); if (__builtin_expect(_sv == SV_EMPTY, 0)) FL_BAIL(); r{dst} = unpack_sv(cage, _sv); }}");
                let _ = writeln!(out, "      }} else if (_vk == CELL_TYPED_ARRAY && _idx < _vlen) {{");
                let _ = writeln!(out, "          uint64_t _tv; if (!inline_ta_get(vm, cage, _vo, _vm, _idx, &_tv)) FL_BAIL(); r{dst} = _tv;");
                let _ = writeln!(out, "      }} else FL_BAIL(); }}");
            }

            DecodedOp::GetByIdx { dst, obj, idx } => {
                let _ = writeln!(out, "    if (__builtin_expect((r{obj} & PTAG_MASK) != PTAG_OBJECT, 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ const uint8_t *_vo = cage + (uint32_t)r{obj}; uint64_t _vh; memcpy(&_vh, _vo, 8); uint32_t _vm = (uint32_t)_vh, _vl = (uint32_t)(_vh >> 32);");
                let _ = writeln!(out, "      if (__builtin_expect((_vm & 0xffu) != CELL_ARRAY || {idx}u >= _vl, 0)) FL_BAIL();");
                let _ = writeln!(out, "      uint32_t _st; memcpy(&_st, _vo + 12, 4); if (__builtin_expect(_st == 0u, 0)) FL_BAIL();");
                let _ = writeln!(out, "      uint32_t _sl; memcpy(&_sl, cage + _st + 8, 4); if (__builtin_expect({idx}u >= _sl, 0)) FL_BAIL();");
                let _ = writeln!(out, "      if ((_vm >> 16) == 0u) {{ double _dv; memcpy(&_dv, cage + _st + 16 + (size_t){idx}u * 8u, 8); r{dst} = f64_to_u64(_dv); }}");
                let _ = writeln!(out, "      else {{ uint32_t _sv; memcpy(&_sv, cage + _st + 16 + (size_t){idx}u * 4u, 4); if (__builtin_expect(_sv == SV_EMPTY, 0)) FL_BAIL(); r{dst} = unpack_sv(cage, _sv); }} }}");
            }

            // @ref LLP 0007.005#1-inline-getglobalbyid-cap_fast_f64_val_14-and-top-level-math-unary-fast-path — own data only (monomorphic PIC + dict mega_get), bail on getters and missing globals
            DecodedOp::GetGlobalById { dst, atom, ic } => {
                let _ = writeln!(out, "    {{ const uint8_t *_g = cage + vm->global_obj; uint64_t _h; memcpy(&_h, _g, 8);");
                let _ = writeln!(out, "      const PicEntry *_e = ics[{ic}u].entries; uint32_t _cap = (uint32_t)_h >> 16, _gsh = (uint32_t)(_h >> 32), _k, _slot, _aux;");
                let _ = writeln!(out, "      if (__builtin_expect(_e[0].shape_id && _e[0].shape_id == _gsh, 1)) {{ _k = _e[0].kind_epoch & 0xffu; _slot = _e[0].slot; _aux = _e[0].aux_u32; }}");
                let _ = writeln!(out, "      else if (__builtin_expect(_e[3].shape_id != 0u, 0)) {{ uint32_t _mk = (vm->cur_module_id << 16) | (uint32_t){atom}u;");
                let _ = writeln!(out, "          const MegaGetEntry *_me = &vm->mega_get[((_gsh * 2654435761u) ^ (_mk * 40503u)) & 4094u];");
                let _ = writeln!(out, "          if (_me->shape_id != _gsh || _me->mod_key != _mk) _me++;");
                let _ = writeln!(out, "          if (__builtin_expect(_me->shape_id != _gsh || _me->mod_key != _mk, 0)) FL_BAIL();");
                let _ = writeln!(out, "          _k = _me->kind_epoch & 0xffu; _slot = _me->slot; _aux = _me->aux_u32; }} else FL_BAIL();");
                let _ = writeln!(out, "      if (_k == PIC_OWN_OVERFLOW && _aux == _cap && _slot <= UINT32_MAX - _cap) _slot += _cap;");
                let _ = writeln!(out, "      else if (_k != PIC_OWN_INLINE || _slot >= _cap) FL_BAIL();");
                let _ = writeln!(out, "      if (!inline_read_own_slot(cage, _g, _cap, _slot, &r{dst})) FL_BAIL(); }}");
            }

            DecodedOp::GetById { dst, obj, ic, .. } => {
                let cse_id = if let Some(&existing) = cached_objs.get(&obj) {
                    existing
                } else {
                    let id = next_cse_id;
                    next_cse_id += 1;
                    let _ = writeln!(
                        out,
                        "    if (__builtin_expect((r{obj} & PTAG_MASK) != PTAG_OBJECT, 0)) FL_BAIL();"
                    );
                    let _ = writeln!(
                        out,
                        "    const uint8_t *_fo_{id} = cage + (uint32_t)r{obj}; uint32_t _fm_{id}; memcpy(&_fm_{id}, _fo_{id}, 4);"
                    );
                    let _ = writeln!(
                        out,
                        "    if (__builtin_expect((_fm_{id} & 0xffu) != CELL_OBJECT, 0)) FL_BAIL();"
                    );
                    let _ = writeln!(
                        out,
                        "    uint32_t _fsh_{id}; memcpy(&_fsh_{id}, _fo_{id} + 4, 4); uint32_t _fic_{id} = _fm_{id} >> 16;"
                    );
                    if dst != obj {
                        cached_objs.insert(obj, id);
                    }
                    id
                };
                emit_fl_pic_load(out, dst, ic, cse_id, first_field_use(fa, pc, dst));
            }

            DecodedOp::PutById { obj, val, ic, .. } => {
                let _ = writeln!(out, "    if (__builtin_expect((r{obj} & PTAG_MASK) != PTAG_OBJECT, 0)) FL_BAIL();");
                let _ = writeln!(out, "    {{ uint32_t _poff = (uint32_t)r{obj}; uint8_t *_po = cage + _poff; uint64_t _phdr; memcpy(&_phdr, _po, 8);");
                let _ = writeln!(out, "      if (__builtin_expect(((uint32_t)_phdr & 0xffu) != CELL_OBJECT, 0)) FL_BAIL();");
                let _ = writeln!(out, "      uint32_t _psh = (uint32_t)(_phdr >> 32), _pic_ic = ((uint32_t)_phdr) >> 16; const Pic4 *_ppic = &ics[{ic}u];");
                let _ = writeln!(out, "      int _pdone = 0;");
                if is_ctor {
                    let _ = writeln!(out, "      const PicEntry *_pe0 = &_ppic->entries[0];");
                    let _ = writeln!(out, "      if (__builtin_expect(_pe0->shape_id == _psh, 1)) {{");
                    let _ = writeln!(out, "          uint32_t _pke = _pe0->kind_epoch, _pkd = _pke & 0xffu, _psl = _pe0->slot, _psv;");
                    let _ = writeln!(out, "          if (__builtin_expect(_pkd == PIC_ADD_INLINE && (_pke >> 8) == (vm->proto_epoch & 0x00ffffffu) && _psl < _pic_ic, 1)) {{");
                    let _ = writeln!(out, "              if (!try_pack_sv_fast(vm, cage, r{val}, &_psv)) FL_BAIL();");
                    let _ = writeln!(out, "              uint32_t _nsh = _pe0->aux_u32; memcpy(_po + 16 + (size_t)_psl * 4u, &_psv, 4); memcpy(_po + 4, &_nsh, 4); check_write_barrier(vm, cage, _poff, _psv); _pdone = 1;");
                    let _ = writeln!(out, "          }} else if (_pkd == PIC_OWN_INLINE && _psl < _pic_ic) {{");
                    let _ = writeln!(out, "              if (!try_pack_sv_fast(vm, cage, r{val}, &_psv)) FL_BAIL();");
                    let _ = writeln!(out, "              memcpy(_po + 16 + (size_t)_psl * 4u, &_psv, 4); check_write_barrier(vm, cage, _poff, _psv); _pdone = 1;");
                    let _ = writeln!(out, "          }}");
                    let _ = writeln!(out, "      }}");
                    let _ = writeln!(out, "      if (__builtin_expect(!_pdone, 0)) {{ for (int _pk = 0; _pk < 4; _pk++) {{");
                } else {
                    let _ = writeln!(out, "      for (int _pk = 0; _pk < 4; _pk++) {{");
                }
                let _ = writeln!(out, "          if (_ppic->entries[_pk].shape_id == _psh) {{");
                let _ = writeln!(out, "              uint32_t _pke = _ppic->entries[_pk].kind_epoch, _pkd = _pke & 0xffu, _psl = _ppic->entries[_pk].slot, _psv;");
                let _ = writeln!(out, "              if (_pkd == PIC_OWN_INLINE || _pkd == PIC_OWN_OVERFLOW) {{");
                let _ = writeln!(out, "                  uint32_t _rsl = (_pkd == PIC_OWN_INLINE) ? _psl : (_ppic->entries[_pk].aux_u32 + _psl);");
                let _ = writeln!(out, "                  if (_rsl < _pic_ic) {{");
                let _ = writeln!(out, "                      if (!try_pack_sv_fast(vm, cage, r{val}, &_psv)) FL_BAIL();");
                let _ = writeln!(out, "                      memcpy(_po + 16 + (size_t)_rsl * 4u, &_psv, 4); check_write_barrier(vm, cage, _poff, _psv); _pdone = 1;");
                let _ = writeln!(out, "                  }} else {{");
                let _ = writeln!(out, "                      uint32_t _ovf; memcpy(&_ovf, _po + 8, 4); if (_ovf == 0u) FL_BAIL();");
                let _ = writeln!(out, "                      uint32_t _ovl; memcpy(&_ovl, cage + _ovf + 8, 4); if ((_rsl - _pic_ic) >= _ovl) FL_BAIL();");
                let _ = writeln!(out, "                      if (!try_pack_sv_fast(vm, cage, r{val}, &_psv)) FL_BAIL();");
                let _ = writeln!(out, "                      memcpy(cage + _ovf + 16 + (size_t)(_rsl - _pic_ic) * 4u, &_psv, 4); check_write_barrier(vm, cage, _ovf, _psv); _pdone = 1;");
                let _ = writeln!(out, "                  }}");
                let _ = writeln!(out, "              }} else if (_pkd == PIC_ADD_INLINE && (_pke >> 8) == (vm->proto_epoch & 0x00ffffffu) && _psl < _pic_ic) {{");
                let _ = writeln!(out, "                  if (!try_pack_sv_fast(vm, cage, r{val}, &_psv)) FL_BAIL();");
                let _ = writeln!(out, "                  uint32_t _nsh = _ppic->entries[_pk].aux_u32;");
                let _ = writeln!(out, "                  memcpy(_po + 16 + (size_t)_psl * 4u, &_psv, 4); memcpy(_po + 4, &_nsh, 4); check_write_barrier(vm, cage, _poff, _psv); _pdone = 1;");
                let _ = writeln!(out, "              }}");
                let _ = writeln!(out, "              break;");
                let _ = writeln!(out, "          }}");
                let _ = writeln!(out, "      }}");
                if is_ctor {
                    let _ = writeln!(out, "      }}");
                }
                let _ = writeln!(out, "      if (__builtin_expect(!_pdone, 0)) FL_BAIL(); }}");
                cached_objs.clear();
            }

            DecodedOp::Construct { dst, base, argc: 0 }
            | DecodedOp::Call0 { dst, callee: base } => {
                // @ref LLP 0004#settled-decisions-post-blind-panel — rollback-safe zero-arg built-in Array() nursery alloc
                let _ = writeln!(out, "    if (__builtin_expect(r{base} != (PTAG_OBJECT | (uint64_t)vm->array_ctor) || !inline_try_array_ctor_fast(vm, cage, NULL, 0u, &r{dst}), 0)) FL_BAIL();");
            }

            DecodedOp::CallBuiltin { dst, bid: 550, base, argc: 2 } => {
                let b1 = base + 1;
                emit_fl_bin_arith(out, dst, base, b1, "+");
            }

            _ => unreachable!("unexpected op in fast_leaf helper: {:?}", inst.op),
        }

        // Remove any cached object register overwritten by this instruction.
        let (_, defs) = op_use_def(inst.op, fa.meta.num_regs);
        for r in defs.iter() {
            cached_objs.remove(&r);
        }
    }

    let _ = writeln!(out, "    *out_ret = ETAG_UNDEFINED; return 1;");
    let _ = writeln!(out, "#undef FL_BAIL");
    let _ = writeln!(out, "}}\n");
}

/// Emit a single shared per-module fast-leaf dispatcher for bundles with >8 leaf functions,
/// enabling zero-frame fast-leaf execution across `compact_call` and normal calls without `.text` bloat.
pub fn emit_fast_leaf_dispatcher(out: &mut String, prefix: &str, dispatch_leaves: &[u32]) {
    let _ = writeln!(
        out,
        "IBEX_AOT_LEAF_LINK __attribute__((noinline, unused)) int {prefix}_dispatch_fast_leaf(VmState *vm, uint8_t *cage, uint32_t cfid, uint32_t cl_off, uint64_t tv, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t *out_ret) {{"
    );
    if dispatch_leaves.is_empty() {
        let _ = writeln!(out, "    (void)vm; (void)cage; (void)cfid; (void)cl_off; (void)tv; (void)a0; (void)a1; (void)a2; (void)out_ret; return 0;");
        let _ = writeln!(out, "}}\n");
        return;
    }
    let _ = writeln!(out, "    switch (cfid) {{");
    for &lid in dispatch_leaves {
        let _ = writeln!(
            out,
            "        case {lid}u: {{ FuncExecMeta *lfm = &vm->funcs[{lid}u]; return (__builtin_expect(lfm->aot_fn == {prefix}_fn_{lid}, 1)) ? {prefix}_fast_leaf_{lid}(vm, cage, cl_off, lfm->ics, tv, a0, a1, a2, out_ret) : 0; }}"
        );
    }
    let _ = writeln!(out, "        default: return 0;");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}\n");
}

/// Emit the bitmask table, forward declarations, and `{prefix}_IS_CTOR_LEAF` macro for fast ctors.
pub fn emit_fast_ctor_decls(
    out: &mut String,
    prefix: &str,
    dispatch_ctors: &[u32],
    sharded_header: bool,
) {
    if dispatch_ctors.is_empty() {
        return;
    }
    let max_ctor = dispatch_ctors.iter().copied().max().unwrap_or(0) + 1;
    let nwords = (max_ctor as usize).div_ceil(64);
    if sharded_header {
        let _ = writeln!(
            out,
            "extern __attribute__((visibility(\"hidden\"))) const uint64_t {prefix}_ctor_bits[{nwords}];"
        );
        let _ = writeln!(
            out,
            "extern __attribute__((visibility(\"hidden\"))) int {prefix}_dispatch_fast_ctor(VmState *vm, uint8_t *cage, uint32_t cfid, uint32_t cl_off, uint64_t tv, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t a3, uint64_t *out_ret);"
        );
        for &cid in dispatch_ctors {
            let _ = writeln!(
                out,
                "extern __attribute__((visibility(\"hidden\"))) int {prefix}_fast_ctor_{cid}(VmState *vm, uint8_t *cage, uint32_t cl_off, Pic4 *ics, uint64_t this_v, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t a3, uint64_t *out_ret);"
            );
        }
    } else {
        emit_ctor_bits_def(out, prefix, dispatch_ctors, "static");
        let _ = writeln!(
            out,
            "static int {prefix}_dispatch_fast_ctor(VmState *vm, uint8_t *cage, uint32_t cfid, uint32_t cl_off, uint64_t tv, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t a3, uint64_t *out_ret);"
        );
    }
    let _ = writeln!(
        out,
        "#define {prefix}_IS_CTOR_LEAF(fid) ((fid) < {max_ctor}u && (({prefix}_ctor_bits[(fid) >> 6] >> ((fid) & 63u)) & UINT64_C(1)))"
    );
}

/// Emit the `{prefix}_ctor_bits` bitset definition.
pub fn emit_ctor_bits_def(out: &mut String, prefix: &str, dispatch_ctors: &[u32], linkage: &str) {
    let max_ctor = dispatch_ctors.iter().copied().max().unwrap_or(0) + 1;
    let nwords = (max_ctor as usize).div_ceil(64);
    let mut words = vec![0u64; nwords];
    for &cid in dispatch_ctors {
        words[(cid as usize) >> 6] |= 1u64 << (cid & 63);
    }
    let _ = write!(out, "{linkage} const uint64_t {prefix}_ctor_bits[{nwords}] = {{");
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "UINT64_C(0x{w:016x})");
    }
    let _ = writeln!(out, "}};");
}

/// Emit `{prefix}_dispatch_fast_ctor`, routing `cfid` to its zero-frame `{prefix}_fast_ctor_{cid}`.
pub fn emit_fast_ctor_dispatcher(out: &mut String, prefix: &str, dispatch_ctors: &[u32]) {
    debug_assert!(!dispatch_ctors.is_empty());
    let _ = writeln!(
        out,
        "IBEX_AOT_LEAF_LINK __attribute__((noinline, unused)) int {prefix}_dispatch_fast_ctor(VmState *vm, uint8_t *cage, uint32_t cfid, uint32_t cl_off, uint64_t tv, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t a3, uint64_t *out_ret) {{"
    );
    let _ = writeln!(out, "    switch (cfid) {{");
    for &cid in dispatch_ctors {
        let _ = writeln!(
            out,
            "        case {cid}u: {{ FuncExecMeta *lfm = &vm->funcs[{cid}u]; return (__builtin_expect(lfm->aot_fn == {prefix}_fn_{cid}, 1)) ? {prefix}_fast_ctor_{cid}(vm, cage, cl_off, lfm->ics, tv, a0, a1, a2, a3, out_ret) : 0; }}"
        );
    }
    let _ = writeln!(out, "        default: return 0;");
    let _ = writeln!(out, "    }}");
    let _ = writeln!(out, "}}\n");
}

fn emit_fl_bin_arith(out: &mut String, dst: u8, a: u8, b: u8, op: &str) {
    let _ = writeln!(
        out,
        "    if (__builtin_expect(!((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)), 0)) FL_BAIL();"
    );
    let _ = writeln!(
        out,
        "    r{dst} = f64_to_u64(u64_to_f64(r{a}) {op} u64_to_f64(r{b}));"
    );
}

fn emit_fl_bit_binop(out: &mut String, dst: u8, a: u8, b: u8, expr: &str) {
    let _ = writeln!(
        out,
        "    if (__builtin_expect(!((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)), 0)) FL_BAIL();"
    );
    let _ = writeln!(
        out,
        "    {{ double _da = u64_to_f64(r{a}), _db = u64_to_f64(r{b}); r{dst} = f64_to_u64({expr}); }}"
    );
}

fn emit_fl_num_cmp(out: &mut String, dst: u8, a: u8, b: u8, op: &str) {
    let _ = writeln!(
        out,
        "    if (__builtin_expect(!((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)), 0)) FL_BAIL();"
    );
    let _ = writeln!(
        out,
        "    r{dst} = ETAG_BOOL | (uint32_t)(u64_to_f64(r{a}) {op} u64_to_f64(r{b}));"
    );
}

fn emit_fl_strict_eq(out: &mut String, dst: u8, a: u8, b: u8, negate: bool) {
    let (cmp, same, diff) = if negate { ("!=", "0u", "1u") } else { ("==", "1u", "0u") };
    let _ = writeln!(out, "    if ((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)) {{ r{dst} = ETAG_BOOL | (uint32_t)(u64_to_f64(r{a}) {cmp} u64_to_f64(r{b})); }}");
    let _ = writeln!(out, "    else if (r{a} == r{b}) {{ r{dst} = ETAG_BOOL | {same}; }}");
    let _ = writeln!(out, "    else if (((r{a} & PTAG_MASK) == PTAG_STRING) & ((r{b} & PTAG_MASK) == PTAG_STRING)) {{");
    let _ = writeln!(out, "        const uint8_t *_sa = cage + (uint32_t)r{a}, *_sb = cage + (uint32_t)r{b};");
    let _ = writeln!(out, "        uint32_t _ma, _mb; memcpy(&_ma, _sa, 4); memcpy(&_mb, _sb, 4);");
    let _ = writeln!(out, "        if (((_ma & 0x05ffu) == CELL_STRING_INLINE) & ((_mb & 0x05ffu) == CELL_STRING_INLINE)) {{");
    let _ = writeln!(out, "            uint32_t _la, _lb; memcpy(&_la, _sa + 12, 4); memcpy(&_lb, _sb + 12, 4);");
    let _ = writeln!(out, "            uint32_t _eq = (_la == _lb && (_la == 0u || memcmp(_sa + 16, _sb + 16, _la) == 0)) ? 1u : 0u;");
    if negate {
        let _ = writeln!(out, "            r{dst} = ETAG_BOOL | (_eq ^ 1u);");
    } else {
        let _ = writeln!(out, "            r{dst} = ETAG_BOOL | _eq;");
    }
    let _ = writeln!(out, "        }} else FL_BAIL();");
    let _ = writeln!(out, "    }} else if (((r{a} & PTAG_MASK) == PTAG_BIGINT) & ((r{b} & PTAG_MASK) == PTAG_BIGINT)) {{ FL_BAIL(); }}");
    let _ = writeln!(out, "    else {{ r{dst} = ETAG_BOOL | {diff}; }}");
}

fn emit_fl_jstrict(out: &mut String, a: u8, b: u8, target: usize, negate: bool) {
    let cond = if negate { "!_eq" } else { "_eq" };
    let _ = writeln!(out, "    {{ uint32_t _eq;");
    let _ = writeln!(out, "      if ((r{a} < FIRST_TAG_BITS) & (r{b} < FIRST_TAG_BITS)) _eq = (uint32_t)(u64_to_f64(r{a}) == u64_to_f64(r{b}));");
    let _ = writeln!(out, "      else if (r{a} == r{b}) _eq = 1u;");
    let _ = writeln!(out, "      else if (((r{a} & PTAG_MASK) == PTAG_STRING) & ((r{b} & PTAG_MASK) == PTAG_STRING)) {{");
    let _ = writeln!(out, "          const uint8_t *_sa = cage + (uint32_t)r{a}, *_sb = cage + (uint32_t)r{b};");
    let _ = writeln!(out, "          uint32_t _ma, _mb; memcpy(&_ma, _sa, 4); memcpy(&_mb, _sb, 4);");
    let _ = writeln!(out, "          if (((_ma & 0x05ffu) == CELL_STRING_INLINE) & ((_mb & 0x05ffu) == CELL_STRING_INLINE)) {{");
    let _ = writeln!(out, "              uint32_t _la, _lb; memcpy(&_la, _sa + 12, 4); memcpy(&_lb, _sb + 12, 4);");
    let _ = writeln!(out, "              _eq = (_la == _lb && (_la == 0u || memcmp(_sa + 16, _sb + 16, _la) == 0)) ? 1u : 0u;");
    let _ = writeln!(out, "          }} else FL_BAIL();");
    let _ = writeln!(out, "      }} else if (((r{a} & PTAG_MASK) == PTAG_BIGINT) & ((r{b} & PTAG_MASK) == PTAG_BIGINT)) FL_BAIL();");
    let _ = writeln!(out, "      else _eq = 0u;");
    let _ = writeln!(out, "      if ({cond}) goto L_fl_pc_{target}; }}");
}

// A leaf already bails on non-numeric arithmetic or a non-object receiver.
// Use that same guard at unpack time without crossing a label, unrelated branch, return, or overwrite.
fn first_field_use(fa: &FuncAnalysis, pc: usize, dst: u8) -> Option<DecodedOp> {
    let start = fa.pc_to_idx[&pc] + 1;
    for inst in &fa.insts[start..] {
        if fa.label_pcs.contains(&inst.pc) {
            break;
        }
        let (uses, defs) = op_use_def(inst.op, fa.meta.num_regs);
        if uses.contains(dst) {
            return Some(inst.op);
        }
        if defs.contains(dst)
            || inst.op.jump_target().is_some()
            || matches!(inst.op, DecodedOp::Ret(_) | DecodedOp::RetUndef)
        {
            break;
        }
    }
    None
}

// @ref LLP 0004#implementation-status-2026-12-02 — speculative PIC load specialized by first straight-line use
fn emit_fl_pic_load(out: &mut String, dst: u8, ic: u8, c: usize, consumer: Option<DecodedOp>) {
    use DecodedOp::*;

    // Keep `is_obj` and `is_num` strictly in lockstep with fast-leaf emitters that unconditionally
    // `FL_BAIL()` on non-object receivers or non-numeric (`>= FIRST_TAG_BITS`) operands; adding a
    // broader fast path (e.g. string receivers or non-numeric arithmetic) to any listed op requires
    // removing it here to avoid spurious bailouts.
    let is_obj = matches!(
        consumer,
        Some(
            GetById { obj, .. }
                | GetByVal { obj, .. }
                | GetByIdx { obj, .. }
                | PutById { obj, .. }
        ) if obj == dst
    );
    let is_num = !is_obj
        && matches!(
            consumer,
            Some(
                Eq { .. }
                    | Neq { .. }
                    | Lt { .. }
                    | Le { .. }
                    | Gt { .. }
                    | Ge { .. }
                    | JLess { .. }
                    | JLessN { .. }
                    | JLeN { .. }
                    | Add { .. }
                    | AddN { .. }
                    | Sub { .. }
                    | SubN { .. }
                    | Mul { .. }
                    | MulN { .. }
                    | Div { .. }
                    | DivN { .. }
                    | Neg { .. }
                    | Mod { .. }
                    | AddI8N { .. }
                    | IncDec { .. }
                    | BitAnd { .. }
                    | BitOr { .. }
                    | BitXor { .. }
                    | BitNot { .. }
                    | Shl { .. }
                    | Shr { .. }
                    | UShr { .. }
                    | BitAndI8N { .. }
                    | BitAndU16N { .. }
                    | ShlI8 { .. }
                    | ShrI8 { .. }
                    | UShrI8 { .. }
                    | CallBuiltin { bid: 550, argc: 2, .. }
            )
        )
        || (!is_obj && matches!(consumer, Some(GetByVal { key, .. }) if key == dst));

    if is_obj || is_num {
        // `aot_fl_pic_probe_sv` returns `SV_EMPTY` (`STAG_IMMEDIATE`) on miss, which the tag
        // guard below rejects into `FL_BAIL()` without a separate sentinel branch.
        let _ = writeln!(
            out,
            "    {{ const PicEntry *_fe = ics[{ic}u].entries;\n\
      uint32_t _sv;\n\
      if (__builtin_expect(_fe->shape_id == _fsh_{c} && (_fe->kind_epoch & 0xffu) == PIC_OWN_INLINE && _fe->slot < _fic_{c}, 1)) {{\n\
          memcpy(&_sv, _fo_{c} + OFF_OBJ_SLOTS + (size_t)_fe->slot * 4u, 4);\n\
      }} else {{ _sv = aot_fl_pic_probe_sv(vm, cage, _fe, _fo_{c}, _fsh_{c}, _fic_{c}); }}"
        );
        if is_obj {
            let _ = writeln!(
                out,
                "      if (__builtin_expect((_sv & STAG_MASK) != STAG_OBJECT, 0)) FL_BAIL();"
            );
            let _ = writeln!(out, "      r{dst} = PTAG_OBJECT | (uint64_t)_sv;");
        } else {
            let _ = writeln!(
                out,
                "      if (__builtin_expect((_sv & STAG_MASK) == STAG_SMI, 1)) r{dst} = f64_to_u64((double)((int32_t)_sv >> 3));"
            );
            let _ = writeln!(
                out,
                "      else if ((_sv & STAG_MASK) == STAG_BOXED_DOUBLE) {{ double _d; memcpy(&_d, cage + (_sv & ~STAG_MASK) + OFF_BD_VALUE, 8); r{dst} = f64_to_u64(_d); }}"
            );
            let _ = writeln!(out, "      else FL_BAIL();");
        }
        out.push_str("    }\n");
    } else {
        // Generic consumers use 4 direct inline `PIC_OWN_INLINE` arms with `unpack_sv` plus an
        // inline fallback loop (never outlining secondary probes to a `noinline` helper or merging
        // into an unrolled probe, which causes extra callee-saved spills on monomorphic generic
        // leaves or call overhead on polymorphic ones).
        let _ = writeln!(out, "    {{ const Pic4 *_pic = &ics[{ic}u];");
        let _ = writeln!(out, "      if (__builtin_expect(_pic->entries[0].shape_id == _fsh_{c} && (_pic->entries[0].kind_epoch & 0xffu) == PIC_OWN_INLINE && _pic->entries[0].slot < _fic_{c}, 1)) {{");
        let _ = writeln!(out, "          uint32_t _sv; memcpy(&_sv, _fo_{c} + OFF_OBJ_SLOTS + (size_t)_pic->entries[0].slot * 4u, 4); r{dst} = unpack_sv(cage, _sv);");
        let _ = writeln!(out, "      }} else if (_pic->entries[1].shape_id == _fsh_{c} && (_pic->entries[1].kind_epoch & 0xffu) == PIC_OWN_INLINE && _pic->entries[1].slot < _fic_{c}) {{");
        let _ = writeln!(out, "          uint32_t _sv; memcpy(&_sv, _fo_{c} + OFF_OBJ_SLOTS + (size_t)_pic->entries[1].slot * 4u, 4); r{dst} = unpack_sv(cage, _sv);");
        let _ = writeln!(out, "      }} else if (_pic->entries[2].shape_id == _fsh_{c} && (_pic->entries[2].kind_epoch & 0xffu) == PIC_OWN_INLINE && _pic->entries[2].slot < _fic_{c}) {{");
        let _ = writeln!(out, "          uint32_t _sv; memcpy(&_sv, _fo_{c} + OFF_OBJ_SLOTS + (size_t)_pic->entries[2].slot * 4u, 4); r{dst} = unpack_sv(cage, _sv);");
        let _ = writeln!(out, "      }} else if (_pic->entries[3].shape_id == _fsh_{c} && (_pic->entries[3].kind_epoch & 0xffu) == PIC_OWN_INLINE && _pic->entries[3].slot < _fic_{c}) {{");
        let _ = writeln!(out, "          uint32_t _sv; memcpy(&_sv, _fo_{c} + OFF_OBJ_SLOTS + (size_t)_pic->entries[3].slot * 4u, 4); r{dst} = unpack_sv(cage, _sv);");
        let _ = writeln!(out, "      }} else {{");
        let _ = writeln!(out, "          int _hit = 0;");
        let _ = writeln!(out, "          for (int _k = 0; _k < 4; _k++) {{");
        let _ = writeln!(out, "              if (_pic->entries[_k].shape_id == _fsh_{c}) {{");
        let _ = writeln!(out, "                  uint32_t _ke = _pic->entries[_k].kind_epoch, _kd = _ke & 0xffu;");
        let _ = writeln!(out, "                  if (_kd == PIC_OWN_INLINE || _kd == PIC_OWN_OVERFLOW) {{");
        let _ = writeln!(out, "                      uint32_t _rsl = (_kd == PIC_OWN_INLINE) ? _pic->entries[_k].slot : (_pic->entries[_k].aux_u32 + _pic->entries[_k].slot);");
        let _ = writeln!(out, "                      uint64_t _ov_val; if (inline_read_own_slot(cage, _fo_{c}, _fic_{c}, _rsl, &_ov_val)) {{ r{dst} = _ov_val; _hit = 1; }}");
        let _ = writeln!(out, "                  }} else if (_kd == PIC_PROTO_INLINE && (_ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {{");
        let _ = writeln!(out, "                      uint32_t _sv; memcpy(&_sv, cage + _pic->entries[_k].aux_u32 + OFF_OBJ_SLOTS + (size_t)_pic->entries[_k].slot * 4u, 4); r{dst} = unpack_sv(cage, _sv); _hit = 1;");
        let _ = writeln!(out, "                  }} else if (_kd == PIC_ABSENT && (_ke >> 8) == (vm->proto_epoch & 0x00ffffffu)) {{");
        let _ = writeln!(out, "                      r{dst} = ETAG_UNDEFINED; _hit = 1;");
        let _ = writeln!(out, "                  }}");
        let _ = writeln!(out, "                  break;");
        let _ = writeln!(out, "              }}");
        let _ = writeln!(out, "          }}");
        let _ = writeln!(out, "          if (!_hit) FL_BAIL();");
        let _ = writeln!(out, "      }} }}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analyze::analyze_function;
    use ibex_bc::verify_module_header;
    use ibex_compile::{CompileOptions, compile_source};

    fn is_named_fast_ctor(src: &str, name: &str) -> bool {
        let ibc = compile_source(src, &CompileOptions::default()).expect("compile");
        let view = verify_module_header(&ibc).expect("verify");
        for id in 0..view.header.num_functions {
            let meta = view.function_meta(id).unwrap();
            if view
                .string_entry(meta.name_str)
                .is_some_and(|se| !se.is_two_byte && se.raw == name.as_bytes())
            {
                let fa = analyze_function(&view, id).expect("analyze");
                return is_fast_ctor_candidate(&fa);
            }
        }
        panic!("function {name} not found");
    }

    #[test]
    fn fast_ctor_candidate_accepts_small_and_rejects_overflow_or_unsafe_mutation() {
        assert!(is_named_fast_ctor(
            "class OkCtor { constructor(a, b, c) { this.a = a; this.b = b; this.c = c; } }",
            "OkCtor"
        ));
        assert!(!is_named_fast_ctor(
            "function TooMany(v) { this.p0=v; this.p1=v; this.p2=v; this.p3=v; this.p4=v; this.p5=v; this.p6=v; this.p7=v; this.p8=v; this.p9=v; this.p10=v; this.p11=v; this.p12=v; }",
            "TooMany"
        ));
        assert!(!is_named_fast_ctor(
            "function NonFreshThenFallible(other, x) { other.k = x; this.a = other.m; }",
            "NonFreshThenFallible"
        ));
        assert!(!is_named_fast_ctor(
            "function MergeLosesFresh(other, c) { let obj = this; if (c) { obj = other; } obj.a = 1; obj.b = 2; }",
            "MergeLosesFresh"
        ));
    }
}
