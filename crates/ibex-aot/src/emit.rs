//! Complete GNU C11 code emitter for every `.ibc` opcode.
//!
//! Enforces every LLP 0004 & LLP 0005.006 Settled Decision invariant:
//! - Scalar C locals `r0..r{num_regs-1}` with liveness-filtered `fp->regs` spills & reloads at safepoints
//! - `memcpy`-only cage memory accesses (strict-aliasing & UBSan clean)
//! - Finite range checks before every `(int32_t)` cast
//! - Canonical NaN boxing via `f64_to_u64`
//! - Exact deterministic fuel accounting & OSR-to-interpreter `DISPATCH_BUDGET` exit
//! - Single-frame exception dispatch via `ibex_slow_find_handler_in_frame`
//! - Native recursion depth guard (`vm->aot_depth >= IBEX_AOT_MAX_DEPTH` -> `RangeError`)
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — GNU C11 AOT codegen
//! @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — liveness-filtered safepoint spills

use crate::analyze::{CountedLoop, DecodedOp, FuncAnalysis, RegSet, Start, TopTest};
use crate::dataview_opt::{
    DataViewOptPlan, emit_dv_decls, emit_dv_entry_reset, emit_dv_header_guard,
    emit_dv_hoisted_call_fast, emit_dv_invalidate, emit_dv_preheader, plan_dataview_opt,
};
use crate::emit_ic::{
    GetByIdCsePlan, emit_array_push, emit_dense_array_load, emit_get_by_id, emit_get_by_val, emit_get_global_by_id,
    emit_put_by_id, emit_put_by_val, emit_put_global_by_id, plan_get_by_id_cse,
};
use crate::loop_opt::{canonical_f64_bits, emit_counted_loop_with_helpers};
use crate::num_opt::{
    CellCachePlan, CellStoreAction, GlobalLicmPlan, KnownNumPlan, emit_abs_eq, emit_glicm_decls,
    emit_glicm_entry_reset, emit_glicm_invalidate, emit_glicm_preheader, emit_jcmp, emit_jstrict,
    emit_num_binop, emit_rel_cmp, emit_strict_eq, plan_cell_cache, plan_global_licm,
    plan_known_num,
};
use crate::ta_opt::{
    TaOptPlan, emit_ta_decls, emit_ta_entry_reset, emit_ta_invalidate, emit_ta_preheader,
    plan_ta_opt,
};
use ibex_bc::ModuleView;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Threshold above which a function keeps virtual registers directly in `fp->regs`
/// (`_fr[k]`) instead of scalar C locals. Keeping the threshold at 48 ensures normal hot
/// kernels stay fully scalar-promoted while giant async/generator state machines avoid
/// safepoint spill bloat and quadratic Clang register-allocator blowups.
const SCALAR_PROMOTE_MAX_REGS: usize = 48;

/// Clear dead `fp->regs[0..nregs]` slots.
///
/// NOTE: `fp->regs[0..nregs]` is initialized to valid `Value`s (`args` + `ETAG_UNDEFINED`) on
/// frame entry, only overwritten with valid NaN-boxed `Value`s, and forwarded in-place by every
/// GC (identical to the C interpreter `dispatch.c`). No per-safepoint dead-slot zeroing is needed
/// for GC safety, avoiding hot `ool_clear_dead` overhead and AOT code bloat.
/// @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — liveness-filtered safepoint spills
pub(crate) fn emit_clear_dead(_out: &mut String, _regs_var: &str, _nregs: usize, _keep: RegSet, _prefix: &str) {}

#[path = "loop_fast.rs"]
pub(crate) mod loop_fast;

pub struct ModuleCallHints<'a> {
    pub word_calls: &'a [(u32, u16, u16)],
    pub compiled_fns: &'a BTreeSet<u32>,
    pub dispatch_leaf_set: &'a BTreeSet<u32>,
    pub dispatch_ctor_set: &'a BTreeSet<u32>,
    pub unique_fn_by_name: &'a BTreeMap<&'a [u8], u32>,
    pub unique_ctor_by_name: &'a BTreeMap<&'a [u8], u32>,
    pub upval_fn_hints: &'a BTreeMap<(u32, u8), u32>,
    pub num_leaves: &'a [(u32, u16, Option<u64>)],
    pub numeric_twins: &'a [Option<crate::direct_call::NumericTwinInfo>],
    pub selective_mode: bool,
    pub graph_roots: BTreeMap<u32, bool>,
}

pub(crate) use emit_call::infer_upval_fn_hints;

pub(crate) struct EmitCtx<'a> {
    chunks: &'a [loop_fast::Chunk],
    pub(crate) view: &'a ModuleView<'a>,
    pub(crate) fa: &'a FuncAnalysis,
    pub(crate) prefix: &'a str,
    pub(crate) fast_leaves: &'a [u32],
    pub(crate) has_dispatch_leaves: bool,
    pub(crate) hints: &'a ModuleCallHints<'a>,
    pub(crate) feedback: Option<&'a crate::pgo_feedback::PgoFeedback>,
    pub(crate) frame_backed: bool,
    pub(crate) large_unselected: bool,
    pub(crate) use_ool_helpers: bool,
    pub(crate) compact_ics: bool,
    pub(crate) compact_calls: bool,
    pub(crate) cse: GetByIdCsePlan,
    pub(crate) dv_plan: DataViewOptPlan,
    pub(crate) num_plan: KnownNumPlan,
    pub(crate) cell_cache: CellCachePlan,
    pub(crate) glicm_plan: GlobalLicmPlan,
    pub(crate) ta_plan: TaOptPlan,
    pub(crate) entry_upval_regs: Option<[Option<(u8, u32)>; 256]>,
    pub(crate) lazy: &'a crate::lazy_captures::LazyCaptures,
}

/// Use the preceding load as a code-size hint. The generated C checks the actual callee.
fn named_native_call(ctx: &EmitCtx<'_>, index: usize) -> Option<(&'static str, String)> {
    use DecodedOp::*;
    let name = |atom: u16| {
        ctx.view
            .string_entry(atom.into())
            .filter(|s| !s.is_two_byte)
            .map(|s| s.raw)
    };
    let origin = |reg| {
        for inst in ctx.fa.insts[index.saturating_sub(12)..index].iter().rev() {
            let defs = crate::analyze::op_use_def(inst.op, ctx.fa.meta.num_regs).1;
            if defs.contains(reg) {
                return Some(inst.op);
            }
            if ctx.fa.label_pcs.contains(&inst.pc) {
                break;
            }
        }
        None
    };
    let maximum = |atom, a0, a1| {
        if name(atom)? != b"max" {
            return None;
        }
        // For nonnegative IEEE doubles through positive infinity, unsigned bit
        // order is numeric order. Other values use the ordinary native call.
        Some((
            "BID_MATH_MAX",
            format!(
                "r{a0} <= UINT64_C(0x7ff0000000000000) && r{a1} <= UINT64_C(0x7ff0000000000000) && ((_nret = r{a0} > r{a1} ? r{a0} : r{a1}), 1)"
            ),
        ))
    };
    match ctx.fa.insts[index].op {
        CallProp1 { atom, a0, .. } => match name(atom)? {
            b"toFixed" => Some((
                "BID_NUMBER_TO_FIXED",
                format!("try_to_fixed_two(vm, cage, _tv, r{a0}, &_nret)"),
            )),
            b"isArray" => Some((
                "BID_ARRAY_IS_ARRAY",
                format!("inline_try_array_is_array(vm, cage, r{a0}, &_nret)"),
            )),
            _ => None,
        },
        Call1 { callee, a0, .. } => {
            let GetGlobalById { atom, .. } = origin(callee)? else {
                return None;
            };
            match name(atom)? {
                b"Number" => Some((
                    "BID_NUMBER_CTOR",
                    format!("try_short_decimal(vm, r{a0}, &_nret)"),
                )),
                b"String" => Some((
                    "BID_STRING_CTOR",
                    format!("(r{a0} & PTAG_MASK) == PTAG_STRING && ((_nret = r{a0}), 1)"),
                )),
                _ => None,
            }
        }
        CallProp2 { atom, a0, a1, .. } => maximum(atom, a0, a1),
        CallThis2 { callee, a0, a1, .. } => {
            let GetById { atom, .. } = origin(callee)? else {
                return None;
            };
            maximum(atom, a0, a1)
        }
        _ => None,
    }
}

/// Pack a call site for the `ibex_aot_compact_*` helpers (`AOT_SITE_*` in `dispatch_abi.h`).
/// `x` is the argument count, the atom for `compact_get_id_slow`, or the slot for `store_slot_slow`.
pub(crate) fn call_site(pc: usize, len: usize, dst: u8, x: usize) -> String {
    debug_assert!(u32::try_from(pc).is_ok() && len <= 0xff && x <= 0xffff);
    let site = pc as u64 | (len as u64) << 32 | u64::from(dst) << 40 | (x as u64) << 48;
    format!("UINT64_C(0x{site:x})")
}

impl EmitCtx<'_> {
    /// The code from a graph exit to the next backedge runs once. It keeps its property caches and
    /// calls out of line, where they cost the same fuel.
    pub(crate) fn after_exit(&self) -> bool {
        matches!(self.fa.start, Start::Exits(_))
    }

    pub(crate) fn ic_kind(&self, ic: u8) -> Option<crate::pgo_feedback::IcFeedbackKind> {
        if self.after_exit() {
            return Some(crate::pgo_feedback::IcFeedbackKind::Cold);
        }
        self.feedback.and_then(|fb| fb.ic_kind(self.fa.fn_id, ic))
    }

    /// Emit a liveness-filtered spill of `regs` and the fuel count for the `ibex_aot_compact_*`
    /// helpers, which publish `vm->fp` / `vm->cur_ip` themselves.
    pub(crate) fn spill_regs(&self, out: &mut String, regs: RegSet) {
        if !self.frame_backed && !regs.is_empty() {
            out.push_str("{ uint64_t *_sr = fp->regs; ");
            for r in regs.iter() {
                let _ = write!(out, "_sr[{r}] = r{r}; ");
            }
            out.push_str("} ");
        }
        out.push_str("SAVE_BUDGET();");
    }

    /// Emit a liveness-filtered spill of `regs` to `fp->regs`, clear dead slots for precise GC,
    /// and publish `vm->fp` / `vm->cur_ip` / `vm->fuel_budget_left` (so any re-entrant JS call
    /// inside a slow path — getters, setters, `valueOf`, Proxy traps — settles exact fuel).
    pub(crate) fn spill(&self, out: &mut String, regs: RegSet, pc: usize) {
        let nregs = self.fa.meta.num_regs as usize;
        if self.frame_backed || nregs == 0 {
            let _ = write!(out, "vm->fp = fp; vm->cur_ip = fm->code + {pc}u; SAVE_BUDGET();");
        } else {
            out.push_str("{ uint64_t *_sr = fp->regs; ");
            for r in regs.iter() {
                let _ = write!(out, "_sr[{r}] = r{r}; ");
            }
            let _ = write!(out, "vm->fp = fp; vm->cur_ip = fm->code + {pc}u; SAVE_BUDGET(); }}");
        }
    }

    /// Emit a liveness-filtered reload of `regs` from `fp->regs` (plus `cage` if needed).
    pub(crate) fn reload(&self, out: &mut String, regs: RegSet) {
        if self.frame_backed || regs.is_empty() {
            if self.fa.needs_cage { out.push_str("cage = vm->cage_base;"); }
        } else {
            out.push_str("{ const uint64_t *_rr = fp->regs; ");
            for r in regs.iter() { let _ = write!(out, "r{r} = _rr[{r}]; "); }
            if self.fa.needs_cage { out.push_str("cage = vm->cage_base; "); }
            out.push('}');
        }
    }

    /// Check slow-path status BEFORE reloading so `L_aot_throw` edges carry zero live scalar PHIs,
    /// and invalidate any live Same-Object `GetById` CSE slots (cold slow paths may invoke getters
    /// or moving GC).
    pub(crate) fn check_slow(&self, out: &mut String, inst_idx: usize, pc: usize, regs: RegSet) {
        self.check_status(out, "vm->status", inst_idx, pc, regs);
    }

    /// [`Self::check_slow`] for an `ibex_aot_compact_*` helper that returned its status in `_cst`.
    pub(crate) fn check_call(&self, out: &mut String, inst_idx: usize, pc: usize, regs: RegSet) {
        self.check_status(out, "_cst", inst_idx, pc, regs);
    }

    fn check_status(&self, out: &mut String, status: &str, inst_idx: usize, pc: usize, regs: RegSet) {
        let _ = write!(out, "{{ if (__builtin_expect({status} != DISPATCH_OK, 0)) AOT_EXIT({status}, {pc}u); RELOAD_BUDGET(); ");
        self.reload(out, regs);
        let mut mask = self.cse.active_slots_at[inst_idx];
        while mask != 0 {
            let _ = write!(out, " _cse_hdr_{} = 0u;", mask.trailing_zeros());
            mask &= mask - 1;
        }
        emit_dv_invalidate(out, &self.dv_plan, inst_idx);
        emit_glicm_invalidate(out, &self.glicm_plan, inst_idx);
        emit_ta_invalidate(out, &self.ta_plan, inst_idx);
        out.push_str(" }");
    }

    fn to_num(&self, out: &mut String, out_d: &str, reg: u8, inst_idx: usize, pc: usize, live: RegSet) {
        if self.num_plan.is_num(inst_idx, reg) {
            let _ = write!(out, "{out_d} = u64_to_f64(r{reg});");
            return;
        }
        let _ = write!(out, "if (__builtin_expect(!inline_prim_to_f64(r{reg}, &{out_d}), 0)) {{ uint64_t _tnv = r{reg}; ");
        self.spill(out, live, pc);
        let _ = write!(out, " {out_d} = ibex_slow_to_number(vm, _tnv); ");
        self.check_slow(out, inst_idx, pc, live);
        out.push_str(" }");
    }

    /// Store `val` into the SmallValue slot `slot_off` bytes into the heap cell held in `cell`.
    #[allow(clippy::too_many_arguments)]
    fn store_slot(&self, out: &mut String, inst_idx: usize, pc: usize, live: RegSet, cell: u8, slot_off: usize, val: u8) {
        let _ = write!(out, "    if (__builtin_expect(!ibex_aot_store_slot(vm, cage, (uint32_t)r{cell}, {slot_off}u, r{val}), 0)) {{ ");
        self.spill_regs(out, live);
        let site = call_site(pc, 0, cell, slot_off);
        let _ = write!(out, " int32_t _cst = ibex_aot_store_slot_slow(vm, fp, {site}, r{val}); ");
        self.check_call(out, inst_idx, pc, live);
        out.push_str(" }\n");
    }

    /// Allocate into `dst` with the nursery helper `fast`, or spill and call the allocating `slow`.
    #[allow(clippy::too_many_arguments)]
    fn alloc(&self, out: &mut String, inst_idx: usize, pc: usize, live: RegSet, dst: u8, fast: &str, slow: &str) {
        let _ = write!(out, "    {{ uint64_t _r; if (__builtin_expect(!{fast}, 0)) {{ ");
        self.slow_assign(out, inst_idx, pc, live, &format!("_r = {slow};"), "");
        let _ = writeln!(out, " }} r{dst} = _r; }}");
    }

    /// Emit a slow-path call that spills `live`, executes `call_stmt`, checks status & reloads `live`,
    /// and executes `assign_stmt` (e.g. `"r0 = _r;"`).
    pub(crate) fn slow_assign(
        &self,
        out: &mut String,
        inst_idx: usize,
        pc: usize,
        live: RegSet,
        call_stmt: &str,
        assign_stmt: &str,
    ) {
        self.spill(out, live, pc);
        let _ = write!(out, " {call_stmt} ");
        self.check_slow(out, inst_idx, pc, live);
        if !assign_stmt.is_empty() {
            let _ = write!(out, " {assign_stmt}");
        }
    }

    /// Deterministic fuel backedge refill + OSR pause spilling only registers live at `target_pc`.
    /// @ref LLP 0005.004#1-zero-abi-change-vm-hooks-cratesibex-vm — cold cur_ip publication at AOT_BACKEDGE refill
    pub(crate) fn backedge(&self, out: &mut String, target_pc: usize) {
        let live_at_target = self.fa.live_in_at_pc(target_pc);
        let _ = write!(
            out,
            "if (__builtin_expect(budget == 0u || --budget == 0u, 0)) {{ vm->fp = fp; vm->cur_ip = fm->code + {target_pc}u; budget = ibex_slow_budget(vm); if (__builtin_expect(budget == 0u, 0)) {{ "
        );
        self.spill(out, live_at_target, target_pc);
        out.push_str(" vm->paused_regs = fp->regs; vm->paused_ics = fm->ics; vm->fuel_budget_left = 0u; return DISPATCH_BUDGET; }");
        let id = self.fa.fn_id;
        if self.fa.start == Start::Entry && self.hints.graph_roots.contains_key(&id) {
            let _ = write!(out, " ty_refill(&vm->funcs[{id}u]);");
        }
        out.push_str(" }");
        if self.after_exit() {
            out.push_str(" { ");
            self.spill(out, live_at_target, target_pc);
            let _ = write!(out, " return {}_loop_{id}(vm, fp, out_ret); }}", self.prefix);
        }
    }
}

/// Targets of the backedges of `fa`.
pub(crate) fn loop_headers(fa: &FuncAnalysis) -> BTreeSet<usize> {
    fa.insts.iter().filter_map(|i| i.op.jump_target().filter(|&t| t <= i.pc)).collect()
}

/// Does ordinary code replace a loop of `fa` with a faster one? A method graph has no such loops.
pub(crate) fn has_special_loop(module: &crate::PreparedModule<'_>, fa: &FuncAnalysis, prefix: &str) -> bool {
    let mut grid = String::new();
    for pc in &fa.cfg_label_pcs {
        crate::append_loop::emit(&mut grid, &mut String::new(), module, fa, fa.pc_to_idx[pc], prefix);
        crate::loop_opt_grid::emit(&mut grid, fa, fa.pc_to_idx[pc]);
        let _ = crate::interval_search::emit(&mut grid, &mut String::new(), fa, fa.pc_to_idx[pc]);
    }
    (!fa.counted_loops.is_empty() && crate::typed_emit::tagged_fill(fa).is_none())
        || !grid.is_empty()
        || !crate::loop_opt::affine::plan_affine_loops(fa).is_empty()
        || !crate::indexed_walk::plan(fa).is_empty()
        || !plan_dataview_opt(&module.view, fa, false).loops.is_empty()
        || !loop_fast::plan(module, fa, prefix).is_empty()
}

#[allow(clippy::too_many_arguments)]
pub fn emit_function(
    out: &mut String,
    view: &ModuleView<'_>,
    fa: &FuncAnalysis,
    prefix: &str,
    fast_leaves: &[u32],
    has_dispatch_leaves: bool,
    hints: &ModuleCallHints<'_>,
    feedback: Option<&crate::pgo_feedback::PgoFeedback>,
) {
    emit_function_inner(
        out, view, fa, prefix, fast_leaves, has_dispatch_leaves, hints, feedback, None,
    );
}

// Module emission can additionally specialize calls to other compiled functions.
#[allow(clippy::too_many_arguments)]
pub(super) fn emit_function_inner(
    out: &mut String,
    view: &ModuleView<'_>,
    fa: &FuncAnalysis,
    prefix: &str,
    fast_leaves: &[u32],
    has_dispatch_leaves: bool,
    hints: &ModuleCallHints<'_>,
    feedback: Option<&crate::pgo_feedback::PgoFeedback>,
    module: Option<&crate::PreparedModule<'_>>,
) {
    // A copy starts from a frame that already holds the captures.
    let planned = if fa.start == Start::Entry { crate::lazy_captures::plan(fa) } else { None };
    let (fa, lazy) = planned.as_ref().map_or((fa, const { &crate::lazy_captures::LazyCaptures::new() }), |(fa, lazy)| (fa, lazy));
    let fn_id = fa.fn_id;
    let start = out.len();
    let mut helpers = crate::loop_opt::LoopHelpers { fn_id, code: String::new() };
    let nregs = fa.meta.num_regs as usize;
    let has_handlers = !fa.handlers.is_empty();
    let is_cold = fn_id == view.header.entry_func && !fa.has_loops && fa.meta.code_len > 512
        || matches!(fa.start, Start::Exits(_));
    let cold_attr = match fa.start {
        // Its only caller is the cold copy, which would otherwise absorb the loop.
        Start::Headers(_) => "__attribute__((noinline)) ",
        _ if is_cold => "__attribute__((cold)) ",
        _ => "",
    };
    let _ = writeln!(
        out,
        "{} {{",
        match fa.start {
            Start::Entry => format!("static inline __attribute__((always_inline)) int32_t {prefix}_fn_{fn_id}_body(VmState *vm, CallFrame *fp, uint64_t *out_ret, UNUSED uint64_t a0, UNUSED uint64_t a1, UNUSED uint64_t a2, UNUSED uint64_t a3)").replace("UNUSED", "__attribute__((unused))"),
            Start::Exits(_) => format!("IBEX_AOT_FN_LINK {cold_attr}int32_t {prefix}_resume_{fn_id}(VmState *vm, CallFrame *fp, uint64_t *out_ret)"),
            Start::Headers(_) => format!("IBEX_AOT_FN_LINK {cold_attr}int32_t {prefix}_loop_{fn_id}(VmState *vm, CallFrame *fp, uint64_t *out_ret)"),
        }
    );
    if fa.start == Start::Entry && let Some(&sample_calls) = hints.graph_roots.get(&fn_id) {
        if sample_calls {
            let _ = writeln!(out, "    ty_call(&vm->funcs[{fn_id}u]);");
        }
        // @ref LLP 0024#11-typed-tier-2026-12-12 — nothing in the loops themselves looks for the graph
        let _ = writeln!(out, "    if (__builtin_expect(TY_HOT(vm->funcs[{fn_id}u]), 0)) {{ int32_t _ty = {prefix}_ty_root_{fn_id}(vm, fp, out_ret); if (_ty != INT32_MIN) return _ty; }}");
    }
    let large_frame = frame_backed(view, fa);
    // With registers in the frame, each of the many starts of this copy needs no reloads or PHIs.
    let frame_backed = large_frame || matches!(fa.start, Start::Exits(_));
    let pgo_hot = feedback.is_some_and(|fb| {
        fb.ic_kinds
            .range((fn_id, 0)..=(fn_id, u8::MAX))
            .any(|(_, &kind)| kind != crate::pgo_feedback::IcFeedbackKind::Cold)
    });
    let large_unselected = !hints.selective_mode && !pgo_hot && view.header.num_functions > 96;
    let use_ool_helpers = (large_unselected && fa.meta.code_len > 128)
        || (!fa.has_loops && (large_frame || fa.meta.code_len > 4096))
        || fa.meta.code_len > 8192;
    if use_ool_helpers {
        let _ = writeln!(out, "#define inline_truthy {prefix}_ool_truthy");
    }
    if frame_backed {
        let _ = writeln!(out, "    uint64_t * const _fr = fp->regs;");
        for r in 0..nregs {
            let _ = writeln!(out, "#define r{r} (_fr[{r}])");
        }
    } else {
        // Declare scalar locals: load entry-live registers from fp->regs and initialize
        // dead-on-entry slots to ETAG_UNDEFINED so no uninitialized local can exist.
        let entry_live = fa.live_in.first().copied().unwrap_or(RegSet::EMPTY);
        if entry_live.iter().any(|r| r >= 4 || fa.start != Start::Entry) {
            let _ = writeln!(out, "    uint64_t *_init_r = fp->regs;");
        }
        for r in 0..nregs {
            if entry_live.contains(r as u8) && r < 4 && fa.start == Start::Entry {
                let _ = writeln!(out, "    uint64_t r{r} = a{r};");
            } else if entry_live.contains(r as u8) {
                let _ = writeln!(out, "    uint64_t r{r} = _init_r[{r}];");
            } else {
                let _ = writeln!(out, "    uint64_t r{r} = ETAG_UNDEFINED;");
            }
        }
    }
    if fa.needs_fm {
        let _ = writeln!(out, "    FuncExecMeta *fm = &vm->funcs[{fn_id}u];");
    }
    if fa.needs_ics {
        let _ = writeln!(out, "    Pic4 *ics = fm->ics;");
    }
    if fa.needs_cage {
        let _ = writeln!(out, "    uint8_t *cage = vm->cage_base;");
    }
    if fa.needs_budget {
        let _ = writeln!(out, "    uint32_t budget = vm->fuel_budget_left;");
    }
    if has_handlers {
        let _ = writeln!(out, "    uint32_t throw_pc = 0u; int32_t _xst = DISPATCH_OK;");
    }

    // Function-local SAVE_BUDGET / RELOAD_BUDGET / AOT_THROW_AT macros (spills/reloads are liveness-filtered).
    if fa.needs_budget {
        let _ = writeln!(out, "#define SAVE_BUDGET() do {{ vm->fuel_budget_left = budget; }} while (0)");
        let _ = writeln!(out, "#define RELOAD_BUDGET() do {{ budget = vm->fuel_budget_left; }} while (0)");
    } else {
        let _ = writeln!(out, "#define SAVE_BUDGET() do {{}} while (0)");
        let _ = writeln!(out, "#define RELOAD_BUDGET() do {{}} while (0)");
    }
    if has_handlers {
        let _ = writeln!(out, "#define AOT_THROW_AT(pc_u32) do {{ throw_pc = (pc_u32); goto L_aot_throw; }} while (0)");
        let _ = writeln!(out, "#define AOT_EXIT(st, pc_u32) do {{ _xst = (st); throw_pc = (pc_u32); goto L_aot_exit; }} while (0)");
    } else {
        let _ = writeln!(out, "#define AOT_EXIT(st, pc_u32) return (st)");
        let _ = writeln!(out, "#define AOT_THROW_AT(pc_u32) do {{ (void)(pc_u32); SAVE_BUDGET(); return DISPATCH_THROW; }} while (0)");
    }

    let compact_ics = fa.label_pcs.len() > 24
        || fa.meta.code_len > 2048
        || (large_unselected && fa.meta.code_len > 128);
    let call_count = fa
        .insts
        .iter()
        .filter(|i| {
            matches!(
                i.op,
                DecodedOp::Call { .. }
                    | DecodedOp::Call0 { .. }
                    | DecodedOp::Call1 { .. }
                    | DecodedOp::Call2 { .. }
                    | DecodedOp::Call3 { .. }
                    | DecodedOp::CallThis0 { .. }
                    | DecodedOp::CallThis1 { .. }
                    | DecodedOp::CallThis2 { .. }
                    | DecodedOp::CallProp0 { .. }
                    | DecodedOp::CallProp1 { .. }
                    | DecodedOp::CallProp2 { .. }
            )
        })
        .count();
    let compact_calls = compact_ics
        || call_count >= 10
        || fa.meta.code_len > 1536
        || (large_unselected && call_count >= 1);
    let cse = plan_get_by_id_cse(fa, compact_ics, use_ool_helpers || matches!(fa.start, Start::Exits(_)), feedback);
    for s in 0..cse.num_slots {
        let _ = writeln!(
            out,
            "    uint8_t *_cse_o_{s} = NULL; uint64_t _cse_hdr_{s} = 0u;"
        );
    }
    let dv_plan = plan_dataview_opt(view, fa, compact_ics);
    emit_dv_decls(out, &dv_plan);
    let mut num_plan = plan_known_num(fa);
    let cell_cache = plan_cell_cache(fa, &mut num_plan, frame_backed);
    for &c in &cell_cache.cached_cells {
        let _ = writeln!(out, "    uint64_t _uv_c{c} = ETAG_UNDEFINED;");
    }
    let glicm_plan = plan_global_licm(fa, use_ool_helpers);
    emit_glicm_decls(out, &glicm_plan);
    let ta_plan = plan_ta_opt(fa);
    emit_ta_decls(out, &ta_plan);
    let indexed_walks = crate::indexed_walk::plan(fa);
    let affine_plan = crate::loop_opt::affine::plan_affine_loops(fa);
    let affine_exits = crate::loop_opt::affine::exit_resets(&affine_plan);
    crate::loop_opt::affine::emit_decls(out, &affine_plan);

    let chunks = if frame_backed || use_ool_helpers {
        Vec::new()
    } else {
        module.map_or_else(Vec::new, |module| loop_fast::plan(module, fa, prefix))
    };
    let ctx = EmitCtx {
        chunks: &chunks,
        view,
        fa,
        prefix,
        fast_leaves,
        has_dispatch_leaves,
        hints,
        feedback,
        frame_backed,
        large_unselected,
        use_ool_helpers,
        compact_ics,
        compact_calls,
        cse,
        dv_plan,
        num_plan,
        cell_cache,
        glicm_plan,
        ta_plan,
        entry_upval_regs: emit_call::compute_entry_upval_regs(fa),
        lazy,
    };

    let starts = match &fa.start {
        Start::Entry => &BTreeSet::new(),
        Start::Exits(pcs) | Start::Headers(pcs) => pcs,
    };
    if fa.start != Start::Entry {
        let _ = writeln!(out, "    switch (vm->cur_ip - vm->funcs[{fn_id}u].code) {{");
        for &pc in starts {
            let _ = write!(out, "        case {pc}: ");
            let live = fa.live_in_at_pc(pc);
            ctx.reload(out, live);
            if !ctx.frame_backed {
                // What the loop would know from the code before it.
                for reg in live.iter().filter(|&reg| ctx.num_plan.is_num(fa.pc_to_idx[&pc], reg)) {
                    let _ = write!(out, " if (r{reg} >= FIRST_TAG_BITS) __builtin_unreachable();");
                }
            }
            let _ = writeln!(out, " goto start_{pc};");
        }
        out.push_str("        default: __builtin_unreachable();\n    }\n");
    }
    if fa.start == Start::Entry && let Some(Some(twin)) = hints.numeric_twins.get(fn_id as usize) {
        crate::direct_call::emit_numeric_twin_entry(out, twin, prefix);
    }

    crate::recursive_literal::emit(out, view, fa);
    // A straight-line scalar function has no labels, handlers or loop preheaders
    // that could enter or depend on the middle of the fallback block.
    let mut runs_left = if !frame_backed && !compact_calls && !use_ool_helpers
        && !has_handlers && fa.label_pcs.is_empty() && !fa.has_loops && starts.is_empty()
        && fa.meta.flags & (ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR) == 0
    {
        2
    } else {
        0
    };
    // Collection views wait for the first ordinary action (0), then get
    // one attempt (1) or stay disabled (2). Other loops get two tries
    // to warm their caches before giving up for this activation.
    for chunk in &chunks {
        if chunk.action.is_some() {
            let _ = writeln!(out, "    unsigned _view_{} = 0u;", chunk.pc);
        } else {
            let _ = writeln!(out, "    unsigned _tries_{} = 2u;", chunk.pc);
        }
    }
    let misses: BTreeSet<_> = chunks.iter().flat_map(|c| c.misses.iter().copied()).collect();
    let mut next_chunk = chunks.iter().peekable();
    let _ = crate::recursive_entry::shared_instance(out, &ctx);
    let mut run_end = 0;
    let mut literal_end = None;
    for (inst_idx, inst) in fa.insts.iter().enumerate() {
        let pc = inst.pc;
        if literal_end == Some(inst_idx) {
            let _ = writeln!(out, "literal_end_{pc}: ;");
            literal_end = None;
        }
        emit_dv_preheader(out, &ctx.dv_plan, inst_idx);
        emit_glicm_preheader(out, &ctx.glicm_plan, inst_idx);
        emit_ta_preheader(out, &ctx.ta_plan, inst_idx);
        // @ref LLP 0031.001#recognition-and-exits — a failed guard stays on the
        // generic backedge. OSR also resumes at the original cell load.
        let counted = fa.counted_loops.get(&pc);
        let captured = matches!(counted, Some(CountedLoop::TypedNumericLoop {
            top_test: Some(TopTest::Cell { .. }), ..
        }));
        let emit_loop = |out: &mut String, cl, helpers: &mut crate::loop_opt::LoopHelpers| {
            emit_counted_loop_with_helpers(out, view, &fa.insts, cl, fa.live_in[inst_idx], nregs, frame_backed, prefix, hints.num_leaves, Some(helpers));
        };
        if let Some(cl) = counted && captured {
            emit_loop(out, cl, &mut helpers);
        }
        if let Some(plan) = affine_plan.get(&inst_idx) {
            crate::loop_opt::affine::emit_preheader_reset(out, inst_idx, plan);
        }
        if fa.label_pcs.contains(&pc) {
            let _ = writeln!(out, "L_pc_{pc}: ;");
        }
        if let Some(top) = affine_exits.get(&inst_idx) {
            let _ = writeln!(out, "    _aff_miss_{top} = 0u;");
        }
        emit_dv_entry_reset(out, &ctx.dv_plan, inst_idx);
        emit_glicm_entry_reset(out, &ctx.glicm_plan, inst_idx);
        emit_ta_entry_reset(out, &ctx.ta_plan, inst_idx);
        emit_dv_header_guard(out, &ctx.dv_plan, inst_idx);
        if fa.has_loops && counted.is_none() {
            crate::record_diff::emit(out, &mut helpers.code, &ctx, inst_idx);
        }
        if fa.has_loops && counted.is_none() && fa.cfg_label_pcs.contains(&pc) {
            if let Some(module) = module {
                crate::append_loop::emit(out, &mut helpers.code, module, fa, inst_idx, prefix);
            }
            crate::loop_opt_grid::emit(out, fa, inst_idx);
            let _ = crate::interval_search::emit(out, &mut helpers.code, fa, inst_idx);
            if let Some(walk) = indexed_walks.get(&inst_idx) {
                walk.emit(out, &ctx);
            }
            crate::edit_distance::emit(out, &mut helpers.code, &ctx, inst_idx);
            crate::ascii_decode::emit(out, &mut helpers.code, &ctx, inst_idx);
            crate::nullish_walk::emit(out, &mut helpers.code, &ctx, inst_idx);
            crate::loop_opt_str::emit_ascii_prefix(out, &mut helpers.code, &ctx, inst_idx);
        }
        if let Some(plan) = affine_plan.get(&inst_idx) {
            crate::loop_opt::affine::emit_affine_loop(out, &ctx, inst_idx, plan);
        }
        if let Some(cl) = counted && !captured {
            emit_loop(out, cl, &mut helpers);
        }
        if let Some(chunk) = next_chunk.next_if(|chunk| chunk.pc == pc) {
            if chunk.action.is_some() {
                let _ = writeln!(out, "    if (__builtin_expect(_view_{pc} == 1u, 0)) {{ _view_{pc} = 2u;");
                out.push_str(&chunk.code);
                out.push_str("    }\n");
            } else {
                let _ = writeln!(out, "    if (__builtin_expect(_tries_{pc} != 0u, 0)) {{ unsigned _before = budget;");
                if !chunk.misses.is_empty() {
                    // An interior exit can skip a header producer in ordinary code.
                    for slot in 0..ctx.cse.num_slots {
                        let _ = writeln!(out, "        _cse_hdr_{slot} = 0u;");
                    }
                    // Direct exits also bypass the jump-site resets for adjacent loops.
                    for id in 0..ctx.glicm_plan.loops.len() {
                        let _ = writeln!(out, "        _glicm_ok_{id} = 0u;");
                    }
                    for id in 0..ctx.ta_plan.loops.len() {
                        let _ = writeln!(out, "        _tah_ok_{id} = 0u;");
                    }
                    for id in 0..ctx.dv_plan.loops.len() {
                        let _ = writeln!(out, "        _dvh_ok_{id} = 0u; _dvh_ret_{id} = 4u;");
                    }
                }
                let _ = writeln!(out, "        --_tries_{pc};");
                out.push_str(&chunk.code);
                let _ = writeln!(out, "        if (budget != _before) _tries_{pc} = 2u; }}");
            }
        }
        if misses.contains(&pc) {
            let _ = writeln!(out, "ordinary_{pc}: ;");
        }
        if starts.contains(&pc) {
            // Every cache above is still empty here, which its users check.
            let _ = writeln!(out, "start_{pc}: ;");
        }
        let uses_at = out.len();
        let mut uses_end = inst_idx + 1;
        if literal_end.is_none() {
            literal_end = crate::literal::emit_group(out, fa, inst_idx);
            uses_end = literal_end.unwrap_or(uses_end);
        }
        let branch = crate::literal::emit_branch(out, view, fa, inst_idx, false);
        if !branch && runs_left > 0 && inst_idx >= run_end
            && (call_count > 0 || inst_idx == 0)
            && let Some(end) = crate::num_opt::emit_numeric_run(out, &ctx, inst_idx)
        {
            run_end = end;
            uses_end = uses_end.max(end);
            runs_left -= 1;
        }
        out.insert_str(uses_at, &crate::lazy_captures::decode(lazy, &fa.insts[inst_idx..uses_end], fa.meta.num_regs));
        if branch {
            continue;
        }
        emit_inst(out, &ctx, inst_idx, pc, inst.len, &inst.op);
        if inst_idx + 1 == run_end {
            out.push_str("    }\n");
        }
    }

    // Shared local exception handler dispatcher (only emitted when function has handlers).
    // All throwing sites have already spilled `exc_out` to `fp->regs`, so `L_aot_throw`
    // reloads each handler's `live_in` from `fp->regs` rather than carrying live scalars
    // across every throwing edge into a giant SSA PHI hub.
    if has_handlers {
        let mut exc_regs = BTreeSet::new();
        let mut handler_pcs = BTreeSet::new();
        for h in &fa.handlers {
            exc_regs.insert(h.exc_reg);
            handler_pcs.insert(h.handler_pc);
        }
        // A failed runtime call already left its exact fuel count in `vm->fuel_budget_left`.
        let _ = writeln!(out, "L_aot_exit: if (_xst != DISPATCH_THROW) return _xst;");
        let _ = writeln!(out, "    RELOAD_BUDGET();");
        let _ = writeln!(out, "L_aot_throw: {{");
        let _ = writeln!(out, "    uint32_t _exc_reg = 0u;");
        let _ = writeln!(
            out,
            "    uint32_t _hpc = ibex_slow_find_handler_in_frame(vm, {fn_id}u, throw_pc, &_exc_reg);"
        );
        let _ = writeln!(out, "    if (_hpc == UINT32_MAX) {{ SAVE_BUDGET(); return DISPATCH_THROW; }}");
        let _ = writeln!(out, "    uint64_t _exc = vm->exception;");
        let _ = writeln!(out, "    switch (_hpc) {{");
        for hpc in handler_pcs {
            let h_live = fa.live_in_at_pc(hpc as usize);
            let _ = write!(out, "        case {hpc}u: ");
            ctx.reload(out, h_live);
            let _ = writeln!(out, " switch (_exc_reg) {{");
            for &r in &exc_regs {
                let _ = writeln!(out, "            case {r}u: r{r} = _exc; break;");
            }
            let _ = writeln!(out, "            default: break;");
            let _ = writeln!(out, "        }}");
            ctx.backedge(out, hpc as usize);
            let _ = writeln!(out, " goto L_pc_{hpc};");
        }
        let _ = writeln!(out, "        default: SAVE_BUDGET(); return DISPATCH_THROW;");
        let _ = writeln!(out, "    }}");
        let _ = writeln!(out, "}}");
    }

    let _ = writeln!(out, "#undef AOT_EXIT");
    let _ = writeln!(out, "#undef SAVE_BUDGET");
    let _ = writeln!(out, "#undef RELOAD_BUDGET");
    let _ = writeln!(out, "#undef AOT_THROW_AT");
    if use_ool_helpers {
        let _ = writeln!(out, "#undef inline_truthy");
    }
    if frame_backed {
        for r in 0..nregs {
            let _ = writeln!(out, "#undef r{r}");
        }
    }
    let _ = writeln!(out, "}}\n");
    if fa.start == Start::Entry {
        crate::entries::emit(out, prefix, fa, lazy, cold_attr);
    }
    if !helpers.code.is_empty() {
        out.insert_str(start, &helpers.code);
    }
}

fn emit_inst(
    out: &mut String,
    ctx: &EmitCtx<'_>,
    inst_idx: usize,
    pc: usize,
    len: usize,
    op: &DecodedOp,
) {
    let live_in = ctx.fa.live_in[inst_idx];
    let live_after = ctx.fa.live_after[inst_idx];
    match *op {
        DecodedOp::Ret(reg) => {
            let _ = writeln!(out, "    SAVE_BUDGET(); *out_ret = r{reg}; return DISPATCH_OK;");
        }
        DecodedOp::RetUndef => {
            let _ = writeln!(out, "    SAVE_BUDGET(); *out_ret = ETAG_UNDEFINED; return DISPATCH_OK;");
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
            let bits = canonical_f64_bits(ctx.view.const_f64(idx).unwrap_or(f64::NAN));
            let _ = writeln!(out, "    r{dst} = UINT64_C(0x{bits:016x});");
        }
        DecodedOp::LoadStr { dst, sid } => {
            let _ = writeln!(out, "    {{ uint32_t _sp = vm->mod_strings[{sid}u];");
            let _ = writeln!(out, "      if (__builtin_expect(_sp != 0u, 1)) {{ r{dst} = PTAG_STRING | (uint64_t)_sp; }}");
            let _ = write!(out, "      else {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint64_t _r = ibex_slow_load_str(vm, {sid}u);"), &format!("r{dst} = _r;"));
            let _ = writeln!(out, " }} }}");
        }
        DecodedOp::LoadGlobal(dst) => {
            let _ = writeln!(out, "    r{dst} = PTAG_OBJECT | (uint64_t)vm->global_obj;");
        }
        DecodedOp::LoadThis(dst) => {
            let _ = writeln!(out, "    r{dst} = fp->this_val;");
        }

        DecodedOp::Add { dst, a, b } => {
            crate::num_opt::emit_add_op(out, ctx, inst_idx, pc, dst, a, b, live_after);
        }
        DecodedOp::AddN { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 0, "_da + _db", live_after);
        }
        DecodedOp::Sub { dst, a, b } | DecodedOp::SubN { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 1, "_da - _db", live_after);
        }
        DecodedOp::Mul { dst, a, b } | DecodedOp::MulN { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 2, "_da * _db", live_after);
        }
        DecodedOp::Div { dst, a, b } | DecodedOp::DivN { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 3, "_da / _db", live_after);
        }
        DecodedOp::Mod { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 4, "aot_fmod(_da, _db)", live_after);
        }
        DecodedOp::Neg { dst, src } => {
            if ctx.num_plan.is_num(inst_idx, src) {
                let _ = writeln!(out, "    r{dst} = f64_to_u64(-u64_to_f64(r{src}));");
            } else {
                let _ = write!(out, "    if (__builtin_expect(r{src} < FIRST_TAG_BITS, 1)) {{ r{dst} = f64_to_u64(-u64_to_f64(r{src})); }} else {{ uint64_t _ua = r{src}; ");
                ctx.slow_assign(out, inst_idx, pc, live_after, "uint64_t _r = ibex_slow_num_unop(vm, 0u, _ua);", &format!("r{dst} = _r;"));
                let _ = writeln!(out, " }}");
            }
        }
        DecodedOp::BitAnd { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 5, "(double)(js_to_i32(_da) & js_to_i32(_db))", live_after);
        }
        DecodedOp::BitOr { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 6, "(double)(js_to_i32(_da) | js_to_i32(_db))", live_after);
        }
        DecodedOp::BitXor { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 7, "(double)(js_to_i32(_da) ^ js_to_i32(_db))", live_after);
        }
        DecodedOp::BitNot { dst, src } => {
            if ctx.num_plan.is_num(inst_idx, src) {
                let _ = writeln!(out, "    r{dst} = f64_to_u64((double)(~js_to_i32(u64_to_f64(r{src}))));");
            } else {
                let _ = write!(out, "    if (__builtin_expect(r{src} < FIRST_TAG_BITS, 1)) {{ r{dst} = f64_to_u64((double)(~js_to_i32(u64_to_f64(r{src})))); }} else {{ uint64_t _ua = r{src}; ");
                ctx.slow_assign(out, inst_idx, pc, live_after, "uint64_t _r = ibex_slow_num_unop(vm, 1u, _ua);", &format!("r{dst} = _r;"));
                let _ = writeln!(out, " }}");
            }
        }
        DecodedOp::Shl { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 8, "(double)(int32_t)((uint32_t)js_to_i32(_da) << ((uint32_t)js_to_i32(_db) & 31u))", live_after);
        }
        DecodedOp::Shr { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 9, "(double)(js_to_i32(_da) >> ((uint32_t)js_to_i32(_db) & 31u))", live_after);
        }
        DecodedOp::UShr { dst, a, b } => {
            emit_num_binop(out, ctx, inst_idx, pc, dst, a, b, 10, "(double)(((uint32_t)js_to_i32(_da)) >> ((uint32_t)js_to_i32(_db) & 31u))", live_after);
        }
        DecodedOp::Not { dst, src } => {
            let _ = writeln!(out, "    r{dst} = inline_truthy(vm, cage, r{src}) ? ETAG_FALSE : ETAG_TRUE;");
        }
        DecodedOp::TypeOf { dst, src } => {
            let _ = writeln!(out, "    r{dst} = inline_typeof_val(vm, cage, r{src});");
        }
        DecodedOp::AddI8N { dst, src, imm } => {
            let _ = write!(out, "    {{ double _da; ");
            ctx.to_num(out, "_da", src, inst_idx, pc, live_after);
            let _ = writeln!(out, " r{dst} = f64_to_u64(_da + (double)({imm})); }}");
        }
        DecodedOp::IncDec { dst, old, delta } => {
            if delta == 0 {
                if ctx.num_plan.is_num(inst_idx, old) {
                    if dst != old {
                        let _ = writeln!(out, "    r{dst} = r{old};");
                    }
                } else {
                    let _ = writeln!(out, "    if (__builtin_expect(r{old} < FIRST_TAG_BITS, 1)) {{ r{dst} = r{old}; }} else {{ double _da;");
                    let _ = writeln!(out, "        if (inline_prim_to_f64(r{old}, &_da)) {{ r{dst} = f64_to_u64(_da); }} else {{ uint64_t _os = r{old}; ");
                    ctx.slow_assign(out, inst_idx, pc, live_after, "uint64_t _r = ibex_slow_inc_dec(vm, _os, 0);", &format!("r{dst} = _r;"));
                    let _ = writeln!(out, " }} }}");
                }
            } else if ctx.num_plan.is_num(inst_idx, old) {
                let _ = writeln!(out, "    r{dst} = f64_to_u64(u64_to_f64(r{old}) + (double)({delta}));");
            } else {
                let _ = writeln!(out, "    if (__builtin_expect(r{old} < FIRST_TAG_BITS, 1)) {{ r{dst} = f64_to_u64(u64_to_f64(r{old}) + (double)({delta})); }} else {{ double _da;");
                let _ = writeln!(out, "        if (inline_prim_to_f64(r{old}, &_da)) {{ r{dst} = f64_to_u64(_da + (double)({delta})); }} else {{ uint64_t _os = r{old}; ");
                ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint64_t _r = ibex_slow_inc_dec(vm, _os, {delta});"), &format!("r{dst} = _r;"));
                let _ = writeln!(out, " }} }}");
            }
        }
        DecodedOp::BitAndI8N { dst, src, imm } => {
            let _ = write!(out, "    {{ double _da; "); ctx.to_num(out, "_da", src, inst_idx, pc, live_after);
            let _ = writeln!(out, " r{dst} = f64_to_u64((double)(js_to_i32(_da) & (int32_t)({imm}))); }}");
        }
        DecodedOp::BitAndU16N { dst, src, imm } => {
            let _ = write!(out, "    {{ double _da; "); ctx.to_num(out, "_da", src, inst_idx, pc, live_after);
            let _ = writeln!(out, " r{dst} = f64_to_u64((double)(js_to_i32(_da) & (int32_t)({imm}u))); }}");
        }
        DecodedOp::ShlI8 { dst, src, imm } => {
            let _ = write!(out, "    {{ double _da; "); ctx.to_num(out, "_da", src, inst_idx, pc, live_after);
            let _ = writeln!(out, " r{dst} = f64_to_u64((double)(int32_t)((uint32_t)js_to_i32(_da) << {}u)); }}", imm & 31);
        }
        DecodedOp::ShrI8 { dst, src, imm } => {
            let _ = write!(out, "    {{ double _da; "); ctx.to_num(out, "_da", src, inst_idx, pc, live_after);
            let _ = writeln!(out, " r{dst} = f64_to_u64((double)(js_to_i32(_da) >> {}u)); }}", imm & 31);
        }
        DecodedOp::UShrI8 { dst, src, imm } => {
            let _ = write!(out, "    {{ double _da; "); ctx.to_num(out, "_da", src, inst_idx, pc, live_after);
            let _ = writeln!(out, " r{dst} = f64_to_u64((double)(((uint32_t)js_to_i32(_da)) >> {}u)); }}", imm & 31);
        }

        DecodedOp::Eq { dst, a, b } => emit_abs_eq(out, ctx, inst_idx, pc, dst, a, b, false, live_after),
        DecodedOp::Neq { dst, a, b } => emit_abs_eq(out, ctx, inst_idx, pc, dst, a, b, true, live_after),
        DecodedOp::StrictEq { dst, a, b } => emit_strict_eq(out, ctx, inst_idx, pc, dst, a, b, false, live_after),
        DecodedOp::StrictNeq { dst, a, b } => emit_strict_eq(out, ctx, inst_idx, pc, dst, a, b, true, live_after),
        DecodedOp::Lt { dst, a, b } => emit_rel_cmp(out, ctx, inst_idx, pc, dst, a, b, "<", "ibex_slow_lt", live_after),
        DecodedOp::Le { dst, a, b } => emit_rel_cmp(out, ctx, inst_idx, pc, dst, a, b, "<=", "ibex_slow_le", live_after),
        DecodedOp::Gt { dst, a, b } => emit_rel_cmp(out, ctx, inst_idx, pc, dst, a, b, ">", "ibex_slow_gt", live_after),
        DecodedOp::Ge { dst, a, b } => emit_rel_cmp(out, ctx, inst_idx, pc, dst, a, b, ">=", "ibex_slow_ge", live_after),

        DecodedOp::Jmp { target } | DecodedOp::Jmp32 { target } => {
            if target <= pc {
                out.push_str("    ");
                ctx.backedge(out, target);
                out.push('\n');
            }
            let _ = writeln!(out, "    goto L_pc_{target};");
        }
        DecodedOp::JTrue { cond, target } => {
            let _ = writeln!(out, "    if (inline_truthy(vm, cage, r{cond})) {{");
            if target <= pc {
                out.push_str("        ");
                ctx.backedge(out, target);
                out.push('\n');
            }
            let _ = writeln!(out, "        goto L_pc_{target};");
            let _ = writeln!(out, "    }}");
        }
        DecodedOp::JFalse { cond, target } => {
            let _ = writeln!(out, "    if (!inline_truthy(vm, cage, r{cond})) {{");
            if target <= pc {
                out.push_str("        ");
                ctx.backedge(out, target);
                out.push('\n');
            }
            let _ = writeln!(out, "        goto L_pc_{target};");
            let _ = writeln!(out, "    }}");
        }
        DecodedOp::JNullish { cond, target } => {
            let _ = writeln!(out, "    if (r{cond} == ETAG_UNDEFINED || r{cond} == ETAG_NULL) {{");
            if target <= pc {
                out.push_str("        ");
                ctx.backedge(out, target);
                out.push('\n');
            }
            let _ = writeln!(out, "        goto L_pc_{target};");
            let _ = writeln!(out, "    }}");
        }
        DecodedOp::JNotNullish { cond, target } => {
            let _ = writeln!(out, "    if (r{cond} != ETAG_UNDEFINED && r{cond} != ETAG_NULL) {{");
            if target <= pc {
                out.push_str("        ");
                ctx.backedge(out, target);
                out.push('\n');
            }
            let _ = writeln!(out, "        goto L_pc_{target};");
            let _ = writeln!(out, "    }}");
        }
        DecodedOp::JTypeOf { src, tag, target } => {
            let _ = writeln!(out, "    if (inline_typeof_matches(vm, cage, r{src}, {tag}u)) {{");
            if target <= pc {
                out.push_str("        ");
                ctx.backedge(out, target);
                out.push('\n');
            }
            let _ = writeln!(out, "        goto L_pc_{target};");
            let _ = writeln!(out, "    }}");
        }
        DecodedOp::JLess { a, b, target } | DecodedOp::JLessN { a, b, target } => {
            emit_jcmp(out, ctx, inst_idx, pc, a, b, target, "<", "ibex_slow_lt", live_after);
        }
        DecodedOp::JLeN { a, b, target } => {
            emit_jcmp(out, ctx, inst_idx, pc, a, b, target, "<=", "ibex_slow_le", live_after);
        }
        DecodedOp::JStrictEq { a, b, target } => emit_jstrict(out, ctx, inst_idx, pc, a, b, target, false, live_after),
        DecodedOp::JStrictNeq { a, b, target } => emit_jstrict(out, ctx, inst_idx, pc, a, b, target, true, live_after),
        DecodedOp::JStrictEqI8 { a, imm, target } | DecodedOp::JStrictNeqI8 { a, imm, target } => {
            let neg = if matches!(op, DecodedOp::JStrictNeqI8 { .. }) { "!" } else { "" };
            let cond = if ctx.num_plan.is_num(inst_idx, a) {
                format!("{neg}(u64_to_f64(r{a}) == (double)({imm}))")
            } else {
                format!("{neg}(r{a} < FIRST_TAG_BITS && u64_to_f64(r{a}) == (double)({imm}))")
            };
            let _ = write!(out, "    if ({cond}) {{ ");
            if target <= pc { ctx.backedge(out, target); }
            let _ = writeln!(out, " goto L_pc_{target}; }}");
        }
        DecodedOp::IncAndJLessN { ra, rb, target } => {
            if ctx.num_plan.is_num(inst_idx, ra) && ctx.num_plan.is_num(inst_idx, rb) {
                let _ = write!(out, "    {{ double _da = u64_to_f64(r{ra}) + 1.0; r{ra} = f64_to_u64(_da); if (__builtin_expect(_da < u64_to_f64(r{rb}), 1)) {{ ");
                ctx.backedge(out, target);
                let _ = writeln!(out, " goto L_pc_{target}; }} }}");
                return;
            }
            let _ = writeln!(out, "    {{ double _da, _db;");
            let _ = writeln!(out, "      if (__builtin_expect((r{ra} < FIRST_TAG_BITS) & (r{rb} < FIRST_TAG_BITS), 1)) {{ _da = u64_to_f64(r{ra}) + 1.0; _db = u64_to_f64(r{rb}); }}");
            let _ = write!(out, "      else {{ ");
            ctx.to_num(out, "_da", ra, inst_idx, pc, live_in);
            out.push(' ');
            ctx.to_num(out, "_db", rb, inst_idx, pc, live_in);
            let _ = writeln!(out, " _da += 1.0; }}");
            let _ = writeln!(out, "      r{ra} = f64_to_u64(_da);");
            let _ = write!(out, "      if (__builtin_expect(_da < _db, 1)) {{ ");
            ctx.backedge(out, target);
            let _ = writeln!(out, " goto L_pc_{target}; }} }}");
        }

        DecodedOp::NewObject { dst, cap } => {
            let c = cap.max(4);
            ctx.alloc(out, inst_idx, pc, live_after, dst, &format!("ibex_aot_try_new_object(vm, cage, {c}u, &_r)"), &format!("ibex_slow_new_object(vm, {c}u)"));
        }
        DecodedOp::NewObjectWithBuffer { dst, tid } => {
            ctx.alloc(out, inst_idx, pc, live_after, dst, &format!("ibex_aot_try_new_object_buf(vm, cage, {tid}u, &_r)"), &format!("ibex_slow_new_object_buf(vm, {tid}u)"));
        }
        DecodedOp::GetById { dst, obj, atom, ic } => {
            if let Some(site) = ctx.dv_plan.get_sites[inst_idx] {
                let id = site.loop_id;
                let ms = site.method_slot;
                let _ = writeln!(out, "    if (__builtin_expect(_dvh_ok_{id} != 0u, 1)) {{ r{dst} = _dvh_cal_{id}_{ms}; }} else {{");
                emit_get_by_id(out, ctx, inst_idx, pc, len, dst, obj, atom, ic, live_after);
                let _ = writeln!(out, "    }}");
            } else {
                emit_get_by_id(out, ctx, inst_idx, pc, len, dst, obj, atom, ic, live_after);
            }
        }
        DecodedOp::PutById { obj, val, atom, ic } => {
            emit_put_by_id(out, ctx, inst_idx, pc, obj, val, atom, ic, live_after);
            emit_glicm_invalidate(out, &ctx.glicm_plan, inst_idx);
        }
        DecodedOp::GetGlobalById { dst, atom, ic } => emit_get_global_by_id(out, ctx, inst_idx, pc, dst, atom, ic, live_after),
        DecodedOp::PutGlobalById { val, atom, ic } => {
            emit_put_global_by_id(out, ctx, inst_idx, pc, val, atom, ic, live_after);
            emit_glicm_invalidate(out, &ctx.glicm_plan, inst_idx);
        }
        DecodedOp::GetByVal { dst, obj, key } => emit_get_by_val(out, ctx, inst_idx, pc, dst, obj, key, live_after),
        DecodedOp::PutByVal { obj, key, val } => {
            emit_put_by_val(out, ctx, inst_idx, pc, obj, key, val, live_after);
            emit_glicm_invalidate(out, &ctx.glicm_plan, inst_idx);
        }
        DecodedOp::GetByIdx { dst, obj, idx } => {
            let _ = writeln!(out, "    {{ uint64_t _cr = ETAG_UNDEFINED; uint32_t _idx = {idx}u; int _gbv_hit = 0;");
            let _ = writeln!(out, "      if (__builtin_expect((r{obj} & PTAG_MASK) == PTAG_OBJECT, 1)) {{ const uint8_t *_o = cage + (uint32_t)r{obj}; uint64_t _oh; memcpy(&_oh, _o, 8);");
            emit_dense_array_load(out);
            let _ = write!(out, "      }}\n      if (__builtin_expect(!_gbv_hit, 0)) {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("_cr = ibex_slow_get_by_val(vm, r{obj}, f64_to_u64({idx}.0));"), "");
            let _ = writeln!(out, " }} r{dst} = _cr; }}");
        }
        DecodedOp::PutByIdx { obj, val, idx } => {
            let key = format!("UINT64_C(0x{:x})", f64::from(idx).to_bits());
            let _ = write!(out, "    if (__builtin_expect(!ibex_aot_compact_put_by_val(vm, cage, r{obj}, {key}, r{val}), 0)) {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("(void)ibex_slow_put_by_val(vm, r{obj}, {key}, r{val});"), "");
            let _ = writeln!(out, " }}");
            emit_glicm_invalidate(out, &ctx.glicm_plan, inst_idx);
        }
        DecodedOp::NewArray { dst, cap } => {
            let c = (cap as u32).max(4);
            let slow = format!("ibex_slow_new_array(vm, {c}u)");
            if c <= 64 {
                ctx.alloc(out, inst_idx, pc, live_after, dst, &format!("ibex_aot_try_new_array(vm, cage, {c}u, &_r)"), &slow);
            } else {
                let _ = write!(out, "    {{ ");
                ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint64_t _r = {slow};"), &format!("r{dst} = _r;"));
                let _ = writeln!(out, " }}");
            }
        }
        DecodedOp::NewArrayWithBuffer { dst, tid } => {
            ctx.alloc(out, inst_idx, pc, live_after, dst, &format!("ibex_aot_try_new_array_buf(vm, cage, {tid}u, &_r)"), &format!("ibex_slow_new_array_buf(vm, {tid}u)"));
        }
        DecodedOp::ArrayPush { arr, val } => emit_array_push(out, ctx, inst_idx, pc, arr, val, live_after),
        DecodedOp::GetLength { dst, obj } => {
            let _ = writeln!(out, "    {{ const uint8_t *_lo = cage + (uint32_t)r{obj};");
            let _ = writeln!(out, "      if ((r{obj} & PTAG_MASK) == PTAG_STRING || ((r{obj} & PTAG_MASK) == PTAG_OBJECT && _lo[0] == CELL_ARRAY)) {{ uint32_t _l; memcpy(&_l, _lo + 4, 4); r{dst} = f64_to_u64((double)_l); }}");
            let _ = write!(out, "      else {{ uint64_t _lv; if (__builtin_expect(!ibex_aot_get_length(vm, cage, r{obj}, &_lv), 0)) {{ ");
            // @ref LLP 0032.003#2.1 — resolve and enter a custom length getter as a resumable JS call.
            let site = call_site(pc, len, dst, 0);
            ctx.spill(out, live_in, pc);
            let _ = write!(out, " uint64_t _getter = 0; _lv = ibex_slow_get_length_dispatch(vm, r{obj}, &_getter); int32_t _cst = vm->status; ");
            let _ = write!(out, "if (_getter && _cst == DISPATCH_OK) _cst = ibex_aot_compact_call_noleaf(vm, fp, _getter, _lv, NULL, {site}, &_lv); ");
            ctx.check_call(out, inst_idx, pc, live_after);
            let _ = writeln!(out, " }} r{dst} = _lv; }} }}");
        }
        DecodedOp::PutOwnBySlot { obj, slot, val } => {
            let _ = writeln!(out, "    {{ int _done = 0;");
            let _ = writeln!(out, "      if (__builtin_expect((r{obj} & PTAG_MASK) == PTAG_OBJECT, 1)) {{ uint32_t _m; memcpy(&_m, cage + (uint32_t)r{obj}, 4);");
            let _ = writeln!(out, "          if (__builtin_expect((_m & (0xffu | FLAG_FROZEN | FLAG_IMMUTABLE_PROTO)) == CELL_OBJECT && {slot}u < (_m >> 16), 1)) _done = ibex_aot_store_slot(vm, cage, (uint32_t)r{obj}, {}u, r{val}); }}", 16 + usize::from(slot) * 4);
            let _ = write!(out, "      if (__builtin_expect(!_done, 0)) {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("(void)ibex_slow_put_own_slot(vm, r{obj}, {slot}u, r{val});"), "");
            let _ = writeln!(out, " }} }}");
        }
        DecodedOp::NewObjectWithProto { dst, proto, cap } => {
            let _ = write!(out, "    {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint64_t _r = ibex_slow_new_object_proto(vm, r{proto}, {cap}u);"), &format!("r{dst} = _r;"));
            let _ = writeln!(out, " }}");
        }
        DecodedOp::DeleteById { dst, obj, atom } => {
            let _ = write!(out, "    {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint32_t _r = ibex_slow_delete_by_id(vm, r{obj}, {atom}u);"), &format!("r{dst} = ETAG_BOOL | _r;"));
            let _ = writeln!(out, " }}");
        }
        DecodedOp::DeleteByVal { dst, obj, key } => {
            let _ = write!(out, "    {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint32_t _r = ibex_slow_delete_by_val(vm, r{obj}, r{key});"), &format!("r{dst} = ETAG_BOOL | _r;"));
            let _ = writeln!(out, " }}");
        }

        DecodedOp::NewClosure { dst, fn_id, nuv } => {
            ctx.alloc(out, inst_idx, pc, live_after, dst, &format!("ibex_aot_try_new_closure(vm, cage, {fn_id}u, {nuv}u, ETAG_UNDEFINED, &_r)"), &format!("ibex_slow_new_closure(vm, {fn_id}u, {nuv}u)"));
        }
        DecodedOp::SetClosureUpval { cl, idx, val } => {
            ctx.store_slot(out, inst_idx, pc, live_in, cl, 24 + usize::from(idx) * 4, val);
        }
        DecodedOp::GetUpval { dst, idx } => crate::lazy_captures::load_others(out, ctx.lazy, dst, idx, 1),
        DecodedOp::GetUpvals { dst, start, count } => crate::lazy_captures::load_others(out, ctx.lazy, dst, start, count),
        DecodedOp::NewCell { dst, src } => {
            ctx.alloc(out, inst_idx, pc, live_after, dst, &format!("ibex_aot_try_new_cell(vm, cage, r{src}, &_r)"), &format!("ibex_slow_new_cell(vm, r{src})"));
        }
        DecodedOp::LoadCell { dst, cell } => {
            if ctx.cell_cache.forwarded_load[inst_idx] {
                let _ = writeln!(out, "    r{dst} = _uv_c{cell};");
            } else {
                // Pass-4 verifier (`verify_types.rs`) + IBS0 snapshot closure upvalue-demand checks
                // guarantee `r{cell}` is a live non-null `PTAG_CELL` pointing to a `CELL_UPVAL_CELL`.
                let _ = writeln!(out, "    {{ uint32_t _sv; memcpy(&_sv, cage + (uint32_t)r{cell} + OFF_UPVAL_VALUE, 4); r{dst} = unpack_sv(cage, _sv); }}");
            }
        }
        DecodedOp::StoreCell { cell, val } => {
            match ctx.cell_cache.store_action[inst_idx] {
                CellStoreAction::Keep => ctx.store_slot(out, inst_idx, pc, live_in, cell, 8, val),
                CellStoreAction::CacheAndKeep => {
                    let _ = writeln!(out, "    _uv_c{cell} = r{val};");
                    ctx.store_slot(out, inst_idx, pc, live_in, cell, 8, val);
                }
                CellStoreAction::CacheAndElide => {
                    let _ = writeln!(out, "    _uv_c{cell} = r{val};");
                }
                CellStoreAction::Elide => {}
            }
        }
        DecodedOp::Call { dst, base, argc } => {
            if let Some(site) = ctx.dv_plan.call_sites[inst_idx] {
                let off_is_num = ctx.num_plan.is_num(inst_idx, base + 2);
                let val_is_num = !site.method.is_get && ctx.num_plan.is_num(inst_idx, base + 3);
                emit_dv_hoisted_call_fast(out, site, off_is_num, val_is_num);
                emit_call(out, ctx, inst_idx, pc, len, dst, base, argc, live_in, live_after);
                let _ = writeln!(out, "      }} }}");
            } else {
                emit_call(out, ctx, inst_idx, pc, len, dst, base, argc, live_in, live_after);
            }
        }
        DecodedOp::Construct { dst, base, argc } => {
            emit_construct(out, ctx, inst_idx, pc, len, dst, base, argc, live_in, live_after);
        }
        DecodedOp::CallBuiltin { dst, bid, base, argc } => {
            // @ref LLP 0004#spread-calls-to-javascript-closures — forward guest calls with the caller's continuation.
            if bid == 254 && argc == 3 {
                let _ = write!(out, "    if ((r{base} & PTAG_MASK) == PTAG_OBJECT && cage[(uint32_t)r{base}] == CELL_CLOSURE) {{ ");
                ctx.spill(out, live_in, pc);
                crate::lazy_captures::store_all(out, ctx.lazy);
                let _ = writeln!(out, " return ibex_aot_finish_interpreted(vm, out_ret); }}");
            }
            if matches!(bid, 412 | 413 | 415) && argc >= 2 {
                // @ref LLP 0004#super-constructor-calls — only an object receiver invokes the base.
                let receiver = base + 1;
                let _ = write!(out, "    if ((r{receiver} & PTAG_MASK) == PTAG_OBJECT) {{ ");
                ctx.spill(out, live_in, pc);
                crate::lazy_captures::store_all(out, ctx.lazy);
                let _ = writeln!(out, " return ibex_aot_finish_interpreted(vm, out_ret); }}");
            }
            if bid == 550 && argc == 2 {
                let b1 = base + 1;
                let _ = write!(
                    out,
                    "    {{ if (__builtin_expect((r{base} < FIRST_TAG_BITS) & (r{b1} < FIRST_TAG_BITS), 1)) {{ r{dst} = f64_to_u64(u64_to_f64(r{base}) + u64_to_f64(r{b1})); }} else {{ "
                );
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 550u, &fp->regs[{base}u], 2u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 549 && argc >= 1 {
                let _ = write!(
                    out,
                    "    {{ if (__builtin_expect((r{base} & PTAG_MASK) != PTAG_OBJECT, 1)) {{ r{dst} = r{base}; }} else {{ "
                );
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 549u, &fp->regs[{base}u], {argc}u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 408 && argc >= 1 {
                let b1_check = if argc >= 2 {
                    format!(" || (r{} == ETAG_TRUE && (_am >> 16) > 1u)", base + 1)
                } else {
                    String::new()
                };
                let _ = writeln!(out, "    {{ int _done = 0;");
                let _ = writeln!(out, "      if ((r{base} & PTAG_MASK) != PTAG_OBJECT) {{ r{dst} = ETAG_FALSE; _done = 1; }}");
                let _ = writeln!(out, "      else {{ const uint8_t *_ap = cage + (uint32_t)r{base}; uint32_t _am, _apr, _apo; memcpy(&_am, _ap, 4); memcpy(&_apr, _ap + 8, 4); memcpy(&_apo, _ap + 16, 4);");
                let _ = writeln!(out, "        if ((_am & 0xffu) != CELL_ARRAY || _apr != vm->array_proto || _apo != 0u{b1_check}) {{ r{dst} = ETAG_FALSE; _done = 1; }}");
                let _ = writeln!(out, "        else if (__builtin_expect(vm->fast_array_valid_epoch == vm->proto_epoch, 1)) {{ r{dst} = ETAG_TRUE; _done = 1; }} }}");
                let _ = write!(out, "      if (__builtin_expect(!_done, 0)) {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 408u, &fp->regs[{base}u], {argc}u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 409 && argc == 1 {
                let _ = writeln!(out, "    {{ uint64_t _nr = ETAG_UNDEFINED; uint64_t _ia = r{base};");
                let _ = writeln!(out, "      if (__builtin_expect(ibex_try_call_native_fast(vm, cage, 409u, ETAG_UNDEFINED, &_ia, 1u, &_nr), 1)) {{ r{dst} = _nr; }}");
                let _ = write!(out, "      else {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 409u, &fp->regs[{base}u], 1u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 402 && argc == 2 {
                let b1 = base + 1;
                let _ = writeln!(out, "    {{ uint64_t _pbr = ETAG_UNDEFINED;");
                let _ = writeln!(out, "      if (__builtin_expect(ibex_try_private_brand_get(vm, cage, r{base}, r{b1}, &_pbr), 1)) {{ r{dst} = _pbr; }}");
                let _ = write!(out, "      else {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 402u, &fp->regs[{base}u], 2u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 407 && (2..=4).contains(&argc) {
                let mut arg_init = String::new();
                for i in 0..argc {
                    let _ = write!(arg_init, "r{}, ", base + i);
                }
                let _ = writeln!(out, "    {{ uint64_t _ra[4] = {{ {arg_init}ETAG_UNDEFINED }}; uint64_t _rr = ETAG_UNDEFINED;");
                let _ = writeln!(out, "      if (__builtin_expect(ibex_try_object_rest_fast(vm, cage, _ra, {argc}u, &_rr), 1)) {{ r{dst} = _rr; }}");
                let _ = write!(out, "      else {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 407u, &fp->regs[{base}u], {argc}u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 503 && argc == 1 {
                let _ = writeln!(out, "    {{ uint64_t _gpr = ETAG_UNDEFINED;");
                let _ = writeln!(out, "      if (__builtin_expect(ibex_try_set_generator_proto_fast(vm, cage, r{base}, fp->closure, &_gpr), 1)) {{ r{dst} = _gpr; }}");
                let _ = write!(out, "      else {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 503u, &fp->regs[{base}u], 1u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 572 && argc == 3 {
                let b1 = base + 1;
                let b2 = base + 2;
                let _ = writeln!(out, "    {{ uint64_t _aa[3] = {{ r{base}, r{b1}, r{b2} }}; uint64_t _awr = ETAG_UNDEFINED;");
                let _ = writeln!(out, "      if (ibex_try_await_promise_pending_fast(vm, cage, _aa, 3u, &_awr)) {{ r{dst} = _awr; }}");
                let _ = write!(out, "      else {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 572u, &fp->regs[{base}u], 3u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if matches!(bid, 14 | 170 | 250 | 410 | 411 | 412 | 502 | 568 | 571 | 574 | 575) && argc <= 3 {
                let mut arg_init = String::new();
                for i in 0..argc {
                    let _ = write!(arg_init, "r{}, ", base + i);
                }
                let _ = writeln!(out, "    {{ uint64_t _ba[4] = {{ {arg_init}ETAG_UNDEFINED }}; uint64_t _br = ETAG_UNDEFINED;");
                let _ = writeln!(out, "      if (__builtin_expect(ibex_try_call_builtin_extra(vm, cage, {bid}u, _ba, {argc}u, &_br), 1)) {{ r{dst} = _br; }}");
                let _ = write!(out, "      else {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, {bid}u, &fp->regs[{base}u], {argc}u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }} }}");
            } else if bid == 415 {
                // Builtin 415 (CallSuperForward) reads incoming arguments directly from
                // fp->regs[0..fp->argc]; do NOT clear dead slots before invoking it.
                let _ = write!(out, "    {{ ");
                if !ctx.frame_backed {
                    for r in live_in.iter() {
                        let _ = write!(out, "fp->regs[{r}] = r{r}; ");
                    }
                }
                let _ = write!(
                    out,
                    "vm->fp = fp; vm->cur_ip = fm->code + {pc}u; SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, 415u, &fp->regs[{base}u], {argc}u); budget = vm->fuel_budget_left; "
                );
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }}");
            } else {
                if bid == 254 && argc == 3 {
                    let args = base + 2;
                    let _ = write!(out, "    if (!ibex_aot_try_char_apply(vm, cage, r{base}, r{args}, &r{dst})) ");
                }
                let _ = write!(out, "    {{ ");
                ctx.spill(out, live_in, pc);
                let _ = write!(out, " SAVE_BUDGET(); uint64_t _r = ibex_slow_call_builtin(vm, {bid}u, &fp->regs[{base}u], {argc}u); budget = vm->fuel_budget_left; ");
                ctx.check_slow(out, inst_idx, pc, live_after);
                let _ = writeln!(out, " r{dst} = _r; }}");
            }
        }
        DecodedOp::NewClosure1 { dst, fn_id, uv } => {
            ctx.alloc(out, inst_idx, pc, live_after, dst, &format!("ibex_aot_try_new_closure(vm, cage, {fn_id}u, 1u, r{uv}, &_r)"), &format!("ibex_slow_new_closure1(vm, {fn_id}u, r{uv})"));
        }
        DecodedOp::Call0 { dst, callee } => {
            let hint = resolve_call_hint_with_pgo(ctx, inst_idx, pc, len, callee);
            emit_direct_call(out, ctx, inst_idx, pc, len, dst, &format!("r{callee}"), "ETAG_UNDEFINED", &[], live_in, live_after, hint);
        }
        DecodedOp::Call1 { dst, callee, a0 } => {
            let hint = resolve_call_hint_with_pgo(ctx, inst_idx, pc, len, callee);
            emit_direct_call(out, ctx, inst_idx, pc, len, dst, &format!("r{callee}"), "ETAG_UNDEFINED", &[a0], live_in, live_after, hint);
        }
        DecodedOp::Call2 { dst, callee, a0, a1 } => {
            let hint = resolve_call_hint_with_pgo(ctx, inst_idx, pc, len, callee);
            emit_direct_call(out, ctx, inst_idx, pc, len, dst, &format!("r{callee}"), "ETAG_UNDEFINED", &[a0, a1], live_in, live_after, hint);
        }
        DecodedOp::Call3 { dst, callee, a0, a1, a2 } => {
            let hint = resolve_call_hint_with_pgo(ctx, inst_idx, pc, len, callee);
            emit_direct_call(out, ctx, inst_idx, pc, len, dst, &format!("r{callee}"), "ETAG_UNDEFINED", &[a0, a1, a2], live_in, live_after, hint);
        }
        DecodedOp::CallThis0 { dst, callee, this_r } => {
            let hint = resolve_call_hint_with_pgo(ctx, inst_idx, pc, len, callee);
            emit_direct_call(out, ctx, inst_idx, pc, len, dst, &format!("r{callee}"), &format!("r{this_r}"), &[], live_in, live_after, hint);
        }
        DecodedOp::CallThis1 { dst, callee, this_r, a0 } => {
            let hint = resolve_call_hint_with_pgo(ctx, inst_idx, pc, len, callee);
            emit_direct_call(out, ctx, inst_idx, pc, len, dst, &format!("r{callee}"), &format!("r{this_r}"), &[a0], live_in, live_after, hint);
        }
        DecodedOp::CallThis2 { dst, callee, this_r, a0, a1 } => {
            let hint = resolve_call_hint_with_pgo(ctx, inst_idx, pc, len, callee);
            emit_direct_call(out, ctx, inst_idx, pc, len, dst, &format!("r{callee}"), &format!("r{this_r}"), &[a0, a1], live_in, live_after, hint);
        }
        DecodedOp::CallProp0 { dst, obj, atom, ic }
        | DecodedOp::CallProp1 { dst, obj, atom, ic, .. }
        | DecodedOp::CallProp2 { dst, obj, atom, ic, .. } => {
            let mut a_buf = [0u8; 2];
            let args: &[u8] = match op {
                DecodedOp::CallProp1 { a0, .. } => { a_buf[0] = *a0; &a_buf[..1] }
                DecodedOp::CallProp2 { a0, a1, .. } => { a_buf = [*a0, *a1]; &a_buf }
                _ => &[],
            };
            emit_call_prop(out, ctx, inst_idx, pc, len, dst, obj, atom, ic, args, live_in, live_after);
        }

        DecodedOp::NewRestArray { dst, start } => {
            // @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — both rest
            // helpers read the current window. Only a single-entry prologue still has it in fp.
            if !ctx.frame_backed && (pc != 0 || ctx.fa.cfg_label_pcs.contains(&0)) {
                for r in u16::from(start)..ctx.fa.meta.num_regs {
                    let _ = write!(out, "    fp->regs[{r}] = r{r}; ");
                }
            }
            let _ = writeln!(out, "    {{ uint64_t _r;");
            let _ = write!(out, "      if (__builtin_expect(!ibex_try_new_rest_array_fast(vm, cage, fp, {start}u, &_r), 0)) {{ ");
            if !ctx.frame_backed {
                for r in live_after.iter() {
                    let _ = write!(out, "fp->regs[{r}] = r{r}; ");
                }
            }
            let _ = write!(
                out,
                "vm->fp = fp; vm->cur_ip = fm->code + {pc}u; SAVE_BUDGET(); _r = ibex_slow_new_rest_array(vm, {start}u); "
            );
            ctx.check_slow(out, inst_idx, pc, live_after);
            let _ = writeln!(out, " }} r{dst} = _r; }}");
        }

        DecodedOp::Throw(reg) => {
            if !ctx.fa.handlers.is_empty() && !live_after.is_empty() {
                let _ = write!(out, "    {{ ");
                ctx.spill(out, live_after, pc);
                let _ = writeln!(out, " vm->exception = r{reg}; vm->status = DISPATCH_THROW; AOT_THROW_AT({pc}u); }}");
            } else {
                let _ = writeln!(out, "    vm->exception = r{reg}; vm->status = DISPATCH_THROW; AOT_THROW_AT({pc}u);");
            }
        }
        DecodedOp::InstanceOf { dst, lhs, rhs } => {
            // @ref LLP 0004#inline-direct-instanceof-probe-2026-12-14 — inline bounded instanceof probe outside OOL functions
            let _ = write!(out, "    {{ uint32_t _ir = 0u; if (__builtin_expect(");
            if !ctx.use_ool_helpers {
                let _ = write!(out, "aot_instanceof_direct(vm, cage, r{lhs}, r{rhs}, &_ir) || ");
            }
            let _ = write!(out, "ibex_rt_instanceof_fast(vm, cage, r{lhs}, r{rhs}, &_ir), 1)) {{ r{dst} = ETAG_BOOL | _ir; }} else {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint32_t _r = ibex_slow_instanceof(vm, r{lhs}, r{rhs});"), &format!("r{dst} = ETAG_BOOL | _r;"));
            let _ = writeln!(out, " }} }}");
        }
        DecodedOp::In { dst, key, obj } => {
            let _ = write!(out, "    {{ uint64_t _ir; if (__builtin_expect(ibex_try_in_obj_str_fast(vm, cage, r{key}, r{obj}, &_ir), 1)) {{ r{dst} = _ir; }} else if (inline_in_dense_array(vm, cage, r{key}, r{obj})) {{ r{dst} = ETAG_TRUE; }} else {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("uint32_t _r = ibex_slow_in(vm, r{key}, r{obj});"), &format!("r{dst} = ETAG_BOOL | _r;"));
            let _ = writeln!(out, " }} }}");
        }
        DecodedOp::ThrowError { kind, msg } => {
            let _ = write!(out, "    {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("ibex_slow_throw_error(vm, {kind}u, {msg}u);"), "");
            let _ = writeln!(out, " vm->status = DISPATCH_THROW; AOT_THROW_AT({pc}u); }}");
        }
        DecodedOp::RequireObject { src } => {
            let _ = write!(out, "    if (__builtin_expect(r{src} == ETAG_UNDEFINED || r{src} == ETAG_NULL, 0)) {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, "ibex_slow_require_object(vm);", "");
            let _ = writeln!(out, " }}");
        }
        DecodedOp::IterOpen { dst, src } => {
            // @ref LLP 0024.001#24-wiring--deterministic-fuel-parity — zero-FFI AOT OP_ITER_OPEN
            let _ = write!(out, "    {{ uint64_t _it; if (__builtin_expect(!ibex_try_iter_open_fast(vm, cage, r{src}, &_it), 0)) {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("_it = ibex_slow_iter_open(vm, r{src});"), "");
            let _ = writeln!(out, " }} r{dst} = _it; }}");
        }
        DecodedOp::IterNext { dst, iter, next, target } => {
            let _ = writeln!(out, "    {{ uint64_t _iv = ETAG_UNDEFINED; uint32_t _id;");
            let _ = writeln!(out, "      int _itr = ibex_try_iter_next_raw(vm, cage, r{iter}, r{next}, &_iv);");
            let _ = writeln!(out, "      if (__builtin_expect(_itr != 0, 1)) {{ _id = (_itr == 2) ? 1u : 0u; if (!_id) r{dst} = _iv; }}");
            let _ = write!(out, "      else {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("_id = ibex_slow_iter_next(vm, r{iter}, r{next}, &_iv);"), &format!("if (!_id) r{dst} = _iv;"));
            let _ = write!(out, " }} if (_id) {{ ");
            if target <= pc {
                ctx.backedge(out, target);
            }
            let _ = writeln!(out, " goto L_pc_{target}; }} }}");
        }
        DecodedOp::IterClose { iter, flags } => {
            // @ref LLP 0024.001#24-wiring--deterministic-fuel-parity — zero-FFI AOT OP_ITER_CLOSE
            let _ = write!(out, "    if (__builtin_expect(!ibex_try_iter_close_fast(vm, cage, r{iter}), 0)) {{ ");
            ctx.slow_assign(out, inst_idx, pc, live_after, &format!("ibex_slow_iter_close(vm, r{iter}, {flags}u);"), "");
            let _ = writeln!(out, " }}");
        }
        DecodedOp::DefineOwn { obj, key, val, flags } => {
            // @ref LLP 0007.026#3-settled-design — AOT C CreateDataProperty fast path for flags == 0x1c
            if flags == 0x1c {
                let _ = write!(out, "    if (__builtin_expect(!ibex_try_create_data_prop_fast(vm, cage, r{obj}, r{key}, r{val}), 0)) {{ ");
                ctx.slow_assign(out, inst_idx, pc, live_after, &format!("ibex_slow_define_own(vm, r{obj}, r{key}, r{val}, {flags}u);"), "");
                let _ = writeln!(out, " }}");
            } else {
                let _ = write!(out, "    {{ ");
                ctx.slow_assign(out, inst_idx, pc, live_after, &format!("ibex_slow_define_own(vm, r{obj}, r{key}, r{val}, {flags}u);"), "");
                let _ = writeln!(out, " }}");
            }
        }
    }
}


#[path = "emit_call.rs"]
mod emit_call;
use emit_call::{emit_call, emit_call_prop, emit_construct, emit_direct_call, resolve_call_hint_with_pgo};

pub(crate) fn frame_backed(view: &ModuleView<'_>, fa: &FuncAnalysis) -> bool {
    // Keep `frame_backed` for functions with high register pressure (> 48 regs, > 64 labels,
    // or > 24 regs + > 24 labels in large modules) so safepoint spills don't bloat codegen and
    // thrash Clang's register allocator, while small hot loops (<= 24 regs) stay fully scalar.
    let nregs = fa.meta.num_regs as usize;
    nregs > SCALAR_PROMOTE_MAX_REGS
        || fa.label_pcs.len() > 64
        || (view.header.num_functions > 96 && nregs > 24 && fa.label_pcs.len() > 24)
}
