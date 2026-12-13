//! Ahead-of-Time (`.ibc` -> GNU C11 -> native binary) compiler for `ibex3`.
//!
//! Lower verified `.ibc` bytecode modules directly to strict-aliasing-clean GNU C11 sharing
//! `crates/ibex-vm/src/dispatch_abi.h` verbatim, compiled with Clang (`-O3 -ffp-contract=off
//! -fno-fast-math`) and linked against `libibex_aot_rt.a`.
//!
//! @ref LLP 0004#settled-decisions-post-blind-panel — ibex-aot C11 backend & build pipeline

pub mod analyze;
pub mod dataview_opt;
pub mod direct_call;
pub mod emit;
pub mod emit_ic;
pub mod fast_leaf;
pub mod leaf_cache;
mod leaf_link;
pub mod loop_opt;
pub mod loop_opt_call;
pub mod loop_opt_int;
mod loop_opt_str;
mod loop_opt_typed;
pub mod num_opt;
pub mod pgo_feedback;
pub mod report;
pub mod select;
mod select_measure;
pub mod ta_opt;
pub mod trim;

pub use pgo_feedback::{IcFeedbackKind, PgoFeedback, load_pgo_feedback, parse_pgo_feedback};
pub use report::{AotFuncReport, AotLoopEntry, AotModuleReport, analyze_module_report};

pub use leaf_link::link_driver_and_objs_with_ibx_leaves;
pub use select::{
    AotTextReport, FnTextEntry, MeasuredObjectText, ProfileFrameKey, SelectionManifest,
    auto_select_manifest, is_cold_runtime_glue, load_selection_manifest, measure_aot_object_text,
    parse_selection_manifest, plan_selective_aot, plan_selective_aot_with_obj,
};

use ibex_bc::{VerifyCache, verify_function_cached, verify_module_header};
use std::fmt::Write;
use std::fs::OpenOptions;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

/// Embedded `dispatch_cell_layout.h` shared verbatim with `ibex-vm` (`LLP 0028.000`).
pub const DISPATCH_CELL_LAYOUT_H: &str = include_str!("../../ibex-vm/src/dispatch_cell_layout.h");
/// Embedded `dispatch_abi.h` shared verbatim with `ibex-vm`.
pub const DISPATCH_ABI_H: &str = include_str!("../../ibex-vm/src/dispatch_abi.h");
/// Embedded inline fast-path helpers (`CapFastEntry` + `DataView`) shared verbatim with `ibex-vm`.
pub const DISPATCH_FAST_INLINE_H: &str = include_str!("../../ibex-vm/src/dispatch_fast_inline.h");
const DISPATCH_AOT_INLINE_H: &str = include_str!("../../ibex-vm/src/dispatch_aot_inline.h");

/// Current AOT ABI version (lockstep with `ibex_vm::abi::IBEX_AOT_ABI_VERSION`).
/// @ref LLP 0004#settled-decisions-post-blind-panel — packed 8-arg compact_call_reg ABI (v7)
pub const IBEX_AOT_ABI_VERSION: u32 = 7;

/// Deterministic 64-bit FNV-1a content hash of an `.ibc` module (lockstep with `ibex_vm::aot_rt::fnv1a64`).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Clone, Debug)]
pub struct EmitOptions {
    /// Emit standalone `int main(void)` delegating to `ibex_aot_main(...)`.
    pub emit_main: bool,
    /// Embed `dispatch_abi.h` inline so the emitted `.c` file has zero include-path dependencies.
    pub embed_abi_header: bool,
    /// C symbol prefix for generated functions and tables (default: `"ibex_aot"`).
    pub symbol_prefix: String,
    /// Optional function mask: `Some(mask)` compiles only functions with `mask[id] == true`
    /// and emits `NULL` in the dispatch table for the rest (for mixed-mode testing/partial AOT).
    pub compile_mask: Option<Vec<bool>>,
    /// Emit `ibex_aot_main_trimmed` with a statically analyzed `IbexSubsystemHooks` table so
    /// `ld -dead_strip` / `--gc-sections` drops unreachable ES2024 subsystems (`--aot-size`).
    pub trim_subsystems: bool,
    /// Optional offline PGO IC & monomorphic-callee feedback (`--aot-feedback <in.pgo>`, `LLP 0023`).
    pub pgo_feedback: Option<std::sync::Arc<pgo_feedback::PgoFeedback>>,
}

impl Default for EmitOptions {
    fn default() -> Self {
        Self {
            emit_main: true,
            embed_abi_header: true,
            symbol_prefix: "ibex_aot".to_owned(),
            compile_mask: None,
            trim_subsystems: false,
            pgo_feedback: None,
        }
    }
}

struct PreparedModule<'a> {
    view: ibex_bc::ModuleView<'a>,
    hash: u64,
    nf: u32,
    compiled: Vec<bool>,
    analyses: Vec<Option<analyze::FuncAnalysis>>,
    inline_leaves: Vec<u32>,
    dispatch_leaves: Vec<u32>,
    dispatch_leaf_set: std::collections::BTreeSet<u32>,
    dispatch_ctors: Vec<u32>,
    dispatch_ctor_set: std::collections::BTreeSet<u32>,
    compiled_fns: std::collections::BTreeSet<u32>,
    unique_fn_by_name: std::collections::BTreeMap<&'a [u8], u32>,
    unique_ctor_by_name: std::collections::BTreeMap<&'a [u8], u32>,
    upval_fn_hints: std::collections::BTreeMap<(u32, u8), u32>,
    num_leaves: Vec<(u32, u16, Option<u64>)>,
    numeric_twins: Vec<Option<direct_call::NumericTwinInfo>>,
}

fn prepare_module<'a>(ibc_bytes: &'a [u8], opts: &EmitOptions) -> Result<PreparedModule<'a>, String> {
    let view = verify_module_header(ibc_bytes).map_err(|e| e.to_string())?;
    let nf = view.header.num_functions;
    let mut verify_cache = VerifyCache::new(nf as usize);
    for id in 0..nf {
        verify_function_cached(&view, id, &mut verify_cache).map_err(|e| e.to_string())?;
    }
    let hash = fnv1a64(ibc_bytes);
    let mut compiled = Vec::with_capacity(nf as usize);
    let mut analyses = Vec::with_capacity(nf as usize);
    let mut fast_leaves = Vec::new();
    let mut fast_ctors = Vec::new();
    let mut num_leaves: Vec<(u32, u16, Option<u64>)> = Vec::new();
    let mut numeric_twins: Vec<Option<direct_call::NumericTwinInfo>> = Vec::with_capacity(nf as usize);
    for id in 0..nf {
        let want_compile = opts
            .compile_mask
            .as_ref()
            .and_then(|m| m.get(id as usize).copied())
            .unwrap_or(true);
        if want_compile {
            let fa = analyze::analyze_function(&view, id)?;
            let fn_name_raw = view
                .string_entry(fa.meta.name_str)
                .filter(|se| !se.is_two_byte)
                .map(|se| se.raw);
            let fn_name_str = fn_name_raw.and_then(|b| std::str::from_utf8(b).ok());
            let is_module_glue = matches!(
                fn_name_raw,
                Some(
                    b"<ibex-module-graph>"
                        | b"<mod_run_dep>"
                        | b"<mod_import_lazy>"
                        | b"<mod_resolve_ns>"
                )
            );
            let skip_cold_boilerplate = opts.compile_mask.is_none()
                && ((nf > 16 && is_module_glue)
                    || (nf > 32
                        && !fa.has_loops
                        && (id == view.header.entry_func
                            || fn_name_str.is_some_and(select::is_cold_runtime_glue))));
            if !skip_cold_boilerplate && analyze::is_aot_eligible(&fa) {
                if fa.is_fast_leaf {
                    fast_leaves.push(id);
                }
                if fast_leaf::is_fast_ctor_candidate(&fa) {
                    fast_ctors.push(id);
                }
                if loop_opt_call::is_pure_numeric_leaf(&fa) {
                    let ib = loop_opt_call::pure_numeric_leaf_int_bound(&view, &fa);
                    num_leaves.push((id, fa.meta.num_params, ib));
                }
                numeric_twins.push(direct_call::analyze_numeric_twin(&fa));
                compiled.push(true);
                analyses.push(Some(fa));
            } else {
                numeric_twins.push(None);
                compiled.push(false);
                analyses.push(None);
            }
        } else {
            numeric_twins.push(None);
            compiled.push(false);
            analyses.push(None);
        }
    }
    let inline_leaves: Vec<u32> = if fast_leaves.len() <= fast_leaf::MAX_INLINE_FAST_LEAVES {
        fast_leaves.clone()
    } else {
        Vec::new()
    };
    let active_fb = opts
        .pgo_feedback
        .as_deref()
        .filter(|fb| fb.matches_hash(hash));
    let dispatch_leaves: Vec<u32> = if fast_leaves.len() <= fast_leaf::MAX_DISPATCH_FAST_LEAVES {
        fast_leaves
    } else {
        let hot_callees = active_fb.map(pgo_feedback::PgoFeedback::hot_callees);
        let mut ranked: Vec<(std::cmp::Reverse<u64>, bool, u32, u32)> = fast_leaves
            .into_iter()
            .map(|id| {
                let fa = analyses[id as usize].as_ref().unwrap();
                let hits = hot_callees
                    .as_ref()
                    .and_then(|m| m.get(&id).copied())
                    .unwrap_or(0);
                (std::cmp::Reverse(hits), !fa.is_pure_leaf, fa.meta.code_len, id)
            })
            .collect();
        ranked.sort_unstable();
        ranked
            .into_iter()
            .take(fast_leaf::MAX_DISPATCH_FAST_LEAVES)
            .map(|(_, _, _, id)| id)
            .collect()
    };
    let dispatch_leaf_set: std::collections::BTreeSet<u32> = dispatch_leaves.iter().copied().collect();
    let dispatch_ctors: Vec<u32> = if fast_ctors.len() <= fast_leaf::MAX_DISPATCH_FAST_CTORS {
        fast_ctors
    } else {
        let hot_callees = active_fb.map(pgo_feedback::PgoFeedback::hot_callees);
        let mut ranked: Vec<(std::cmp::Reverse<u64>, u32, u32)> = fast_ctors
            .into_iter()
            .map(|id| {
                let fa = analyses[id as usize].as_ref().unwrap();
                let hits = hot_callees.as_ref().and_then(|m| m.get(&id).copied()).unwrap_or(0);
                (std::cmp::Reverse(hits), fa.meta.code_len, id)
            })
            .collect();
        ranked.sort_unstable();
        ranked.into_iter().take(fast_leaf::MAX_DISPATCH_FAST_CTORS).map(|(_, _, id)| id).collect()
    };
    let dispatch_ctor_set: std::collections::BTreeSet<u32> = dispatch_ctors.iter().copied().collect();
    let compiled_fns: std::collections::BTreeSet<u32> = (0..nf).filter(|&id| compiled[id as usize]).collect();
    let mut name_counts: std::collections::BTreeMap<&'a [u8], u32> = std::collections::BTreeMap::new();
    for id in 0..nf {
        if let Some(meta) = view.function_meta(id)
            && let Some(se) = view.string_entry(meta.name_str)
            && !se.is_two_byte
            && !se.raw.is_empty()
            && se.raw[0] != b'<'
        {
            *name_counts.entry(se.raw).or_insert(0) += 1;
        }
    }
    let mut unique_fn_by_name: std::collections::BTreeMap<&'a [u8], u32> = std::collections::BTreeMap::new();
    let mut unique_ctor_by_name: std::collections::BTreeMap<&'a [u8], u32> = std::collections::BTreeMap::new();
    const NON_CTOR_MASK: u16 =
        ibex_bc::FUNC_FLAG_NON_CONSTRUCTOR | ibex_bc::FUNC_FLAG_ASYNC | ibex_bc::FUNC_FLAG_GENERATOR;
    for fa in analyses.iter().flatten() {
        if let Some(se) = view.string_entry(fa.meta.name_str)
            && !se.is_two_byte
            && name_counts.get(se.raw).copied() == Some(1)
        {
            if (fa.meta.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) == 0 {
                unique_fn_by_name.insert(se.raw, fa.fn_id);
            }
            if (fa.meta.flags & NON_CTOR_MASK) == 0 {
                unique_ctor_by_name.insert(se.raw, fa.fn_id);
            }
        }
    }
    let upval_fn_hints = infer_upval_fn_hints(&view, nf, &analyses, &compiled_fns);
    Ok(PreparedModule {
        view,
        hash,
        nf,
        compiled,
        analyses,
        inline_leaves,
        dispatch_leaves,
        dispatch_leaf_set,
        dispatch_ctors,
        dispatch_ctor_set,
        compiled_fns,
        unique_fn_by_name,
        unique_ctor_by_name,
        upval_fn_hints,
        num_leaves,
        numeric_twins,
    })
}

/// Infer module-local `GetUpval` -> `callee_fn_id` devirtualization hints across
/// `NewClosure`, `NewCell`/`StoreCell`, `PutByIdx(0)`/`PutByVal(0)`, and `SetClosureUpval`
/// (up to 3 fixpoint passes with deferred hoisted-binding resolution).
fn infer_upval_fn_hints(
    view: &ibex_bc::ModuleView<'_>,
    nf: u32,
    analyses: &[Option<analyze::FuncAnalysis>],
    compiled_fns: &std::collections::BTreeSet<u32>,
) -> std::collections::BTreeMap<(u32, u8), u32> {
    use crate::analyze::DecodedOp;
    let mut hints = std::collections::BTreeMap::new();
    if compiled_fns.is_empty() {
        return hints;
    }
    let is_callable_hint = |cid: u32| -> bool {
        compiled_fns.contains(&cid)
            && view
                .function_meta(cid)
                .is_some_and(|m| (m.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) == 0)
    };
    let mut extra_fas: Vec<analyze::FuncAnalysis> = Vec::new();
    for id in 0..nf {
        if analyses[id as usize].is_none()
            && let Ok(fa) = analyze::analyze_function(view, id)
        {
            extra_fas.push(fa);
        }
    }
    for _pass in 0..3 {
        let prev_len = hints.len();
        for fa in analyses.iter().flatten().chain(extra_fas.iter()) {
            let mut reg_cl: [Option<u32>; 256] = [None; 256];
            let mut reg_box_fn: [Option<u32>; 256] = [None; 256];
            let mut set_uvs: Vec<(u32, u8, u8)> = Vec::new();
            let mut prev_zero: Option<u8> = None;
            for inst in &fa.insts {
                match inst.op {
                    DecodedOp::LoadZero(d) => {
                        reg_cl[d as usize] = None;
                        reg_box_fn[d as usize] = None;
                        prev_zero = Some(d);
                        continue;
                    }
                    DecodedOp::NewClosure { dst, fn_id, .. } => {
                        reg_cl[dst as usize] = Some(u32::from(fn_id));
                        reg_box_fn[dst as usize] = None;
                    }
                    DecodedOp::NewClosure1 { dst, fn_id, uv } => {
                        let target_fid = u32::from(fn_id);
                        reg_cl[dst as usize] = Some(target_fid);
                        reg_box_fn[dst as usize] = None;
                        if let Some(cid) = reg_cl[uv as usize].or(reg_box_fn[uv as usize]) {
                            if is_callable_hint(cid) {
                                hints.entry((target_fid, 0)).or_insert(cid);
                            }
                        } else {
                            set_uvs.push((target_fid, 0, uv));
                        }
                    }
                    DecodedOp::GetUpval { dst, idx } => {
                        let h = hints.get(&(fa.fn_id, idx)).copied();
                        reg_cl[dst as usize] = h;
                        reg_box_fn[dst as usize] = h;
                    }
                    DecodedOp::GetUpvals { dst, start, count } => {
                        for i in 0..count {
                            let d = dst as usize + i as usize;
                            if let (true, Some(u_idx)) = (d < 256, start.checked_add(i)) {
                                let h = hints.get(&(fa.fn_id, u_idx)).copied();
                                reg_cl[d] = h;
                                reg_box_fn[d] = h;
                            }
                        }
                    }
                    DecodedOp::NewCell { dst, src } => {
                        reg_cl[dst as usize] = None;
                        reg_box_fn[dst as usize] = reg_cl[src as usize];
                    }
                    DecodedOp::StoreCell { cell, val } => {
                        if let Some(cid) = reg_cl[val as usize] {
                            reg_box_fn[cell as usize] = Some(cid);
                        }
                    }
                    DecodedOp::LoadCell { dst, cell } => {
                        reg_cl[dst as usize] = reg_box_fn[cell as usize];
                        reg_box_fn[dst as usize] = None;
                    }
                    DecodedOp::PutByIdx { obj, val, idx: 0 } => {
                        if let Some(cid) = reg_cl[val as usize] {
                            reg_box_fn[obj as usize] = Some(cid);
                        }
                    }
                    DecodedOp::PutByVal { obj, key, val } if prev_zero == Some(key) => {
                        if let Some(cid) = reg_cl[val as usize] {
                            reg_box_fn[obj as usize] = Some(cid);
                        }
                    }
                    DecodedOp::GetByIdx { dst, obj, idx: 0 } => {
                        reg_cl[dst as usize] = reg_box_fn[obj as usize];
                        reg_box_fn[dst as usize] = None;
                    }
                    DecodedOp::Mov { dst, src } => {
                        reg_cl[dst as usize] = reg_cl[src as usize];
                        reg_box_fn[dst as usize] = reg_box_fn[src as usize];
                    }
                    DecodedOp::SetClosureUpval { cl, idx, val } => {
                        if let Some(target_fid) = reg_cl[cl as usize] {
                            if let Some(cid) = reg_cl[val as usize].or(reg_box_fn[val as usize]) {
                                if is_callable_hint(cid) {
                                    hints.entry((target_fid, idx)).or_insert(cid);
                                }
                            } else {
                                set_uvs.push((target_fid, idx, val));
                            }
                        }
                    }
                    op => {
                        let (_, defs) = analyze::op_use_def(op, fa.meta.num_regs);
                        for r in defs.iter() {
                            reg_cl[r as usize] = None;
                            reg_box_fn[r as usize] = None;
                        }
                    }
                }
                prev_zero = None;
            }
            for (target_fid, idx, val_reg) in set_uvs {
                if let Some(cid) = reg_box_fn[val_reg as usize]
                    && is_callable_hint(cid)
                {
                    hints.entry((target_fid, idx)).or_insert(cid);
                }
            }
        }
        if hints.len() == prev_len {
            break;
        }
    }
    hints
}

fn emit_preamble(out: &mut String, prefix: &str, embed_abi_header: bool) {
    if embed_abi_header {
        out.push_str(DISPATCH_CELL_LAYOUT_H);
        out.push('\n');
        out.push_str(DISPATCH_ABI_H);
        out.push('\n');
        out.push_str(DISPATCH_FAST_INLINE_H);
        out.push('\n');
        out.push_str(DISPATCH_AOT_INLINE_H);
        out.push('\n');
    } else {
        out.push_str("#include \"dispatch_cell_layout.h\"\n#include \"dispatch_abi.h\"\n#include \"dispatch_fast_inline.h\"\n#include \"dispatch_aot_inline.h\"\n\n");
    }
    // Shared out-of-line helpers live once in `libibex_aot_rt.a` (`dispatch_aot_helpers.c`)
    // instead of being duplicated `static` in every AOT module TU (`LLP 0024.003` §2.1).
    // @ref LLP 0005.006#2-liveness-filtered-safepoint-spills-in-ibex-aot — out-of-line helpers
    // @ref LLP 0024.003#21-move-module-independent-aot-compactcold-helpers-into-libibex_aot_rta-cratesibex-vmsrcdispatch_aot_helpersc-dispatch_abih-cratesibex-aotsrcemit_icrs-librs — shared AOT OOL helpers
    let _ = writeln!(out, "#define {prefix}_ool_truthy ibex_aot_ool_truthy");
    ta_opt::emit_ta_hoist_helpers(out, prefix);
}

fn emit_leaf_bits_def(out: &mut String, prefix: &str, dispatch_leaves: &[u32], linkage: &str) {
    let max_leaf = dispatch_leaves.iter().copied().max().unwrap_or(0) + 1;
    let nwords = (max_leaf as usize).div_ceil(64);
    let mut words = vec![0u64; nwords];
    for &lid in dispatch_leaves {
        words[(lid as usize) >> 6] |= 1u64 << (lid & 63);
    }
    let _ = write!(out, "{linkage} const uint64_t {prefix}_leaf_bits[{nwords}] = {{");
    for (wi, &w) in words.iter().enumerate() {
        if wi > 0 {
            out.push_str(", ");
        }
        let _ = write!(out, "UINT64_C(0x{w:016x})");
    }
    let _ = writeln!(out, "}};");
}

fn emit_module_footer(out: &mut String, ibc_bytes: &[u8], prep: &PreparedModule<'_>, opts: &EmitOptions) {
    let prefix = &opts.symbol_prefix;
    let nf = prep.nf;
    let hash = prep.hash;
    let _ = writeln!(out, "const IbexAotFn {prefix}_fns[{nf}] = {{");
    for id in 0..nf {
        if prep.compiled[id as usize] {
            let _ = writeln!(out, "    {prefix}_fn_{id},");
        } else {
            let _ = writeln!(out, "    NULL,");
        }
    }
    let _ = writeln!(out, "}};\n");
    let _ = writeln!(out, "const uint64_t {prefix}_ibc_hash = UINT64_C(0x{hash:016x});");
    let _ = writeln!(out, "const uint32_t {prefix}_abi_version = {IBEX_AOT_ABI_VERSION}u;");
    let _ = writeln!(out, "const size_t {prefix}_num_fns = {nf}u;\n");
    if opts.emit_main {
        let _ = writeln!(out, "static const uint8_t {prefix}_ibc_bytes[{}] = {{", ibc_bytes.len());
        for chunk in ibc_bytes.chunks(16) {
            out.push_str("    ");
            for &b in chunk {
                let _ = write!(out, "0x{b:02x},");
            }
            out.push('\n');
        }
        let _ = writeln!(out, "}};\n");
        if opts.trim_subsystems {
            let req = trim::analyze_required_subsystems(&prep.view);
            let _ = writeln!(
                out,
                "typedef struct {{ const void *json; const void *date; const void *regexp; const void *typed_array; const void *collections; const void *promise; const void *uri_clone; }} IbexSubsystemHooks;"
            );
            if req.json {
                let _ = writeln!(out, "extern const void *ibex_subsys_json(void);");
            }
            if req.date {
                let _ = writeln!(out, "extern const void *ibex_subsys_date(void);");
            }
            if req.regexp {
                let _ = writeln!(out, "extern const void *ibex_subsys_regexp(void);");
            }
            if req.typed_array {
                let _ = writeln!(out, "extern const void *ibex_subsys_typed_array(void);");
            }
            if req.collections {
                let _ = writeln!(out, "extern const void *ibex_subsys_collections(void);");
            }
            if req.promise {
                let _ = writeln!(out, "extern const void *ibex_subsys_promise(void);");
            }
            if req.uri_clone {
                let _ = writeln!(out, "extern const void *ibex_subsys_uri_clone(void);");
            }
            let _ = writeln!(
                out,
                "extern int32_t ibex_aot_main_trimmed(const uint8_t *ibc_ptr, size_t ibc_len, uint64_t expected_hash, uint32_t abi_version, const IbexAotFn *fns_ptr, size_t num_fns, const IbexSubsystemHooks *hooks);"
            );
            let _ = writeln!(out, "int main(void) {{");
            let _ = writeln!(
                out,
                "    IbexSubsystemHooks hooks = {{ {}, {}, {}, {}, {}, {}, {} }};",
                if req.json { "ibex_subsys_json()" } else { "NULL" },
                if req.date { "ibex_subsys_date()" } else { "NULL" },
                if req.regexp { "ibex_subsys_regexp()" } else { "NULL" },
                if req.typed_array { "ibex_subsys_typed_array()" } else { "NULL" },
                if req.collections { "ibex_subsys_collections()" } else { "NULL" },
                if req.promise { "ibex_subsys_promise()" } else { "NULL" },
                if req.uri_clone { "ibex_subsys_uri_clone()" } else { "NULL" },
            );
            let _ = writeln!(
                out,
                "    return ibex_aot_main_trimmed({prefix}_ibc_bytes, sizeof({prefix}_ibc_bytes), {prefix}_ibc_hash, {prefix}_abi_version, {prefix}_fns, {prefix}_num_fns, &hooks);"
            );
            let _ = writeln!(out, "}}");
        } else {
            let _ = writeln!(out, "int main(void) {{");
            let _ = writeln!(
                out,
                "    return ibex_aot_main({prefix}_ibc_bytes, sizeof({prefix}_ibc_bytes), {prefix}_ibc_hash, {prefix}_abi_version, {prefix}_fns, {prefix}_num_fns);"
            );
            let _ = writeln!(out, "}}");
        }
    }
}

/// Transpile a verified `.ibc` module into a complete standalone GNU C11 translation unit.
pub fn emit_c_module(ibc_bytes: &[u8]) -> Result<String, String> {
    emit_c_module_with_options(ibc_bytes, &EmitOptions::default())
}

/// Transpile a verified `.ibc` module into GNU C11 with custom emission options.
pub fn emit_c_module_with_options(ibc_bytes: &[u8], opts: &EmitOptions) -> Result<String, String> {
    let prep = prepare_module(ibc_bytes, opts)?;
    emit_single_tu(ibc_bytes, &prep, opts)
}

fn emit_single_tu(ibc_bytes: &[u8], prep: &PreparedModule<'_>, opts: &EmitOptions) -> Result<String, String> {
    let prefix = &opts.symbol_prefix;
    let has_dispatch_leaves = !prep.dispatch_leaves.is_empty();
    let mut out = String::with_capacity(ibc_bytes.len() * 16 + 16_384);
    let _ = writeln!(out, "/* Generated by ibex-aot — do not edit */");
    let _ = writeln!(out, "/* .ibc bytes: {}, functions: {}, fnv1a64: 0x{:016x} */", ibc_bytes.len(), prep.nf, prep.hash);
    let _ = writeln!(out, "#ifndef IBEX_AOT_FN_LINK\n#define IBEX_AOT_FN_LINK static\n#endif");
    let _ = writeln!(out, "#ifndef IBEX_AOT_LEAF_LINK\n#define IBEX_AOT_LEAF_LINK static\n#endif");
    let _ = writeln!(out, "#ifndef IBEX_AOT_FL_INLINE\n#define IBEX_AOT_FL_INLINE static __attribute__((always_inline)) inline\n#endif");
    emit_preamble(&mut out, prefix, opts.embed_abi_header);

    for id in 0..prep.nf {
        if prep.compiled[id as usize] {
            let _ = writeln!(out, "static int32_t {prefix}_fn_{id}(VmState *vm, CallFrame *fp, uint64_t *out_ret);");
        }
    }
    if has_dispatch_leaves {
        let max_leaf = prep.dispatch_leaves.iter().copied().max().unwrap_or(0) + 1;
        emit_leaf_bits_def(&mut out, prefix, &prep.dispatch_leaves, "static");
        let _ = writeln!(out, "#define {prefix}_IS_LEAF(fid) ((fid) < {max_leaf}u && (({prefix}_leaf_bits[(fid) >> 6] >> ((fid) & 63u)) & UINT64_C(1)))");
        let _ = writeln!(out, "static int {prefix}_dispatch_fast_leaf(VmState *vm, uint8_t *cage, uint32_t cfid, uint32_t cl_off, uint64_t tv, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t *out_ret);");
    }
    let has_dispatch_ctors = !prep.dispatch_ctors.is_empty();
    fast_leaf::emit_fast_ctor_decls(&mut out, prefix, &prep.dispatch_ctors, false);
    if prep.numeric_twins.iter().any(|t| t.is_some()) {
        direct_call::emit_numeric_twin_ctx_typedef(&mut out, prefix);
    }
    for twin in prep.numeric_twins.iter().flatten() {
        direct_call::emit_numeric_twin_decl(&mut out, twin, prefix);
    }
    out.push('\n');
    emit_ic::emit_cold_ic_helpers(&mut out, prefix, has_dispatch_leaves, has_dispatch_ctors);
    for &(lid, _, ib) in &prep.num_leaves {
        if let Some(fa) = prep.analyses[lid as usize].as_ref() {
            loop_opt_call::emit_pure_numeric_leaf(&mut out, &prep.view, fa, prefix);
            if ib.is_some() {
                loop_opt_call::emit_pure_int_leaf(&mut out, &prep.view, fa, prefix);
            }
        }
    }
    for twin in prep.numeric_twins.iter().flatten() {
        if let Some(fa) = prep.analyses[twin.fn_id as usize].as_ref() {
            direct_call::emit_numeric_twin_fn(&mut out, &prep.view, fa, twin, prefix);
        }
    }
    for &lid in &prep.dispatch_leaves {
        if let Some(fa) = prep.analyses[lid as usize].as_ref() {
            fast_leaf::emit_fast_leaf_helper(&mut out, &prep.view, fa, prefix);
        }
    }
    if has_dispatch_leaves {
        fast_leaf::emit_fast_leaf_dispatcher(&mut out, prefix, &prep.dispatch_leaves);
    }
    for &cid in &prep.dispatch_ctors {
        if let Some(fa) = prep.analyses[cid as usize].as_ref() {
            fast_leaf::emit_fast_ctor_helper(&mut out, &prep.view, fa, prefix);
        }
    }
    if has_dispatch_ctors {
        fast_leaf::emit_fast_ctor_dispatcher(&mut out, prefix, &prep.dispatch_ctors);
    }
    let selective_mode =
        opts.compile_mask.is_some() && prep.compiled_fns.len().saturating_mul(2) <= prep.nf as usize;
    let call_hints = emit::ModuleCallHints {
        compiled_fns: &prep.compiled_fns,
        dispatch_leaf_set: &prep.dispatch_leaf_set,
        dispatch_ctor_set: &prep.dispatch_ctor_set,
        unique_fn_by_name: &prep.unique_fn_by_name,
        unique_ctor_by_name: &prep.unique_ctor_by_name,
        upval_fn_hints: &prep.upval_fn_hints,
        num_leaves: &prep.num_leaves,
        numeric_twins: &prep.numeric_twins,
        selective_mode,
    };
    let active_fb = opts
        .pgo_feedback
        .as_deref()
        .filter(|fb| fb.matches_hash(prep.hash));
    for fa in prep.analyses.iter().flatten() {
        emit::emit_function(
            &mut out,
            &prep.view,
            fa,
            prefix,
            &prep.inline_leaves,
            has_dispatch_leaves,
            &call_hints,
            active_fb,
        );
    }
    emit_module_footer(&mut out, ibc_bytes, prep, opts);
    Ok(out)
}

#[derive(Clone, Debug, Default)]
pub struct CompileAotOptions {
    /// Path to `libibex_aot_rt.a`. If `None`, searches `IBEX_AOT_RT_LIB` and adjacent build dirs.
    pub rt_lib_path: Option<PathBuf>,
    /// Optional path to keep the generated `.c` source file.
    pub emit_c_path: Option<PathBuf>,
    /// Enable Clang UBSan (`-fsanitize=undefined -fsanitize-trap=undefined`).
    pub ubsan: bool,
    /// Compiler binary (defaults to `clang`).
    pub cc: Option<String>,
    /// Optional target CPU (`-mcpu=<cpu>` on arm64, `-march=<cpu>` on x86-64).
    pub target_cpu: Option<String>,
    /// Optimize standalone AOT binary for size (`-Os`, prefer `release-size` runtime, strip output).
    ///
    /// @ref LLP 0021.003#2-settled-scope-reduced-option-1a — release-size AOT runtime option
    pub optimize_size: bool,
    /// Disable content-addressed `.ibx.ts` leaf caching (`--no-cache`, `LLP 0026.003` §2.2).
    pub no_cache: bool,
}

/// Prefer `pgo-release/libibex_aot_rt.a` over `release/libibex_aot_rt.a` only when it exists and
/// is at least as fresh (so a newer non-PGO rebuild is never shadowed by a stale PGO archive).
fn pick_fresh_rt_pair(pgo: PathBuf, rel: PathBuf) -> Option<PathBuf> {
    match (pgo.is_file(), rel.is_file()) {
        (true, true) => {
            let pgo_mt = std::fs::metadata(&pgo).and_then(|m| m.modified()).ok();
            let rel_mt = std::fs::metadata(&rel).and_then(|m| m.modified()).ok();
            if pgo_mt >= rel_mt { Some(pgo) } else { Some(rel) }
        }
        (true, false) => Some(pgo),
        (false, true) => Some(rel),
        (false, false) => None,
    }
}

/// Cargo static library filename for the host AOT runtime.
#[cfg(target_env = "msvc")]
pub const AOT_RT_LIB_NAME: &str = "ibex_aot_rt.lib";
#[cfg(not(target_env = "msvc"))]
pub const AOT_RT_LIB_NAME: &str = "libibex_aot_rt.a";

/// Locate the runtime from env var or relative to current executable / workspace target dirs.
pub fn find_aot_rt_lib() -> Option<PathBuf> {
    find_aot_rt_lib_with_size(false)
}

/// Locate the runtime, preferring `release-size` when `optimize_size == true`.
pub fn find_aot_rt_lib_with_size(optimize_size: bool) -> Option<PathBuf> {
    if let Ok(p) = std::env::var("IBEX_AOT_RT_LIB") {
        let pb = PathBuf::from(p);
        if pb.is_file() {
            return Some(pb);
        }
    }
    if optimize_size {
        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
            && let Some(p1) = dir.parent()
        {
            let c1 = p1.join("release-size").join(AOT_RT_LIB_NAME);
            if c1.is_file() {
                return Some(c1);
            }
            if let Some(p2) = p1.parent() {
                let c2 = p2.join("release-size").join(AOT_RT_LIB_NAME);
                if c2.is_file() {
                    return Some(c2);
                }
            }
        }
        let ws = PathBuf::from("target/release-size").join(AOT_RT_LIB_NAME);
        if ws.is_file() {
            return Some(ws);
        }
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        if let Some(p1) = dir.parent() {
            if let Some(p) = pick_fresh_rt_pair(
                p1.join("pgo-release").join(AOT_RT_LIB_NAME),
                p1.join("release").join(AOT_RT_LIB_NAME),
            ) {
                return Some(p);
            }
            if let Some(p2) = p1.parent()
                && let Some(p) = pick_fresh_rt_pair(
                    p2.join("pgo-release").join(AOT_RT_LIB_NAME),
                    p2.join("release").join(AOT_RT_LIB_NAME),
                )
            {
                return Some(p);
            }
        }
        let adj = dir.join(AOT_RT_LIB_NAME);
        if adj.is_file() {
            return Some(adj);
        }
        if let Some(p1) = dir.parent() {
            let debug = p1.join("debug").join(AOT_RT_LIB_NAME);
            for c in [p1.join(AOT_RT_LIB_NAME), debug] {
                if c.is_file() {
                    return Some(c);
                }
            }
            if let Some(p2) = p1.parent() {
                let c = p2.join("debug").join(AOT_RT_LIB_NAME);
                if c.is_file() {
                    return Some(c);
                }
            }
        }
    }
    if let Some(p) = pick_fresh_rt_pair(
        PathBuf::from("target/pgo-release").join(AOT_RT_LIB_NAME),
        PathBuf::from("target/release").join(AOT_RT_LIB_NAME),
    ) {
        return Some(p);
    }
    let dbg = PathBuf::from("target/debug").join(AOT_RT_LIB_NAME);
    dbg.is_file().then_some(dbg)
}

/// Compile an `.ibc` module via GNU C11 + Clang (`-O3 -ffp-contract=off -fno-fast-math`)
/// linked against `libibex_aot_rt.a` into a standalone native executable at `output`.
pub fn compile_aot_binary(
    ibc_bytes: &[u8],
    output: &Path,
    opts: &CompileAotOptions,
) -> Result<(), String> {
    let emit_opts = EmitOptions {
        trim_subsystems: opts.optimize_size,
        ..EmitOptions::default()
    };
    compile_aot_binary_with_emit(ibc_bytes, output, opts, &emit_opts)
}

pub(crate) struct TempFileGuard(pub(crate) Option<PathBuf>);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(ref p) = self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

pub(crate) fn allocate_unique_temp_path(hash: u64, ext: &str) -> Result<PathBuf, String> {
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let dir = std::env::temp_dir();
    for _ in 0..1024 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("ibex_aot_{pid}_{hash:016x}_{seq}.{ext}"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(_) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "failed to create temporary .{ext} file {}: {e}",
                    candidate.display()
                ));
            }
        }
    }
    Err(format!("failed to allocate unique temporary .{ext} file"))
}

pub(crate) fn create_unique_temp_c(hash: u64, c_src: &str) -> Result<(PathBuf, TempFileGuard), String> {
    static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let dir = std::env::temp_dir();
    for _ in 0..1024 {
        let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = dir.join(format!("ibex_aot_{pid}_{hash:016x}_{seq}.c"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&candidate)
        {
            Ok(mut f) => {
                let guard = TempFileGuard(Some(candidate.clone()));
                f.write_all(c_src.as_bytes())
                    .map_err(|e| format!("failed to write {}: {e}", candidate.display()))?;
                return Ok((candidate, guard));
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "failed to create temp C source {}: {e}",
                    candidate.display()
                ));
            }
        }
    }
    Err("failed to allocate unique temporary C source file".to_owned())
}

pub(crate) fn configure_cc_common(cmd: &mut Command, opts: &CompileAotOptions) {
    // @ref LLP 0007.024#22--o2-default-aot-optimization-level-cratesibex-aotsrclibrs — -O2 beats -O3 on speed, .text size, and compile time
    // UBSan verification builds compile at -O0 to avoid quadratic RAGreedy/UBSan compile blowup.
    cmd.arg("-std=gnu11")
        .arg(if opts.ubsan {
            "-O0"
        } else if opts.optimize_size {
            "-Os"
        } else {
            "-O2"
        })
        .arg("-ffp-contract=off")
        .arg("-fno-fast-math")
        .arg("-fno-unwind-tables")
        .arg("-fno-asynchronous-unwind-tables")
        .arg("-ffunction-sections")
        .arg("-fdata-sections")
        .arg("-Wall")
        .arg("-Wextra")
        .arg("-Wno-unused-label")
        .arg("-Wno-unused-variable")
        .arg("-Wno-unused-but-set-variable")
        .arg("-Wno-unused-parameter")
        .arg("-Wno-unused-function");
    if opts.ubsan {
        cmd.arg("-fsanitize=undefined")
            .arg("-fsanitize-trap=undefined");
    }
    // Apple clang outlines repeated machine code on arm64 even at -O2, which puts extra calls on
    // hot paths: V8-v7 Crypto and EarleyBoyer lose about 25%.
    #[cfg(all(target_arch = "aarch64", target_vendor = "apple"))]
    if !opts.optimize_size && opts.cc.as_deref().is_none_or(|cc| !cc.contains("gcc")) {
        cmd.arg("-mno-outline");
    }
    if let Some(ref cpu) = opts.target_cpu {
        #[cfg(target_arch = "aarch64")]
        cmd.arg(format!("-mcpu={cpu}"));
        #[cfg(any(target_arch = "x86_64", target_arch = "x86"))]
        cmd.arg(format!("-march={cpu}"));
    }
}

/// Compile emitted GNU C11 source to a temporary relocatable `.o` object file (for exact
/// per-function `.text` symbol measurement before linking).
pub(crate) fn compile_c_to_object(
    c_src: &str,
    hash: u64,
    opts: &CompileAotOptions,
) -> Result<(PathBuf, TempFileGuard), String> {
    let (c_path, _c_guard) = create_unique_temp_c(hash, c_src)?;
    let obj_path = allocate_unique_temp_path(hash, "o")?;
    let obj_guard = TempFileGuard(Some(obj_path.clone()));

    let cc = opts.cc.as_deref().unwrap_or("clang");
    let mut cmd = Command::new(cc);
    configure_cc_common(&mut cmd, opts);
    cmd.arg("-c").arg(&c_path).arg("-o").arg(&obj_path);

    let out = cmd
        .output()
        .map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`{cc}` failed ({}):\n{stderr}", out.status));
    }
    Ok((obj_path, obj_guard))
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn create_unique_temp_dir(hash: u64) -> Result<TempDirGuard, String> {
    static DIR_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    let base = std::env::temp_dir();
    for _ in 0..1024 {
        let seq = DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = base.join(format!("ibex_aot_shards_{pid}_{hash:016x}_{seq}"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(TempDirGuard(candidate)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("failed to create temp shard dir {}: {e}", candidate.display())),
        }
    }
    Err("failed to allocate unique temporary shard directory".to_owned())
}

fn compile_aot_sharded(
    ibc_bytes: &[u8],
    prep: &PreparedModule<'_>,
    output: &Path,
    rt_lib: &Path,
    opts: &CompileAotOptions,
    emit_opts: &EmitOptions,
) -> Result<(), String> {
    let prefix = &emit_opts.symbol_prefix;
    let has_dispatch_leaves = !prep.dispatch_leaves.is_empty();
    let dir_guard = create_unique_temp_dir(prep.hash)?;
    let dir = &dir_guard.0;

    // 1. Shared header with ABI + OOL/IC helpers + extern prototypes.
    let mut hdr = String::with_capacity(64 * 1024);
    let _ = writeln!(hdr, "#pragma once");
    let _ = writeln!(hdr, "#define IBEX_AOT_FN_LINK __attribute__((visibility(\"hidden\")))");
    let _ = writeln!(hdr, "#define IBEX_AOT_LEAF_LINK __attribute__((visibility(\"hidden\")))");
    let _ = writeln!(hdr, "#define IBEX_AOT_FL_INLINE static __attribute__((always_inline)) inline");
    emit_preamble(&mut hdr, prefix, emit_opts.embed_abi_header);
    for id in 0..prep.nf {
        if prep.compiled[id as usize] {
            let _ = writeln!(hdr, "extern __attribute__((visibility(\"hidden\"))) int32_t {prefix}_fn_{id}(VmState *vm, CallFrame *fp, uint64_t *out_ret);");
        }
    }
    let inline_set: std::collections::BTreeSet<u32> = prep
        .inline_leaves
        .iter()
        .copied()
        .filter(|&lid| {
            prep.analyses[lid as usize]
                .as_ref()
                .is_some_and(fast_leaf::is_always_inline_leaf)
        })
        .collect();
    if has_dispatch_leaves {
        let max_leaf = prep.dispatch_leaves.iter().copied().max().unwrap_or(0) + 1;
        let nwords = (max_leaf as usize).div_ceil(64);
        let _ = writeln!(hdr, "extern __attribute__((visibility(\"hidden\"))) const uint64_t {prefix}_leaf_bits[{nwords}];");
        let _ = writeln!(hdr, "#define {prefix}_IS_LEAF(fid) ((fid) < {max_leaf}u && (({prefix}_leaf_bits[(fid) >> 6] >> ((fid) & 63u)) & UINT64_C(1)))");
        let _ = writeln!(hdr, "extern __attribute__((visibility(\"hidden\"))) int {prefix}_dispatch_fast_leaf(VmState *vm, uint8_t *cage, uint32_t cfid, uint32_t cl_off, uint64_t tv, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t *out_ret);");
        for &lid in &prep.dispatch_leaves {
            if !inline_set.contains(&lid) {
                let _ = writeln!(hdr, "extern __attribute__((visibility(\"hidden\"))) int {prefix}_fast_leaf_{lid}(VmState *vm, uint8_t *cage, uint32_t cl_off, Pic4 *ics, uint64_t this_v, uint64_t a0, uint64_t a1, uint64_t a2, uint64_t *out_ret);");
            }
        }
    }
    let has_dispatch_ctors = !prep.dispatch_ctors.is_empty();
    fast_leaf::emit_fast_ctor_decls(&mut hdr, prefix, &prep.dispatch_ctors, true);
    if prep.numeric_twins.iter().any(|t| t.is_some()) {
        direct_call::emit_numeric_twin_ctx_typedef(&mut hdr, prefix);
    }
    emit_ic::emit_cold_ic_helpers(&mut hdr, prefix, has_dispatch_leaves, has_dispatch_ctors);
    for &(lid, _, ib) in &prep.num_leaves {
        if let Some(fa) = prep.analyses[lid as usize].as_ref() {
            loop_opt_call::emit_pure_numeric_leaf(&mut hdr, &prep.view, fa, prefix);
            if ib.is_some() {
                loop_opt_call::emit_pure_int_leaf(&mut hdr, &prep.view, fa, prefix);
            }
        }
    }
    for &lid in &inline_set {
        if let Some(fa) = prep.analyses[lid as usize].as_ref() {
            fast_leaf::emit_fast_leaf_helper(&mut hdr, &prep.view, fa, prefix);
        }
    }
    std::fs::write(dir.join("ibex_aot_shared.h"), &hdr)
        .map_err(|e| format!("failed to write shared shard header: {e}"))?;

    // 2. Entry/dispatch shard: fast-leaf table + function table + embedded .ibc + main().
    let mut entry_c = String::with_capacity(ibc_bytes.len() * 6 + 8192);
    let _ = writeln!(entry_c, "#include \"ibex_aot_shared.h\"");
    let _ = writeln!(entry_c, "#undef IBEX_AOT_FL_INLINE\n#define IBEX_AOT_FL_INLINE IBEX_AOT_LEAF_LINK __attribute__((unused))\n");
    if has_dispatch_leaves {
        emit_leaf_bits_def(&mut entry_c, prefix, &prep.dispatch_leaves, "IBEX_AOT_LEAF_LINK");
        for &lid in &prep.dispatch_leaves {
            if !inline_set.contains(&lid)
                && let Some(fa) = prep.analyses[lid as usize].as_ref()
            {
                fast_leaf::emit_fast_leaf_helper(&mut entry_c, &prep.view, fa, prefix);
            }
        }
        fast_leaf::emit_fast_leaf_dispatcher(&mut entry_c, prefix, &prep.dispatch_leaves);
    }
    if has_dispatch_ctors {
        fast_leaf::emit_ctor_bits_def(&mut entry_c, prefix, &prep.dispatch_ctors, "IBEX_AOT_LEAF_LINK");
        for &cid in &prep.dispatch_ctors {
            if let Some(fa) = prep.analyses[cid as usize].as_ref() {
                fast_leaf::emit_fast_ctor_helper(&mut entry_c, &prep.view, fa, prefix);
            }
        }
        fast_leaf::emit_fast_ctor_dispatcher(&mut entry_c, prefix, &prep.dispatch_ctors);
    }
    emit_module_footer(&mut entry_c, ibc_bytes, prep, emit_opts);
    let mut shard_files: Vec<(PathBuf, PathBuf)> = Vec::new();
    let entry_c_path = dir.join("shard_entry.c");
    let entry_o_path = dir.join("shard_entry.o");
    std::fs::write(&entry_c_path, &entry_c)
        .map_err(|e| format!("failed to write {}: {e}", entry_c_path.display()))?;
    shard_files.push((entry_c_path, entry_o_path));

    // 3. Partition compiled functions into K contiguous `fn_id` ranges balanced by bytecode size
    //    (preserves class/parser I-cache locality while parallelizing `clang -c`).
    let max_threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
    let n_shards = (prep.compiled_fns.len() / 48).clamp(1, max_threads);
    let ordered_fns: Vec<&analyze::FuncAnalysis> = prep.analyses.iter().flatten().collect();
    let total_weight: u64 = ordered_fns.iter().map(|fa| (fa.meta.code_len as u64).max(16)).sum();
    let target_per_shard = total_weight.div_ceil(n_shards as u64).max(1);
    let mut buckets: Vec<Vec<&analyze::FuncAnalysis>> = vec![Vec::new(); n_shards];
    let mut cur_shard = 0usize;
    let mut cur_weight = 0u64;
    for fa in ordered_fns {
        let w = (fa.meta.code_len as u64).max(16);
        if cur_shard + 1 < n_shards && !buckets[cur_shard].is_empty() && cur_weight + w / 2 > target_per_shard {
            cur_shard += 1;
            cur_weight = 0;
        }
        buckets[cur_shard].push(fa);
        cur_weight += w;
    }
    let selective_mode = emit_opts.compile_mask.is_some()
        && prep.compiled_fns.len().saturating_mul(2) <= prep.nf as usize;
    let call_hints = emit::ModuleCallHints {
        compiled_fns: &prep.compiled_fns,
        dispatch_leaf_set: &prep.dispatch_leaf_set,
        dispatch_ctor_set: &prep.dispatch_ctor_set,
        unique_fn_by_name: &prep.unique_fn_by_name,
        unique_ctor_by_name: &prep.unique_ctor_by_name,
        upval_fn_hints: &prep.upval_fn_hints,
        num_leaves: &prep.num_leaves,
        numeric_twins: &prep.numeric_twins,
        selective_mode,
    };
    let active_fb = emit_opts
        .pgo_feedback
        .as_deref()
        .filter(|fb| fb.matches_hash(prep.hash));
    for (si, fns) in buckets.into_iter().enumerate() {
        if fns.is_empty() {
            continue;
        }
        let mut sc = String::with_capacity(64 * 1024);
        let _ = writeln!(sc, "#include \"ibex_aot_shared.h\"\n");
        for fa in &fns {
            if let Some(Some(twin)) = prep.numeric_twins.get(fa.fn_id as usize) {
                direct_call::emit_numeric_twin_decl(&mut sc, twin, prefix);
                direct_call::emit_numeric_twin_fn(&mut sc, &prep.view, fa, twin, prefix);
            }
        }
        for fa in fns {
            emit::emit_function(
                &mut sc,
                &prep.view,
                fa,
                prefix,
                &prep.inline_leaves,
                has_dispatch_leaves,
                &call_hints,
                active_fb,
            );
        }
        let cp = dir.join(format!("shard_{si}.c"));
        let op = dir.join(format!("shard_{si}.o"));
        std::fs::write(&cp, &sc)
            .map_err(|e| format!("failed to write {}: {e}", cp.display()))?;
        shard_files.push((cp, op));
    }

    // 4. Compile all shards concurrently with `clang -c`.
    let cc = opts.cc.as_deref().unwrap_or("clang");
    let first_err: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    std::thread::scope(|scope| {
        for (cp, op) in &shard_files {
            let err_ref = &first_err;
            scope.spawn(move || {
                let mut cmd = Command::new(cc);
                configure_cc_common(&mut cmd, opts);
                cmd.arg("-I").arg(dir).arg("-c").arg(cp).arg("-o").arg(op);
                match cmd.output() {
                    Ok(out) if out.status.success() => {}
                    Ok(out) => {
                        let stderr = String::from_utf8_lossy(&out.stderr);
                        let mut g = err_ref.lock().unwrap();
                        if g.is_none() {
                            *g = Some(format!("`{cc}` failed on {} ({}):\n{stderr}", cp.display(), out.status));
                        }
                    }
                    Err(e) => {
                        let mut g = err_ref.lock().unwrap();
                        if g.is_none() {
                            *g = Some(format!("failed to invoke `{cc}`: {e}"));
                        }
                    }
                }
            });
        }
    });
    if let Some(err) = first_err.into_inner().unwrap() {
        return Err(err);
    }

    // 5. Link all shard `.o` files + `libibex_aot_rt.a` into `output` atomically.
    let (tmp_out, mut tmp_guard) = create_unique_sibling_temp(output)?;
    let safe_rt = cc_safe_path(rt_lib);
    let safe_tmp = cc_safe_path(&tmp_out);
    let mut cmd = Command::new(cc);
    if opts.ubsan {
        cmd.arg("-fsanitize=undefined").arg("-fsanitize-trap=undefined");
    }
    for (_, op) in &shard_files {
        cmd.arg(cc_safe_path(op));
    }
    cmd.arg(&safe_rt).arg("-o").arg(&safe_tmp);
    #[cfg(target_env = "msvc")]
    crate::leaf_link::link_msvc_runtime(&mut cmd);
    #[cfg(target_os = "linux")]
    {
        cmd.arg("-Wl,--gc-sections");
        if !opts.ubsan {
            cmd.arg("-s");
        }
        cmd.args(["-lm", "-ldl", "-lpthread"]);
    }
    #[cfg(target_os = "macos")]
    {
        cmd.arg("-Wl,-dead_strip");
        cmd.args(["-lm", "-lpthread"]);
        // Standalone AOT runtime with `+net` links `rustls-platform-verifier` / `security-framework`.
        if rt_lib
            .file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|n| n.contains("standalone"))
        {
            cmd.args(["-framework", "CoreFoundation", "-framework", "Security"]);
        }
    }
    let out = cmd.output().map_err(|e| format!("failed to invoke `{cc}`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`{cc}` link failed ({}):\n{stderr}", out.status));
    }
    #[cfg(target_os = "macos")]
    if opts.optimize_size && !opts.ubsan {
        let _ = Command::new("strip").arg("-x").arg(&safe_tmp).status();
    }
    std::fs::rename(&tmp_out, output)
        .map_err(|e| format!("failed to rename AOT binary to {}: {e}", output.display()))?;
    tmp_guard.0 = None;
    Ok(())
}

/// Compile an `.ibc` module to a standalone native executable with custom `EmitOptions`
/// (e.g. `compile_mask` for mixed-mode AOT + interpreted execution).
pub fn compile_aot_binary_with_emit(
    ibc_bytes: &[u8],
    output: &Path,
    opts: &CompileAotOptions,
    emit_opts: &EmitOptions,
) -> Result<(), String> {
    let prep = prepare_module(ibc_bytes, emit_opts)?;
    let rt_lib = opts
        .rt_lib_path
        .clone()
        .or_else(|| find_aot_rt_lib_with_size(opts.optimize_size))
        .ok_or_else(|| {
            "cannot locate the ibex-aot-rt static library (build with `cargo build --release -p ibex-aot-rt` or set IBEX_AOT_RT_LIB)".to_owned()
        })?;

    if prep.compiled_fns.len() > 64
        && opts.emit_c_path.is_none()
        && std::thread::available_parallelism().map_or(4, |n| n.get()) > 1
    {
        return compile_aot_sharded(ibc_bytes, &prep, output, &rt_lib, opts, emit_opts);
    }

    let c_src = emit_single_tu(ibc_bytes, &prep, emit_opts)?;
    link_c_with_runtime(&c_src, prep.hash, output, &rt_lib, opts)
}

pub(crate) fn cc_safe_path(p: &Path) -> PathBuf {
    if p.is_relative() {
        let b = p.as_os_str().as_encoded_bytes();
        if b.starts_with(b"-") || b.starts_with(b"@") {
            return PathBuf::from(".").join(p);
        }
    }
    p.to_path_buf()
}

pub(crate) fn create_unique_sibling_temp(output: &Path) -> Result<(PathBuf, TempFileGuard), String> {
    if output.is_dir() {
        return Err(format!("output path {} is a directory", output.display()));
    }
    let file_name = output
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| !n.is_empty())
        .ok_or_else(|| format!("invalid output path {}", output.display()))?;
    let parent = output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    static OUT_SEQ: AtomicU64 = AtomicU64::new(0);
    let pid = std::process::id();
    for _ in 0..1024 {
        let seq = OUT_SEQ.fetch_add(1, Ordering::Relaxed);
        let candidate = parent.join(format!(".{file_name}.aot.tmp-{pid}-{seq}"));
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(_) => return Ok((candidate.clone(), TempFileGuard(Some(candidate)))),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(format!(
                    "failed to create temporary output {}: {e}",
                    candidate.display()
                ));
            }
        }
    }
    Err(format!(
        "failed to allocate unique temporary output next to {}",
        output.display()
    ))
}

/// Link emitted GNU C11 source with a staticlib AOT runtime (`libibex_aot_rt.a` or
/// `libibex_standalone_aot_rt.a`) into `output` atomically (`LLP 0022`).
///
/// @ref LLP 0022#22-in-process-ibex-run-fixed-stub-lookup-and-shared-aot-linker — shared AOT linker
pub fn link_c_with_runtime(
    c_src: &str,
    hash: u64,
    output: &Path,
    rt_lib: &Path,
    opts: &CompileAotOptions,
) -> Result<(), String> {
    link_c_with_runtime_and_ibx_leaves(c_src, &[], hash, output, rt_lib, opts)
}

/// Same as [`link_c_with_runtime`], additionally compiling each `.ibx.ts` leaf C11 source as its
/// own strict ISO C11 object file (`-std=c11 -O3 -ffp-contract=off -fno-fast-math -fno-math-errno`)
/// and linking all leaf `.o` files into `output` atomically (`LLP 0020.027 §3.3` & `LLP 0026.003`).
///
/// @ref LLP 0020.027#33-aot-runtime--multi-tu-certified-clang-link-ibex-standalone-aot-rt--ibex-aot — certified multi-TU leaf link
pub fn link_c_with_runtime_and_ibx_leaves(
    c_src: &str,
    ibx_leaves: &[(&str, &str)],
    hash: u64,
    output: &Path,
    rt_lib: &Path,
    opts: &CompileAotOptions,
) -> Result<(), String> {
    link_driver_and_objs_with_ibx_leaves(c_src, false, None, ibx_leaves, hash, output, rt_lib, opts)
}

/// Measure per-function `.text` symbol sizes for `candidate_mask` in parallel across CPU cores
/// by partitioning candidates (balanced by bytecode size) into independent shard `.o` compiles.
/// Returns `total_text_bytes = u64::MAX` so callers always verify the final packed set in a single `.o`.
pub(crate) fn measure_candidate_fn_sizes_parallel(
    ibc_bytes: &[u8],
    compile_opts: &CompileAotOptions,
    base_emit: &EmitOptions,
    candidate_mask: &[bool],
    fn_code_lens: &[u64],
) -> Result<select::MeasuredObjectText, String> {
    let mut active: Vec<usize> = candidate_mask
        .iter()
        .enumerate()
        .filter_map(|(i, &b)| b.then_some(i))
        .collect();
    // Sort largest-first and deal snake-style across shards to balance Clang compile time.
    active.sort_by(|&a, &b| fn_code_lens[b].cmp(&fn_code_lens[a]).then_with(|| a.cmp(&b)));
    let max_threads = std::thread::available_parallelism()
        .map_or(2, |n| n.get())
        .clamp(2, 8);
    let n_shards = (active.len().div_ceil(4)).clamp(2, max_threads).min(active.len());
    let nf = candidate_mask.len();
    let mut shard_masks = vec![vec![false; nf]; n_shards];
    for (idx, &fn_id) in active.iter().enumerate() {
        let round = idx / n_shards;
        let rem = idx % n_shards;
        let shard = if round.is_multiple_of(2) { rem } else { n_shards - 1 - rem };
        shard_masks[shard][fn_id] = true;
    }
    let results: Vec<std::sync::Mutex<Option<Result<select::MeasuredObjectText, String>>>> =
        (0..n_shards).map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for (si, mask) in shard_masks.into_iter().enumerate() {
            let slot = &results[si];
            scope.spawn(move || {
                let mut emit = base_emit.clone();
                emit.emit_main = false;
                emit.compile_mask = Some(mask);
                let res = select::measure_aot_object_text(ibc_bytes, compile_opts, &emit);
                *slot.lock().unwrap() = Some(res);
            });
        }
    });
    let mut merged = select::MeasuredObjectText {
        fn_sizes: std::collections::BTreeMap::new(),
        other_text_bytes: 0,
        total_text_bytes: u64::MAX,
    };
    for slot in results {
        let m = slot.into_inner().unwrap().unwrap()?;
        merged.fn_sizes.extend(m.fn_sizes);
    }
    Ok(merged)
}

/// Plan selective AOT (with optional manifest + absolute `__TEXT` KiB cap), compile the
/// final standalone binary, and return the exact measured [`AotTextReport`].
///
/// @ref LLP 0005.006#1-selective-aot-cli-per-function-text-report--absolute-__text-cap — selective AOT build
pub fn compile_selective_aot_binary(
    ibc_bytes: &[u8],
    output: &Path,
    opts: &CompileAotOptions,
    manifest: Option<&SelectionManifest>,
    text_budget_kb: Option<u64>,
) -> Result<AotTextReport, String> {
    let base_emit = EmitOptions {
        trim_subsystems: opts.optimize_size,
        ..EmitOptions::default()
    };
    compile_selective_aot_binary_with_emit(ibc_bytes, output, opts, &base_emit, manifest, text_budget_kb)
}

/// Plan and compile selective AOT with custom base [`EmitOptions`] (e.g. offline PGO feedback).
pub fn compile_selective_aot_binary_with_emit(
    ibc_bytes: &[u8],
    output: &Path,
    opts: &CompileAotOptions,
    base_emit: &EmitOptions,
    manifest: Option<&SelectionManifest>,
    text_budget_kb: Option<u64>,
) -> Result<AotTextReport, String> {
    let report = plan_selective_aot(ibc_bytes, manifest, text_budget_kb, opts, base_emit)?;
    let emit_opts = EmitOptions {
        compile_mask: Some(report.compile_mask.clone()),
        ..base_emit.clone()
    };
    compile_aot_binary_with_emit(ibc_bytes, output, opts, &emit_opts)?;
    Ok(report)
}

#[cfg(test)]
mod aot_inline_and_selective_tests {
    use super::*;

    #[test]
    fn get_upval_load_cell_and_unpack_sv_are_always_inlined() {
        // Large loopless closure body (>512B bytecode -> triggers `use_ool_helpers = true`)
        // reading a mutable captured variable (`GetUpval` + `LoadCell`).
        let mut src = String::from("let captured = 1;\nfunction big(o) {\n  let s = captured;\n");
        for i in 0..40 {
            src.push_str(&format!("  s += o.p{i} + captured;\n"));
        }
        src.push_str("  return s;\n}\ncaptured = 2;\nbig({");
        for i in 0..40 {
            src.push_str(&format!("p{i}:{i},"));
        }
        src.push_str("});\n");

        let ibc = ibex_compile::compile_source(&src, &ibex_compile::CompileOptions::default())
            .expect("compile_source failed");
        let c_src = emit_c_module_with_options(&ibc, &EmitOptions::default())
            .expect("emit_c_module_with_options failed");
        let body_start = c_src
            .find("IBEX_AOT_FN_LINK int32_t ")
            .or_else(|| c_src.find("IBEX_AOT_FN_LINK __attribute__"))
            .expect("expected at least one emitted AOT function");
        let bodies = &c_src[body_start..];
        assert!(
            !bodies.contains("#define unpack_sv "),
            "unpack_sv must remain inline, never redirected to OOL helper"
        );
        assert!(
            !bodies.contains("_ool_get_upval("),
            "GetUpval must always emit inline memcpy + unpack_sv"
        );
        assert!(
            !bodies.contains("_ool_load_cell("),
            "LoadCell must always emit inline memcpy + unpack_sv"
        );
    }

    #[test]
    fn selective_aot_keeps_inline_pics_on_loopless_hot_fns_in_large_modules() {
        // Build a large module (>96 functions, >128B hot fn) so full-module AOT triggers
        // `large_unselected` compact_ics, while selective AOT (`compile_mask: Some(...)`) keeps
        // inline GetById PICs on selected loopless hot fns.
        let mut src = String::new();
        for i in 0..100 {
            src.push_str(&format!("function pad{i}(x) {{ return x + {i}; }}\n"));
        }
        src.push_str("function hotRead(o) {\n  let s = o.a;\n");
        for i in 0..24 {
            src.push_str(&format!("  s += o.p{i};\n"));
        }
        src.push_str("  return s;\n}\nhotRead({ a: 1 });\n");

        let ibc = ibex_compile::compile_source(&src, &ibex_compile::CompileOptions::default())
            .expect("compile_source failed");
        let view = ibex_bc::verify_module_header(&ibc).expect("verify header");
        assert!(view.header.num_functions > 96);

        let hot_id = (0..view.header.num_functions)
            .find(|&id| {
                view.function_meta(id)
                    .and_then(|m| view.string_entry(m.name_str))
                    .is_some_and(|se| !se.is_two_byte && se.raw == b"hotRead")
            })
            .expect("hotRead fn_id");
        assert!(view.function_meta(hot_id).unwrap().code_len > 128);

        let mut mask = vec![false; view.header.num_functions as usize];
        mask[hot_id as usize] = true;

        let full_c = emit_c_module_with_options(&ibc, &EmitOptions::default()).expect("full emit");
        let sel_c = emit_c_module_with_options(
            &ibc,
            &EmitOptions { compile_mask: Some(mask), ..EmitOptions::default() },
        )
        .expect("selective emit");

        let extract_fn = |c: &str| -> String {
            let sig = format!(
                "IBEX_AOT_FN_LINK int32_t ibex_aot_fn_{hot_id}(VmState *vm, CallFrame *fp, uint64_t *out_ret) {{"
            );
            let start = c.find(&sig).expect("fn body");
            let rest = &c[start..];
            let body = &rest[sig.len()..];
            let end = body
                .find("\nIBEX_AOT_FN_LINK ")
                .or_else(|| body.find("\nstatic const IbexAotFn "))
                .map_or(rest.len(), |i| sig.len() + i);
            rest[..end].to_string()
        };

        let full_body = extract_fn(&full_c);
        let sel_body = extract_fn(&sel_c);
        assert!(
            full_body.contains("#define inline_truthy") && !full_body.contains("_cse_hdr_0"),
            "full-module AOT should still use compact_ics/OOL on unselected fns when num_functions > 96 and code_len > 128"
        );
        assert!(
            !sel_body.contains("#define inline_truthy") && sel_body.contains("_cse_hdr_0"),
            "selective AOT must NOT force compact_ics/OOL on selected loopless hot fns"
        );
    }
}
