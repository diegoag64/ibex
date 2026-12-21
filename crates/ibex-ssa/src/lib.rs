//! `ibex-ssa` — Shared pure-Rust Speculative CFG-SSA Compiler Core (`LLP 0029`).
//!
//! Compiles verified `.ibc` bytecode + `FeedbackSnapshot` through one unified CFG-SSA pipeline:
//!   `build -> rules -> prove/opt -> [sink] -> lir -> check -> arch/{x86_64, aarch64}`
//!
//! Drives **two** thin output backends over the exact same IR, optimizer, and verifier:
//! - **Arm A (`driver_obj`):** Zero-Clang build-time ELF64 / Mach-O `.o` emitter (iOS-legal, 0 ms warmup).
//! - **Arm B (`driver_jit`, `#[cfg(feature = "jit")]`):** Opt-in runtime W^X JIT with live `Pic4`
//!   feedback (`0 B` linked in default/Exact3/iOS builds).

pub mod abi;
pub mod arch;
pub mod build;
pub(crate) mod build_calls;
pub(crate) mod build_cfg;
pub(crate) mod build_inline;
pub(crate) mod build_inline_cfg;
pub(crate) mod build_inline_extra;
pub(crate) mod build_inline_helpers;
pub mod check;
pub mod driver_obj;
pub mod hir;
pub mod lir;
#[cfg(feature = "jit")]
pub(crate) mod osr;
pub mod prove;
pub(crate) mod prove_loops;
pub mod rules;
pub(crate) mod rules_phi;
pub mod sink;
mod slots;
pub mod snapshot;

#[cfg(feature = "jit")]
pub mod driver_jit;

use arch::{CompiledCode, TargetArch};
use build::{BuildConfig, BuildError, build_hir};
use check::{VerifyError, check_hir, check_lir};
use hir::HirFunction;
use ibex_bc::format::ModuleView;
use lir::LirFunction;
use snapshot::FeedbackSnapshot;

#[derive(Clone, Debug)]
pub struct CompileConfig {
    pub target: TargetArch,
    pub build: BuildConfig,
    /// Enable speculative optimization passes (`rules` + `prove`/GVN/LICM).
    pub optimize: bool,
    /// Enable Phase 1B-2 allocation sinking (`sink.rs`).
    pub alloc_sinking: bool,
    /// Permit ARMv8.3 `FJCVTZS` for `ToInt32`. Cross-target object builds can set this explicitly.
    pub aarch64_jscvt: bool,
    /// Always run `check_hir` + `check_lir` symbolic verification (always on in debug builds).
    pub verify_always: bool,
    /// Go-style `-d=clobberdead`: poison `jit_root_stack` slots on return to catch stale root reads.
    pub clobber_dead: bool,
}

impl Default for CompileConfig {
    fn default() -> Self {
        Self {
            target: TargetArch::HOST,
            build: BuildConfig::default(),
            optimize: true,
            alloc_sinking: true,
            aarch64_jscvt: ibex_vm::simd::has_hw_jscvt(),
            verify_always: cfg!(debug_assertions),
            clobber_dead: cfg!(debug_assertions),
        }
    }
}

#[cfg(all(feature = "jit", target_arch = "aarch64"))]
impl CompileConfig {
    // @ref LLP 0029#3.3 — gate both normal and OSR runtime entries on the executing CPU.
    fn host_jscvt(&self) -> bool {
        self.aarch64_jscvt && ibex_vm::simd::has_hw_jscvt()
    }
}

#[derive(Debug)]
pub enum CompileError {
    Build(BuildError),
    Verify(VerifyError),
    Codegen(String),
}

impl core::fmt::Display for CompileError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Build(e) => write!(f, "build: {e:?}"),
            Self::Verify(e) => write!(f, "{e}"),
            Self::Codegen(s) => write!(f, "codegen: {s}"),
        }
    }
}

/// Compile one `.ibc` function through the complete SSA pipeline for the HOST runtime JIT
/// (only emits host-arch machine code so runtime JIT binaries never link dead cross-arch encoders!).
#[cfg(feature = "jit")]
pub fn compile_function_host_detailed(
    view: &ModuleView<'_>,
    fn_id: u32,
    snap: &FeedbackSnapshot,
    cfg: CompileConfig,
) -> Result<(HirFunction, LirFunction, CompiledCode), CompileError> {
    compile_with_vm(view, fn_id, snap, cfg, None)
}

#[cfg(feature = "jit")]
fn compile_with_vm(
    view: &ModuleView<'_>,
    fn_id: u32,
    snap: &FeedbackSnapshot,
    cfg: CompileConfig,
    _live: Option<(&ibex_vm::Vm, u32)>,
) -> Result<(HirFunction, LirFunction, CompiledCode), CompileError> {
    compile_with_layout(view, fn_id, snap, cfg, _live, None)
}

#[cfg(feature = "jit")]
fn compile_with_layout(
    view: &ModuleView<'_>,
    fn_id: u32,
    snap: &FeedbackSnapshot,
    cfg: CompileConfig,
    _live: Option<(&ibex_vm::Vm, u32)>,
    _layout: Option<&mut arch::LayoutSlot>,
) -> Result<(HirFunction, LirFunction, CompiledCode), CompileError> {
    // @ref LLP 0032.003#2.1 — retry a short store-and-scan loop only if
    // the repeated scan can justify admitting the otherwise cold caller.
    let lowered = build_and_opt_lir(view, fn_id, snap, &cfg);
    #[cfg(all(unix, target_arch = "x86_64"))]
    let retry = matches!(lowered, Err(CompileError::Build(BuildError::NotWorthCompiling)))
        && _live.is_some() && !cfg.build.skip_profitability && cfg.optimize
        && arch::x86_64_update::batch::candidate(view, fn_id);
    #[cfg(all(unix, target_arch = "x86_64"))]
    let lowered = if retry {
        let mut trial = cfg.clone();
        trial.build.skip_profitability = true;
        build_and_opt_lir(view, fn_id, snap, &trial)
    } else { lowered };
    let (hir, lir) = lowered?;
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    let lir = {
        let mut lir = lir;
        if let Some((vm, module)) = _live
            && cfg.optimize && snap.live_realm && cfg.build.specialize_pic_shapes && !hir.has_exc_handlers
            && std::env::var_os("IBEX_JIT_NO_ARM_CALL").is_none()
        {
            lir.readers = arch::aarch64::call::readers::plans(vm, module, &hir);
            lir.choice_call = arch::aarch64::call::composition::choice::site(vm, module, &hir);
            if std::env::var_os("IBEX_JIT_NO_COMPOSITE").is_none() {
                // @ref LLP 0032.002#2.4 — recheck the evaluated callee even after
                // unrelated properties have lost their shape specialization.
                lir.pairs = arch::aarch64::call::composition::linked::plans(vm, module, &hir);
                lir.compositions = arch::aarch64::call::composition::plans(vm, module, &hir);
            }
        }
        if let Some((vm, _)) = _live
            && cfg.optimize && cfg.build.specialize_pic_shapes
            && hir.insts.iter().any(|i| !i.dead && matches!(i.op, hir::HirOp::TaggedInstanceOf { .. }))
            && std::env::var_os("IBEX_JIT_NO_ARM_INSTANCE").is_none()
        {
            // @ref LLP 0032.002#2.4 — retain only an index. A collision,
            // replacement or collection still needs all live cache guards.
            lir.instance_row = vm.caches.instanceof_cache.iter()
                .position(|e| e.rhs_props_shape != 0 && e.proto_epoch == vm.state.proto_epoch)
                .and_then(|row| u8::try_from(row).ok());
        }
        if let Some((vm, module)) = _live
            && cfg.optimize && cfg.build.specialize_pic_shapes && cfg.build.despec_pcs.is_empty()
            && !hir.has_exc_handlers && !snap.callee_ic_hints.is_empty()
            && std::env::var_os("IBEX_JIT_NO_ARM_BIT_UPDATE").is_none()
        {
            lir.bit_update = arch::aarch64::fields::BitUpdate::select(vm, module, view, &hir, snap);
        }
        if let Some((vm, module)) = _live
            && cfg.optimize && snap.live_realm && cfg.build.specialize_pic_shapes && cfg.build.despec_pcs.is_empty()
            && !hir.has_exc_handlers && !snap.ic_hints.is_empty()
            && std::env::var_os("IBEX_JIT_NO_FORWARD_CALL").is_none()
        {
            if std::env::var_os("IBEX_JIT_NO_ARM_LINKS").is_none() {
                lir.links = arch::aarch64::forward::Append::select(vm, module, &hir, snap);
            }
            if std::env::var_os("IBEX_JIT_NO_CONDITIONAL_UPDATE").is_none() {
                if std::env::var_os("IBEX_JIT_NO_INDEXED_UPDATE").is_none() {
                    lir.indexed_updates = arch::aarch64::forward::indexed::plans(vm, module, &hir, snap, &cfg);
                }
                lir.selection = arch::aarch64::forward::Selection::select(vm, module, &hir, snap).map(Box::new);
            }
            if std::env::var_os("IBEX_JIT_NO_ARM_RELAY").is_none() && std::env::var_os("IBEX_JIT_NO_ARM_BIT_UPDATE").is_none() {
                lir.relay = arch::aarch64::forward::Relay::select(vm, module, &hir, snap).map(Box::new);
            }
            if std::env::var_os("IBEX_JIT_NO_ARM_MISMATCH").is_none() {
                lir.mismatch = arch::aarch64::call::mismatch::Mismatch::select(vm, module, &hir, snap).map(Box::new);
            }
            lir.delegate = arch::aarch64::forward::Forward::select(vm, module, &hir, snap, &cfg).map(Box::new);
            arch::aarch64::forward::roots::select(vm, module, &hir, snap, &mut lir);
            lir.repeated = arch::aarch64::forward::repeat::select(vm, module, &hir, &lir, &cfg);
            lir.transfer = arch::aarch64::forward::transfer::Transfer::select(vm, module, &hir).map(Box::new);
        }
        lir
    };
    #[cfg(all(unix, target_arch = "x86_64"))]
    let lir = {
        let mut lir = lir;
        if let Some((vm, module)) = _live {
            lir.memory_tags = std::env::var_os("IBEX_JIT_NO_MEMORY_TAGS").is_none();
            lir.defer_ta_cache = std::env::var_os("IBEX_JIT_NO_DEFER_TA").is_none();
            lir.fractional_remainder = hir.insts.iter().any(|i| {
                !i.dead && matches!(i.op, hir::HirOp::F64Bin { op: hir::NumBinOp::Mod, .. })
            }) && std::env::var_os("IBEX_JIT_NO_FRACTIONAL_REMAINDER").is_none();
            lir.box_numeric_fields = cfg.optimize && hir.insts.iter().any(|i| {
                !i.dead && matches!(i.op, hir::HirOp::StoreObjSlot { val, .. }
                    if matches!(hir.inst(val).op, hir::HirOp::BoxF64(_)))
            }) && std::env::var_os("IBEX_JIT_NO_NUMERIC_FIELD_BOX").is_none();
            if cfg.optimize && cfg.build.specialize_pic_shapes {
                lir.cached_method_values = arch::x86_64_method::reads::select(vm, module, &hir);
                lir.returned_smi_add = arch::x86_64_returned::select(vm, module, &hir).map(Box::new);
            }
            // @ref LLP 0032.003#2.1 — retain only shape, slot and function IDs.
            if snap.mono_callees.len() == 1 && cfg.build.specialize_pic_shapes
                && cfg.optimize && cfg.build.despec_pcs.is_empty()
                && let Some(code) = view.function_meta(fn_id).and_then(|m| view.function_code(&m))
                && let Ok(body) = ibex_bc::decode::decode_all(code)
            {
                lir.choice = arch::x86_64_baseline::access::candidate(vm, module, code, &body);
                if let Some(choice) = lir.choice {
                    lir.selected_stores = arch::x86_64_baseline::access::loop_methods::stores::select(vm, module, &hir, &body, choice);
                }
            }
            lir.counter_fill = arch::x86_64_fill::counter::for_caller(vm, view, &hir);
            lir.update = arch::x86_64_update::select(vm, module, &hir, &cfg);
            lir.repeated = arch::x86_64_update::batch::select(vm, module, &hir, &lir, &cfg);
            if retry && lir.repeated.is_none() {
                return Err(CompileError::Build(BuildError::NotWorthCompiling));
            }
            lir.indexed_select = arch::x86_64_update::conditional::branch::select(vm, module, &hir, snap, &cfg);
            if cfg.build.method_loop || lir.update.is_none() {
                lir.loop_methods = arch::x86_64_baseline::access::loop_methods::select(vm, module, &hir, &cfg)
                    .unwrap_or_default();
                if cfg.build.method_loop && lir.loop_methods.is_empty() {
                    return Err(CompileError::Build(BuildError::NotWorthCompiling));
                }
            }
            let predicate = lir.loop_methods.iter().any(|site| site.is_predicate());
            lir.methods = arch::x86_64_method::select(vm, module, &hir, snap, &cfg, predicate);
            (lir.pairs, lir.instances) = arch::x86_64_baseline::access::pairs::select(vm, module, &hir, &cfg);
            lir.record_additions = arch::x86_64_baseline::access::pairs::additions::select(vm, module, &hir, &lir.pairs);
            lir.direct_step = arch::x86_64_baseline::access::pairs::direct::select(vm, module, &hir, &lir, &cfg);
            lir.rest_copy = arch::x86_64_baseline::access::RestCopy::select(vm, module, &hir, &lir);
            lir.record_chains = arch::x86_64_baseline::access::pairs::chains::select(vm, module, &hir, &cfg);
            lir.field_choices = arch::x86_64_method::choices::select(vm, module, &hir, snap, &cfg);
            lir.short_leaves = arch::x86_64_method::short_leaf::select(vm, &hir, &lir.methods);
            lir.conditional = arch::x86_64_method::conditional_update(vm, module, &hir, &lir.methods, &cfg);
            arch::x86_64_method::cache_loop_method(&hir, &mut lir);
            lir.forward = arch::x86_64_method::select_forward(vm, module, &hir, &mut lir, &cfg);
            arch::x86_64_method::add_globals(vm, module, &hir, snap, &cfg, &mut lir.methods);
            lir.lookup_reject = arch::x86_64_dv::paired::reject::select(vm, module, &hir, &lir);
            lir.predicate = arch::x86_64_dv::paired::Predicate::for_caller(vm, module, &hir, &lir);
            lir.leaf_copy = arch::x86_64_dv::paired::leaf::Plan::for_caller(vm, module, &hir, &lir);
            lir.mapper = arch::x86_64_dv::paired::mapper::Plan::for_caller(vm, module, &hir, &lir);
            arch::x86_64_method::add_flag_methods(vm, module, &hir, snap, &cfg, &mut lir);
            // @ref LLP 0032.002#2.2 — reserve unused cases only after direct-prototype planning.
            lir.traversal = arch::x86_64_method::traversal::select(vm, module, &hir, snap, &cfg, &lir.methods);
            arch::x86_64_method::packed_loop::add(vm, module, &hir, snap, &cfg, &mut lir.methods);
            arch::x86_64_method::named_self::add(vm, module, &hir, snap, &cfg, &mut lir.methods);
        }
        lir
    };
    #[cfg(target_arch = "x86_64")]
    let code = arch::x86_64::emit_with_layout(&hir, &lir, _layout)
        .map_err(CompileError::Codegen)?;
    #[cfg(target_arch = "aarch64")]
    let code = arch::aarch64::emit_aarch64(&hir, &lir, cfg.host_jscvt())
        .map_err(CompileError::Codegen)?;
    Ok((hir, lir, code))
}

fn build_and_opt_lir(
    view: &ModuleView<'_>,
    fn_id: u32,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
) -> Result<(HirFunction, LirFunction), CompileError> {
    let mut hir = build_hir(view, fn_id, snap, &cfg.build).map_err(CompileError::Build)?;
    if cfg.verify_always {
        check_hir(&hir).map_err(CompileError::Verify)?;
    }
    let opt_on = cfg.optimize && std::env::var("IBEX_SSA_NO_OPT").as_deref() != Ok("1");
    if opt_on {
        rules::run_rules(&mut hir);
        let inl1 = build_inline::run_post_ssa_leaf_inlining(&mut hir, view, snap);
        // Run 2-way polymorphic callback inlining BEFORE `run_post_ssa_cfg_inlining` so a default-param
        // `upval_closures` fallback (`defaultCompare`) never shadows `snap.param_closures_poly2`!
        let inl3 = build_inline_extra::run_post_ssa_poly2_callback_inlining(&mut hir, view, snap);
        let inl2 = build_inline_cfg::run_post_ssa_cfg_inlining(&mut hir, view, snap, &cfg.build.despec_pcs);
        if inl1 + inl2 + inl3 > 0 {
            rules::run_rules(&mut hir);
        }
    }
    // Evaluate HIR profitability AFTER post-SSA leaf & CFG inlining (so helpers like Delaunator's
    // `_addTriangle` whose 3 `_link` calls inline away to 0 calls pass cleanly!).
    let meta_code_len = view
        .function_meta(fn_id)
        .map_or(0, |m| m.code_len);
    if !cfg.build.skip_profitability
        && !build_cfg::is_hir_worth_compiling(&hir, meta_code_len, hir.num_bc_regs as usize)
    {
        return Err(CompileError::Build(BuildError::NotWorthCompiling));
    }
    let lir = optimize_and_lower_lir(&mut hir, view, snap, cfg)?;
    Ok((hir, lir))
}

/// Shared optimization (`prove`/GVN/LICM/`sink`), LIR register allocation, and verification tail
/// used by both entry compilation and selective loop-header OSR (`osr.rs`).
pub(crate) fn optimize_and_lower_lir(
    hir: &mut HirFunction,
    view: &ModuleView<'_>,
    _snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
) -> Result<LirFunction, CompileError> {
    let opt_on = cfg.optimize && std::env::var("IBEX_SSA_NO_OPT").as_deref() != Ok("1");
    if opt_on && hir.entry_bc_pc != 0 {
        rules::guard_numeric_osr_inputs(hir);
        rules::run_rules(hir);
    }
    // Adaptive pass schedule (`LLP 0032.001` §2.1): loop-free functions skip `prove x2`/LICM/sink!
    let has_loop = hir.blocks.iter().any(|b| match b.term {
        hir::Terminator::Jump { is_backedge, .. } => is_backedge,
        hir::Terminator::Branch { then_backedge, else_backedge, .. } => {
            then_backedge || else_backedge
        }
        _ => false,
    });
    if opt_on {
        if cfg.verify_always {
            check_hir(hir).map_err(CompileError::Verify)?;
        }
        if std::env::var("IBEX_SSA_NO_PROVE").as_deref() != Ok("1") {
            prove::optimize(hir, has_loop);
            if cfg.verify_always {
                check_hir(hir).map_err(CompileError::Verify)?;
            }
        }
        if has_loop && cfg.alloc_sinking && std::env::var("IBEX_SSA_NO_SINK").as_deref() != Ok("1") {
            let sunk = sink::run_allocation_sinking(hir);
            if sunk > 0 && cfg.verify_always {
                check_hir(hir).map_err(CompileError::Verify)?;
            }
        }
        if cfg.target == TargetArch::Aarch64 && arch::aarch64::packed_doubles()
            && has_loop && cfg.build.specialize_typed_loops
        {
            #[cfg(all(feature = "jit", unix, target_arch = "aarch64"))]
            slots::specialize_integer_updates(hir, &cfg.build.despec_pcs);
            slots::narrow_double_indices(hir);
            if cfg.verify_always {
                check_hir(hir).map_err(CompileError::Verify)?;
            }
        }
        // @ref LLP 0032.001#2.1 — reuse the same replay proof after all other field rewrites.
        #[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
        if cfg.target == TargetArch::Aarch64
            && std::env::var_os("IBEX_JIT_NO_NUMERIC_FIELDS").is_none()
        {
            // Select integer fields before general numeric fusion consumes their guards.
            slots::integer_fields(hir);
            // @ref LLP 0032.003#2.2 — join only before the original charge.
            #[cfg(target_os = "macos")]
            {
                prove_loops::fold_predicate_joins(hir);
                prove_loops::forward_join_stores(hir);
            }
            if arch::aarch64::fields::numeric_layouts() {
                slots::fuse_poly_slots(hir);
            }
            rules::fuse_numeric_slot_loads(hir);
            if cfg.verify_always {
                check_hir(hir).map_err(CompileError::Verify)?;
            }
        }
        if cfg.target == TargetArch::X86_64 {
            if has_loop && cfg.build.specialize_typed_loops {
                // Keep all added checks at the access site, after LICM.
                slots::specialize_integer_updates(hir, &cfg.build.despec_pcs);
                slots::narrow_double_indices(hir);
                prove_loops::fuse_concats(hir, view, &cfg.build.despec_pcs);
                prove_loops::specialize_array_reads(hir, &cfg.build.despec_pcs);
                slots::specialize_ref_storage(hir, &cfg.build.despec_pcs);
            }
            slots::integer_fields(hir);
            #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
            let narrow_fields = !has_loop && cfg.build.despec_pcs.is_empty() && _snap.live_realm;
            #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
            if narrow_fields {
                slots::index::specialize(hir);
            }
            prove_loops::fold_predicate_joins(hir);
            prove_loops::forward_join_stores(hir);
            slots::fuse_poly_slots(hir);
            rules::fuse_numeric_slot_loads(hir);
            if has_loop && cfg.build.specialize_typed_loops && _snap.live_realm {
                slots::masked_sums(hir);
            }
            #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
            if narrow_fields {
                slots::index::counters(hir);
            }
            if cfg.verify_always {
                check_hir(hir).map_err(CompileError::Verify)?;
            }
        }
    }
    let max_fp = match cfg.target {
        TargetArch::X86_64 => lir::NUM_ALLOC_FP_X64,
        TargetArch::Aarch64 => lir::NUM_ALLOC_FP_ARM64,
    };
    let lir = lir::allocate_registers_for_target(hir, cfg.clobber_dead, max_fp);
    if cfg.verify_always {
        check_lir(hir, &lir).map_err(CompileError::Verify)?;
    }
    Ok(lir)
}

/// Compile one `.ibc` function through the complete SSA pipeline and return its `HirFunction`,
/// `LirFunction`, and `CompiledCode`.
pub fn compile_function_detailed(
    view: &ModuleView<'_>,
    fn_id: u32,
    snap: &FeedbackSnapshot,
    cfg: CompileConfig,
) -> Result<(HirFunction, LirFunction, CompiledCode), CompileError> {
    let (hir, lir) = build_and_opt_lir(view, fn_id, snap, &cfg)?;
    let code = match cfg.target {
        TargetArch::X86_64 => arch::x86_64::emit_x86_64(&hir, &lir),
        TargetArch::Aarch64 => arch::aarch64::emit_aarch64(&hir, &lir, cfg.aarch64_jscvt),
    }
    .map_err(CompileError::Codegen)?;
    Ok((hir, lir, code))
}

/// Compile one `.ibc` function directly to `CompiledCode`.
pub fn compile_function(
    view: &ModuleView<'_>,
    fn_id: u32,
    snap: &FeedbackSnapshot,
    cfg: CompileConfig,
) -> Result<CompiledCode, CompileError> {
    let (_, _, code) = compile_function_detailed(view, fn_id, snap, cfg)?;
    Ok(code)
}
