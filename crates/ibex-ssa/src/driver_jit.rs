//! Arm B — Opt-In Runtime W^X JIT Slab Manager & VM Driver (`driver_jit.rs`, `#[cfg(feature = "jit")]`).
//!
//! Enforces every `LLP 0029` §3.3/§3.5 safety invariant:
//! - Strict W^X: allocates anonymous `PROT_READ | PROT_WRITE` slabs (or `MAP_JIT` on macOS ARM64),
//!   copies immutable machine bytes, flips `PROT_READ | PROT_EXEC` (zero runtime code patching!),
//!   and flushes instruction cache on ARM64.
//! - Safe reclamation: retired slabs sit in `retired_slabs` and are `munmap`ped ONLY at turn
//!   boundaries when `vm.state.jit_depth == 0 && vm.roots.active_frames == 0` (zero UAF).
//! - Hard code budget (`default 8 MiB`), charged to `Heap::charge_aux`.
//! - Links **0 bytes** on iOS and in default/Exact3 builds (`#[cfg(feature = "jit")]`).

use crate::CompileConfig;
use crate::build_cfg::{CallProbe, call_heavy};
use ibex_vm::abi::IbexAotFn;
use ibex_vm::vm::Vm;
#[cfg(all(unix, target_arch = "x86_64"))]
mod training;

/// Default runtime JIT code-slab budget (8 MiB).
pub const DEFAULT_JIT_CODE_BUDGET: usize = 8 * 1024 * 1024;
/// Minimum slab allocation unit (`64 KiB`, batches Linux `mprotect` syscalls).
const SLAB_GRANULARITY: usize = 64 * 1024;

#[cfg(unix)]
mod os_mem;
#[cfg(all(unix, target_arch = "x86_64"))]
pub(crate) use os_mem::same_publication_span;

#[cfg(unix)]
mod slabs;
#[cfg(unix)]
use slabs::CodeSlab;

/// Per-VM runtime JIT engine owning immutable RX slabs and retired slabs awaiting `jit_depth == 0`.
pub struct JitEngine {
    #[cfg(all(unix, target_arch = "x86_64"))]
    pub(crate) forward_identities: forward_identities::Catalog,
    pub config: CompileConfig,
    vm_owned: bool,
    pub code_budget: usize,
    pub live_bytes: usize,
    pub compiled_count: usize,
    pub declined_count: usize,
    pub shape_generation: u64,
    #[cfg(all(unix, target_arch = "x86_64"))]
    pub(crate) paired: crate::arch::x86_64_dv::paired::Plans,
    // @ref LLP 0032.003#21-audited-method-accessor-getter--2-way-callback-inlining-build_inline_cfgrs-build_inline_helpersrs-build_inline_extrars-new-split-module — remember the first callback across one eviction
    #[cfg(all(unix, target_arch = "x86_64"))]
    callbacks: std::collections::HashMap<(u32, u32), u32>,
    #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
    deferred_feedback: Vec<(u32, u32)>,
    #[cfg(all(unix, target_arch = "x86_64"))]
    method_chain: method_chain::Plans,
    #[cfg(unix)]
    live_slabs: Vec<CodeSlab>,
    #[cfg(all(unix, target_arch = "x86_64"))]
    training: training::Profiles,
    #[cfg(unix)]
    retired_slabs: Vec<CodeSlab>,
    /// Permanent RX slab owning VM-wide shared runtime stubs (`LLP 0032.001` §2.3, never retired
    /// on shape-generation resets so `VmState::jit_stubs` stays valid for the lifetime of `Vm`).
    #[cfg(unix)]
    stub_slab: Option<CodeSlab>,
    stub_table: Box<[*const core::ffi::c_void; ibex_vm::jit_rt::JIT_STUB_COUNT]>,
}

impl JitEngine {
    pub(crate) fn for_vm(vm: &Vm) -> Option<&Self> {
        vm.jit_engine_state.as_ref()?.downcast_ref()
    }

    pub fn new(config: CompileConfig) -> Self {
        Self::new_with_heap(config, None)
    }

    fn new_with_heap(config: CompileConfig, heap: Option<&mut ibex_heap::Heap>) -> Self {
        let vm_owned = heap.is_some();
        #[cfg_attr(not(all(unix, target_arch = "x86_64")), allow(unused_mut))]
        let mut stub_table = Box::new([core::ptr::null(); ibex_vm::jit_rt::JIT_STUB_COUNT]);
        #[cfg(all(unix, target_arch = "x86_64"))]
        let stub_slab = {
            let blob = crate::arch::x86_64_vm_stubs::build_x86_64_shared_stubs();
            let mut slab = CodeSlab::allocate(blob.bytes.len(), DEFAULT_JIT_CODE_BUDGET, heap);
            if let Some(ref mut s) = slab
                && let Some(base_fn) = s.mapping.try_publish_pages(&blob.bytes)
            {
                let base = base_fn as usize;
                for (i, &off) in blob.offsets.iter().enumerate() {
                    stub_table[i] = (base + off) as *const core::ffi::c_void;
                }
            }
            slab
        };
        #[cfg(all(unix, not(target_arch = "x86_64")))]
        let stub_slab: Option<CodeSlab> = None;
        Self {
            config,
            vm_owned,
            code_budget: DEFAULT_JIT_CODE_BUDGET,
            live_bytes: 0,
            compiled_count: 0,
            declined_count: 0,
            shape_generation: 0,
            #[cfg(all(unix, target_arch = "x86_64"))]
            forward_identities: Default::default(),
            #[cfg(all(unix, target_arch = "x86_64"))]
            paired: Default::default(),
            #[cfg(all(unix, target_arch = "x86_64"))]
            callbacks: std::collections::HashMap::new(),
            #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
            deferred_feedback: Vec::new(),
            #[cfg(all(unix, target_arch = "x86_64"))]
            method_chain: Default::default(),
            #[cfg(unix)]
            live_slabs: Vec::new(),
            #[cfg(all(unix, target_arch = "x86_64"))]
            training: Default::default(),
            #[cfg(unix)]
            retired_slabs: Vec::new(),
            #[cfg(unix)]
            stub_slab,
            stub_table,
        }
    }

    // @ref LLP 0032.003#2.3 — share bounded feedback delays across compilation tiers.
    #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
    fn defer_once(&mut self, key: (u32, u32)) -> bool {
        let cap = if std::env::var_os("IBEX_JIT_NO_MORE_FEEDBACK").is_none() { 16 } else { 8 };
        if self.deferred_feedback.len() >= cap || self.deferred(key) {
            return false;
        }
        self.deferred_feedback.push(key);
        true
    }

    #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
    pub(crate) fn deferred(&self, key: (u32, u32)) -> bool {
        self.deferred_feedback.contains(&key)
    }

    pub fn stub_table_ptr(&self) -> *const *const core::ffi::c_void {
        self.stub_table.as_ptr()
    }

    /// Retire slabs on shape reset. Only `reclaim_retired_safe()` may unmap them at depth zero.
    pub fn retire_all(&mut self) {
        #[cfg(unix)]
        self.retired_slabs.append(&mut self.live_slabs);
        self.live_bytes = 0;
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.training.retire();
        #[cfg(all(unix, target_arch = "x86_64"))]
        {
            self.paired = Default::default();
            self.callbacks.clear();
            self.method_chain.clear();
        }
        #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
        self.deferred_feedback.clear();
    }

    /// Free all retired slabs strictly when `vm.state.jit_depth == 0 && vm.roots.active_frames == 0`.
    pub fn reclaim_retired_safe(&mut self) {
        #[cfg(unix)]
        self.retired_slabs.clear();
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.training.reclaim();
        #[cfg(all(unix, target_arch = "x86_64"))]
        self.paired.reclaim();
    }

}

fn dump_hir(
    fn_id: u32,
    snap: &crate::snapshot::FeedbackSnapshot,
    hir: &crate::hir::HirFunction,
    lir: &crate::lir::LirFunction,
) {
    eprintln!(
        "=== HIR fn#{fn_id} (root_slots={}, param_cl={:?}, uv_cl={:?}, callee_ics={:?}) ===",
        lir.num_root_slots, snap.param_closures, snap.upval_closures, snap.callee_ic_hints
    );
    for (bi, b) in hir.blocks.iter().enumerate() {
        eprintln!(
            "bb{bi} (pc={}, preds={:?}) params={:?}:",
            b.bc_pc,
            b.preds,
            b.params
                .iter()
                .map(|v| (v.0, lir.val_loc[v.0 as usize]))
                .collect::<Vec<_>>()
        );
        for &iid in &b.insts {
            let inst = &hir.insts[iid.0 as usize];
            if !inst.dead {
                eprintln!(
                    "  v{} [{:?}] = {:?}",
                    inst.val.0, lir.val_loc[inst.val.0 as usize], inst.op
                );
            }
        }
        eprintln!("  term: {:?}", b.term);
    }
}

#[cfg(all(unix, target_arch = "x86_64"))]
mod forward_identities;
#[cfg(all(unix, target_arch = "x86_64"))]
pub(crate) mod method_chain;
#[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
mod regions;
#[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
use regions::try_loop_region;
#[cfg(all(unix, target_arch = "x86_64"))]
use regions::publish_project;

// @ref LLP 0032.003#2.1 — retain sampled closure IDs for the next entry compilation.
// A register sampled inside a loop can contain a local. Treat every ID as
// a hint and keep both identity guards plus the ordinary call fallback.
fn remember_callbacks(vm: &mut Vm, module: u32, id: u32, snap: &crate::snapshot::FeedbackSnapshot) {
    let Some(m) = vm.modules.get_mut(module as usize) else { return };
    let idx = id as usize;
    if m.jit_hotness.get(idx) == Some(&u16::MAX) {
        return;
    }
    let Some(poly) = m.jit_param_poly2.get_mut(idx) else { return };
    let mut remember = |pair| {
        if poly.len() < 8 && !poly.contains(&pair) {
            poly.push(pair);
        }
    };
    for (&reg, &target) in &snap.param_closures {
        remember((reg, target));
    }
    for (&reg, &(a, b)) in &snap.param_closures_poly2 {
        remember((reg, a));
        remember((reg, b));
    }
}

/// Install the runtime JIT once per VM. Repeated calls retain the original configuration.
/// If the OS denies executable memory for shared stubs, the VM can still interpret.
pub fn install_runtime_jit(vm: &mut Vm, config: CompileConfig, hotness_threshold: u16) {
    install_with_threshold(vm, config, Some(hotness_threshold));
}

/// Start with 32 calls and allow one delay after a cold start or a broad run of probes.
pub fn install_adaptive_runtime_jit(vm: &mut Vm, config: CompileConfig) {
    install_with_threshold(vm, config, None);
}

fn install_with_threshold(vm: &mut Vm, config: CompileConfig, threshold: Option<u16>) {
    // @ref LLP 0029#3.3 — module entries and active returns can still point into the installed slabs
    if !cfg!(any(target_os = "linux", target_os = "macos")) || vm.jit_engine_state.is_some() {
        return;
    }
    let engine = JitEngine::new_with_heap(config, Some(&mut vm.heap));
    install_engine(vm, engine, threshold);
}

fn install_engine(vm: &mut Vm, mut engine: JitEngine, threshold: Option<u16>) {
    let hotness_threshold = threshold.unwrap_or(32);
    // @ref LLP 0032.001#2.3 — x86-64 code calls through this table without a null check
    #[cfg(all(unix, target_arch = "x86_64"))]
    if engine.stub_table.iter().any(|entry| entry.is_null()) {
        return;
    }
    let _ = SLAB_GRANULARITY;
    ibex_vm::jit_rt::ensure_jit_root_stack(vm);
    #[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
    let baseline_enabled =
        engine.config.optimize && std::env::var_os("IBEX_JIT_NO_BASELINE").is_none();
    #[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
    let regions = baseline_enabled && std::env::var_os("IBEX_JIT_NO_REGIONS").is_none();
    engine.shape_generation = vm.shapes.shape_generation;
    vm.state.jit_stubs = engine.stub_table_ptr();
    #[cfg(all(unix, target_arch = "x86_64"))]
    {
        vm.state.parent_entries.fill(core::ptr::null());
        vm.state.parent_warm.fill(0);
        vm.state.train_parent = (baseline_enabled && std::env::var_os("IBEX_JIT_NO_PARENT_PREFIX").is_none())
            .then_some(crate::arch::x86_64_parent::train);
    }
    vm.jit_engine_state = Some(Box::new(engine));

    vm.state.jit_loops = core::ptr::null_mut();
    vm.jit_hotness_threshold = hotness_threshold.max(1);
    for m in &mut vm.modules {
        m.jit_hotness.fill(hotness_threshold.max(1));
        m.jit_loops = None;
    }
    if let Some(m) = vm.modules.get_mut(vm.active_module as usize) {
        vm.state.jit_fns = m.jit_fns.as_mut_ptr();
        vm.state.jit_hotness = m.jit_hotness.as_mut_ptr();
    }

    // Cache filters at install time to avoid environment lookups on every hotness trigger.
    let env_fn = |name| std::env::var(name).ok()?.parse::<u32>().ok();
    let env_max_fn = env_fn("IBEX_JIT_MAX_FN");
    let env_only_fn = env_fn("IBEX_JIT_ONLY_FN");
    let env_trace = std::env::var_os("IBEX_JIT_TRACE").is_some();
    let filter = std::env::var_os("IBEX_JIT_NO_CALL_FILTER").is_none();
    let state_filter = threshold.is_none() && env_max_fn.is_none()
        && std::env::var_os("IBEX_JIT_NO_STATE_FILTER").is_none();
    #[cfg(all(unix, target_arch = "aarch64"))]
    let filter_retries = threshold.is_none() && env_max_fn.is_none() && env_only_fn.is_none()
        && std::env::var_os("IBEX_JIT_NO_ARM_RETRY_FILTER").is_none();
    let length_feedback = std::env::var_os("IBEX_JIT_NO_LEN_GET").is_none();
    #[cfg(all(unix, target_arch = "x86_64"))]
    let profile_layout = std::env::var_os("IBEX_JIT_NO_PROFILE_LAYOUT").is_none();
    let env_stats = std::env::var_os("IBEX_JIT_STATS").is_some();
    let env_dump_hir = std::env::var_os("IBEX_JIT_DUMP_HIR").is_some();
    let env_dump_bin: Option<String> = std::env::var("IBEX_JIT_DUMP_BIN").ok();
    #[cfg(all(unix, target_arch = "x86_64"))]
    let warmup = threshold.is_none() && env_max_fn.is_none()
        && std::env::var_os("IBEX_JIT_NO_KEY_COPY").is_none()
        && std::env::var_os("IBEX_JIT_NO_COPY_WARMUP").is_none();
    let compile_entry = move |vm: &mut Vm, mod_id: u32, fn_id: u32, _sampling: &mut bool| {
        if env_max_fn.is_some_and(|max| fn_id > max) || env_only_fn.is_some_and(|id| id != fn_id) {
            return None;
        }
        // Explicit single-function probes bypass admission checks before the PIC snapshot.
        #[cfg(all(unix, target_arch = "x86_64"))]
        let mut scanner = false;
        let mut length = None;
        let mut static_leaves = None;
        let mut recompile_body = Vec::new();
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        let mut members = Vec::new();
        #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
        let mut method_loop = false;
        #[cfg(all(unix, target_arch = "x86_64"))]
        let mut table_candidate = false;
        let (mut force_ssa, mut finalized_record) = (env_only_fn.is_some(), false);
        #[cfg(all(unix, target_arch = "x86_64"))]
        { force_ssa |= baseline_enabled && env_only_fn.is_none() && method_chain::member(vm, mod_id, fn_id); }
        if !force_ssa {
            let m = vm.modules.get(mod_id as usize)?;
            let view = m.view();
            let meta = view.function_meta(fn_id)?;
            if meta.code_len == 0 || meta.code_len as usize > crate::build::MAX_SSA_CODE_BYTES {
                return None;
            }
            let code = view.function_code(&meta)?;
            let insts = ibex_bc::decode::decode_all(code).ok()?;
            let failed = m.jit_despec_pcs.get(fn_id as usize)?;
            let recompiling = !failed.is_empty();
            // @ref LLP 0032.003#2.3 — check complete entry paths before building SSA.
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if !recompiling && (matches!(insts.first()?.op, ibex_bc::decode::DecodedOp::LoadZero(_)
                | ibex_bc::decode::DecodedOp::NewRestArray { start: 2, .. })
                || crate::arch::ascii::candidate(&insts) || crate::arch::code_units::candidate(&insts)
                || crate::arch::byte_reader::candidate(&insts)
                || baseline_enabled && crate::arch::aarch64_baseline::candidate(&insts))
            {
                let started = env_stats.then(std::time::Instant::now);
                let (kind, entry) = if matches!(insts[0].op, ibex_bc::decode::DecodedOp::LoadZero(_)) {
                    ("record tree", crate::arch::record::arm::emit(vm, mod_id, fn_id, &insts))
                } else if matches!(insts[0].op, ibex_bc::decode::DecodedOp::NewRestArray { .. }) {
                    ("rest index", crate::arch::rest::emit(vm, mod_id, fn_id, &insts))
                } else if crate::arch::byte_reader::candidate(&insts) {
                    ("byte reader", crate::arch::byte_reader::emit(vm, mod_id, fn_id, &insts))
                } else if crate::arch::code_units::candidate(&insts) {
                    ("byte string", crate::arch::code_units::emit(&view, &meta, &insts))
                } else if crate::arch::ascii::candidate(&insts) {
                    ("ASCII scan", crate::arch::ascii::emit(&view, &meta, &insts))
                } else {
                    ("ARM baseline", crate::arch::aarch64_baseline::emit(fn_id, &view, &insts))
                };
                if let Some(bytes) = entry {
                    let eng = vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?;
                    let entry = eng.publish_with_heap(&mut vm.heap, &bytes)?;
                    if let Some(t) = started {
                        eprintln!("[ibex-jit-stats] compiled mod={mod_id} fn#{fn_id} us={} hot={}B far=0B roots=0 despec=[]", t.elapsed().as_micros(), bytes.len());
                    }
                    if env_trace {
                        eprintln!("[ibex-jit] {kind} mod={mod_id} fn#{fn_id} bytes={}", bytes.len());
                    }
                    return Some(entry);
                }
            }
            #[cfg(all(unix, target_arch = "aarch64"))]
            if filter_retries && recompiling && crate::build_cfg::skip_arm_retry(&insts, failed) {
                return None;
            }
            if length_feedback && !recompiling {
                length = crate::snapshot::length_hint(vm, &insts, m.ics_storage.get(fn_id as usize)?);
            }
            force_ssa = length.is_some();
            // @ref LLP 0032.002#2.2 — sample the backedge before compiling the result-fed loop.
            #[cfg(all(unix, target_arch = "x86_64"))]
            if meta.exc_count == 0 && m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
                && let Some(sites) = crate::arch::x86_64_method::traversal::candidate(&insts)
            {
                if threshold.is_none() && env_max_fn.is_none()
                    && vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?.defer_once((mod_id, fn_id))
                {
                    vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = 512;
                    return None;
                }
                let pics = m.ics_storage.get(fn_id as usize)?;
                force_ssa |= sites.iter().all(|&ic| pics.get(ic as usize)
                    .is_some_and(|pic| pic.entries[0].shape_id != 0));
            }
            #[cfg(all(unix, target_arch = "x86_64"))]
            { force_ssa |= crate::arch::x86_64_update::candidate(vm, mod_id, fn_id, &insts)
                || (meta.exc_count == 0 && m.jit_despec_pcs.get(fn_id as usize)?.is_empty() && crate::slots::index::indexed_step(&insts))
                || (meta.exc_count == 0 && crate::arch::x86_64_baseline::access::pairs::arguments::nested(vm, mod_id, &insts))
                || crate::arch::x86_64_baseline::access::forwards_append(vm, mod_id, fn_id, &insts)
                || crate::arch::x86_64_baseline::access::loop_methods::indexed_call(vm, mod_id, fn_id, &insts); }
            finalized_record = cfg!(all(unix, target_arch = "x86_64")) && meta.exc_count == 0 && crate::build_cfg::rebuild::finalized_record(m, fn_id, &insts);
            let probe = if state_filter && meta.exc_count != 0 { CallProbe::ProtectedEntry } else { CallProbe::Entry };
            // @ref LLP 0032.003#2.1 — sample readers and repeated updates before fixing slot guards.
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            {
                let eligible = !force_ssa && meta.exc_count == 0;
                let readers = eligible && crate::arch::aarch64::call::readers::candidate(vm, mod_id, fn_id, code, &insts);
                method_loop = eligible && crate::arch::aarch64::call::readers::updates(code, &insts);
                if !recompiling && threshold.is_none() && env_max_fn.is_none() && env_only_fn.is_none()
                    && (method_loop || readers || eligible && crate::arch::aarch64::call::readers::partly_sampled_loop(vm, mod_id, fn_id, &insts)
                        || meta.exc_count == 0 && meta.num_ics > 32 && meta.code_len <= 1280 && crate::build_calls::factory_loop(&insts))
                    && vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?.defer_once((mod_id, fn_id))
                {
                    vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = if method_loop { 6144 } else if readers { 384 } else { 768 };
                    return None;
                }
                force_ssa |= readers || method_loop || eligible && crate::arch::aarch64::forward::repeat::candidate(&insts, &mut members);
            }
            let mut try_ssa = finalized_record || force_ssa || (crate::build_cfg::quick_profitability_precheck(&insts)
                && !(filter && call_heavy(&insts, probe)));
            // @ref LLP 0032.003#2.1 — two field selectors followed by an argument choice.
            #[cfg(all(unix, target_arch = "x86_64"))]
            if !try_ssa && meta.exc_count == 0 && m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
                && let Some(p) = crate::arch::x86_64_baseline::access::candidate(vm, mod_id, code, &insts)
            {
                static_leaves = Some(std::collections::HashMap::from([(p.post, p.id)]));
                try_ssa = true;
            }
            // @ref LLP 0032.003#2.1 — extend admission for previously declined
            // branchy callers, after allowing a second receiver layout to arrive.
            if !try_ssa && meta.exc_count == 0 && m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
                && let Some(hints) = crate::snapshot::static_leaves(vm, mod_id, &insts)
            {
                #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
                if threshold.is_none() && env_max_fn.is_none()
                    && vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?.defer_once((mod_id, fn_id))
                {
                    vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = 512;
                    return None;
                }
                static_leaves = Some(hints);
                try_ssa = true;
            }
            // @ref LLP 0032.003#2.1 — a short warmup can miss later receiver shapes.
            #[cfg(all(unix, target_arch = "x86_64"))]
            if baseline_enabled && !force_ssa && meta.exc_count == 0
                && m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
                && let Some(delay) = crate::arch::x86_64_baseline::access::loop_methods::candidate(
                    m.ics_storage.get(fn_id as usize)?, code, &insts, try_ssa,
                )
            {
                if delay != 0 && threshold.is_none() && env_max_fn.is_none()
                    && vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?.defer_once((mod_id, fn_id))
                {
                    *_sampling = delay == crate::arch::x86_64_baseline::access::loop_methods::SELECTOR_WARMUP;
                    vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = delay;
                    return None;
                }
                method_loop = true;
                try_ssa = true;
            }
            // @ref LLP 0032.003#2.1 — allow missing method or receiver feedback to arrive.
            // @ref LLP 0032.002#2.4 — a failed type check can skip all record reads.
            #[cfg(all(unix, target_arch = "x86_64"))]
            if try_ssa && threshold.is_none() && env_max_fn.is_none()
                && m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
            {
                use crate::build_cfg::rebuild;
                let pics = m.ics_storage.get(fn_id as usize)?;
                let delay = if meta.exc_count == 0
                    && crate::arch::x86_64_baseline::access::loop_methods::sample_more(&insts, pics)
                {
                    768
                } else if meta.exc_count == 0
                    && let Some(delay) = rebuild::factory_delay(vm, mod_id, &insts, pics)
                {
                    delay
                } else if crate::arch::x86_64_update::sample_more(&insts, pics) || rebuild::sample_more(&insts, pics) {
                    128
                } else if meta.exc_count == 0 && meta.code_len <= 320 && rebuild::cold_compare(&insts, pics) {
                    8192
                } else if meta.exc_count == 0 && rebuild::cold_method_loop(&insts, pics) {
                    128
                } else { 0 };
                if delay != 0 && vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?.defer_once((mod_id, fn_id)) {
                    vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = delay;
                    return None;
                }
            }
            #[cfg(all(unix, target_arch = "x86_64"))]
            if baseline_enabled && (!try_ssa || insts.len() <= 8
                    || crate::arch::x86_64_baseline::access::captured_test(&insts).is_some()
                    || crate::arch::x86_64_baseline::access::copies_records(&insts)
                    || crate::arch::x86_64_baseline::lookup::memo_prefix(&insts).is_some()
                    || crate::arch::x86_64_baseline::interval::candidate(&insts)
                    || crate::arch::x86_64_baseline::region::byte_search::candidate(&insts)
                    || crate::arch::x86_64_baseline::region::code_units::candidate(&insts)
                    || crate::arch::x86_64_baseline::region::reverse_lookup::candidate(&insts)
                    || crate::arch::x86_64_baseline::bits::candidate(&meta, &insts)
                    || crate::arch::x86_64_baseline::ascii::candidate(&insts)
                    || crate::arch::x86_64_baseline::key_scan::candidate(&meta, &insts))
                && !m.funcs.get(fn_id as usize)?.code.is_null()
            {
                // @ref LLP 0032.003#2.3 — sample more enumeration layouts.
                use crate::arch::x86_64_baseline::{access, key_scan};
                let delay = if warmup
                    && insts.iter().any(|d| matches!(d.op, ibex_bc::DecodedOp::PutByVal { .. }))
                    && key_scan::select(&meta, &insts, &view)
                {
                    96
                } else if threshold.is_none() && env_max_fn.is_none() {
                    access::warmup_delay(&insts)
                } else {
                    0
                };
                if delay != 0
                    && let Some(engine) = vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()
                    && engine.defer_once((mod_id, fn_id))
                {
                    vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = delay;
                    return None;
                }
                let started = env_stats.then(std::time::Instant::now);
                // Recompile only a single failed call site with a different
                // observed target. All other failures retain SSA de-speculation.
                let pcs = m.jit_despec_pcs.get(fn_id as usize)?;
                let previous = match pcs.as_slice() {
                    [pc] => JitEngine::for_vm(vm)?
                        .callbacks.get(&(mod_id, fn_id)).map(|&id| (*pc, id)),
                    _ => None,
                };
                if (pcs.is_empty() || previous.is_some())
                    && let Some((c, inline, hint)) =
                        crate::arch::x86_64_baseline::compile(vm, mod_id, fn_id, &meta, &insts, previous)
                {
                    let eng = vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?;
                    let entry = eng.publish_with_heap(&mut vm.heap, &c.bytes)?;
                    let tag = &mut vm.modules[mod_id as usize].funcs[fn_id as usize].pad0;
                    if *tag == 0 {
                        *tag = hint;
                    }
                    if let Some(child) = inline {
                        eng.callbacks.insert((mod_id, fn_id), child);
                    }
                    if let Some(t) = started {
                        eprintln!(
                            "[ibex-jit-stats] baseline mod={mod_id} fn#{fn_id} us={} hot={}B far={}B inline={inline:?}",
                            t.elapsed().as_micros(), c.hot_len, c.farcode_len()
                        );
                    }
                    if let Some(ref path) = env_dump_bin {
                        let _ = std::fs::write(format!("{path}_fn{fn_id}.bin"), &c.bytes);
                    }
                    return Some(entry);
                }
            }
            #[cfg(all(unix, target_arch = "x86_64"))]
            {
                scanner = try_ssa && threshold.is_none() && env_max_fn.is_none() && meta.exc_count == 0
                    && m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
                    && crate::build_cfg::scanner_switch(&insts);
            }
            // @ref LLP 0032.002#2.4 — a branch can skip the expensive calls.
            // Keep the first build and the explicit threshold policy unchanged.
            #[cfg(all(unix, target_arch = "x86_64"))]
            if try_ssa && !force_ssa && !method_loop && !finalized_record
                && threshold.is_none() && env_max_fn.is_none() && meta.exc_count == 0
                && m.jit_despec_pcs.get(fn_id as usize)?.is_empty()
                && crate::slots::index::captured_tables(&insts)
                && std::env::var_os("IBEX_JIT_NO_CAPTURED_TABLES").is_none()
            {
                table_candidate = true;
            }
            #[cfg(all(unix, target_arch = "x86_64"))]
            if regions
                && (!try_ssa || crate::arch::x86_64_baseline::region::prefer_method_scan(&insts))
                && try_loop_region(vm, mod_id, fn_id, &insts, None, env_stats).is_some()
            {
                return None;
            }
            if !try_ssa {
                #[cfg(all(unix, target_arch = "aarch64"))]
                if regions {
                    try_loop_region(vm, mod_id, fn_id, &insts, None, env_stats);
                }
                return None;
            }
            // @ref LLP 0032.003#2.1 — only sample callers already selected for SSA.
            #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
            if !recompiling && meta.exc_count == 0 && static_leaves.is_none() {
                static_leaves = Some(crate::build_inline::type_predicates(vm, mod_id, &insts));
            }
            if recompiling { recompile_body = insts; }
        }
        ibex_vm::jit_rt::ensure_jit_root_stack(vm);
        let mut snap = crate::snapshot::FeedbackSnapshot::capture_with_sites(
            vm, mod_id, fn_id, length, &[], static_leaves.unwrap_or_default(),
        );
        if !recompile_body.is_empty() { snap.discard_stale_global_reads(vm, &recompile_body); }
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        for ic in members { snap.ic_hints.remove(&ic); }
        // @ref LLP 0032.001#2.1 — sample more cases before pruning unexplored arms.
        #[cfg(all(unix, target_arch = "x86_64"))]
        if scanner && crate::build_cfg::cold_scanner_feedback(&snap)
            && vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?.defer_once((mod_id, fn_id))
        {
            vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = 96;
            return None;
        }
        remember_callbacks(vm, mod_id, fn_id, &snap);
        let mut compile_cfg = JitEngine::for_vm(vm).map(|e| e.config.clone()).unwrap_or_default();
        if let Some(m) = vm.modules.get(mod_id as usize)
            && let Some(pcs) = m.jit_despec_pcs.get(fn_id as usize)
            && !pcs.is_empty()
        {
            compile_cfg.build.despec_pcs = pcs.clone();
        }
        compile_cfg.build.guard_bit_calls = force_ssa && length.is_none() && env_only_fn.is_none();
        #[cfg(all(unix, any(target_arch = "x86_64", all(target_os = "macos", target_arch = "aarch64"))))]
        { compile_cfg.build.method_loop = method_loop; force_ssa |= method_loop; }
        let require_factory = finalized_record && !compile_cfg.build.skip_profitability
            && !force_ssa && snap.mono_callees.is_empty();
        #[cfg(all(unix, target_arch = "x86_64"))]
        if table_candidate && JitEngine::for_vm(vm)?.deferred((mod_id, fn_id)) {
            compile_cfg.build.skip_profitability = true;
        }
        if finalized_record || force_ssa || !snap.mono_callees.is_empty() { compile_cfg.build.skip_profitability = true; }
        let t_comp0 = if env_stats { Some(std::time::Instant::now()) } else { None };
        #[cfg(all(unix, target_arch = "x86_64"))]
        let mut layout = None;
        #[cfg(all(unix, target_arch = "x86_64"))]
        let pending;
        #[cfg(all(unix, target_arch = "x86_64"))]
        let capture = profile_layout.then_some(&mut layout);
        #[cfg(not(all(unix, target_arch = "x86_64")))]
        let capture = None;
        let compiled = {
            let m = vm.modules.get(mod_id as usize)?;
            let view = m.view();
            match crate::compile_with_layout(&view, fn_id, &snap, compile_cfg, Some((vm, mod_id)), capture) {
                Ok((hir, lir, c)) => {
                    // @ref LLP 0032.002#2.4 — an unsupported prefix can exit before construction.
                    if require_factory && hir.has_cold_deopt { return None; }
                    if let Some(t0) = t_comp0 {
                        eprintln!(
                            "[ibex-jit-stats] compiled mod={mod_id} fn#{fn_id} us={} hot={}B far={}B roots={} despec={:?}",
                            t0.elapsed().as_micros(),
                            c.hot_len,
                            c.farcode_len(),
                            lir.num_root_slots,
                            m.jit_despec_pcs.get(fn_id as usize).map(|v| v.as_slice()).unwrap_or(&[])
                        );
                    }
                    if env_trace {
                        eprintln!("[ibex-jit] compiled mod={mod_id} fn#{fn_id} ({}B hot, {}B far)", c.hot_len, c.farcode_len());
                    }
                    if env_dump_hir {
                        dump_hir(fn_id, &snap, &hir, &lir);
                    }
                    if let Some(ref path) = env_dump_bin {
                        let _ = std::fs::write(format!("{path}_fn{fn_id}.bin"), &c.bytes);
                    }
                    #[cfg(all(unix, target_arch = "x86_64"))]
                    {
                        use crate::arch::x86_64_baseline::access::pairs::chains::Chain;
                        pending = layout.is_some()
                            && matches!(
                                lir.record_chains.first(),
                                Some(Chain::Flag(flag)) if matches!(m.jit_fns.get(flag.target as usize), Some(None))
                            );
                        crate::arch::x86_64_dv::paired::Plans::remember(vm, mod_id, &hir, &lir);
                    }
                    c
                }
                Err(_e) => {
                    // @ref LLP 0032.002#2.4 — share the bounded feedback budget.
                    #[cfg(all(unix, target_arch = "x86_64"))]
                    if table_candidate && matches!(_e, crate::CompileError::Build(crate::BuildError::NotWorthCompiling))
                        && vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?.defer_once((mod_id, fn_id))
                    {
                        vm.modules[mod_id as usize].jit_hotness[fn_id as usize] = 512;
                        return None;
                    }
                    #[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
                    if regions
                        && env_only_fn.is_none()
                        && matches!(
                            _e,
                            crate::CompileError::Build(crate::BuildError::NotWorthCompiling)
                        )
                    {
                        let meta = view.function_meta(fn_id)?;
                        let insts = ibex_bc::decode::decode_all(view.function_code(&meta)?).ok()?;
                        try_loop_region(vm, mod_id, fn_id, &insts, None, env_stats);
                    }
                    if env_trace {
                        eprintln!("[ibex-jit] declined mod={mod_id} fn#{fn_id}: {_e}");
                    }
                    return None;
                }
            }
        };
        let eng = vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?;
        #[cfg(unix)]
        {
            #[cfg(target_arch = "x86_64")]
            if let Some(layout) = layout {
                return training::publish(eng, &mut vm.heap, mod_id, compiled, layout, pending);
            }
            eng.publish_with_heap(&mut vm.heap, &compiled.bytes)
        }
        #[cfg(not(unix))]
        {
            let _ = compiled;
            None
        }
    };

    // @ref LLP 0032.002#2.4 — delay later entry probes at most once. Sample loops independently.
    let adaptive = threshold.is_none()
        && env_only_fn.is_none()
        && env_max_fn.is_none()
        && std::env::var_os("IBEX_JIT_NO_STARTUP_BACKOFF").is_none();
    let broad = std::env::var_os("IBEX_JIT_NO_BROAD_BACKOFF").is_none();
    let mut probes = 0u8;
    let mut first_module = None;
    vm.jit_compile_hook = Some(Box::new(move |vm: &mut Vm, mod_id: u32, fn_id: u32| {
        let mut sampling = false;
        let entry = compile_entry(vm, mod_id, fn_id, &mut sampling);
        #[cfg(all(unix, target_arch = "x86_64"))]
        if regions && env_only_fn.is_none() && env_max_fn.is_none() {
            // @ref LLP 0032.003#2.3 — a hot callback can identify a caller loop before its first refill.
            let started = env_stats.then(std::time::Instant::now);
            if let Some((caller, region, join)) =
                crate::arch::x86_64_baseline::region::project::compile(vm, mod_id, fn_id, adaptive && entry.is_some())
            {
                let _ = publish_project(vm, mod_id, caller, region, join, started);
            }
        }
        if adaptive && !sampling && probes < 64 {
            if *first_module.get_or_insert(mod_id) != mod_id {
                probes = 64;
                return entry;
            }
            probes += 1;
            // Published regions and OSR entries count as successes too.
            let mac_sample = cfg!(all(target_os = "macos", target_arch = "aarch64")) && probes == 16;
            let cold = (probes == 8 || mac_sample || (cfg!(all(unix, target_arch = "x86_64")) && probes == 16))
                && runtime_jit_stats(vm).is_some_and(|(count, _)| count < usize::from(probes / 8));
            if (cold || (broad && (mac_sample || probes == 64)))
                && let Some(m) = vm.modules.get_mut(mod_id as usize)
                && crate::build_cfg::rebuild::backoff(m, cold, probes)
            {
                probes = 64;
            }
        }
        entry
    }));

    let reset_on_osr = adaptive && std::env::var_os("IBEX_JIT_NO_OSR_BACKOFF_RESET").is_none();
    vm.jit_osr_hook = Some(Box::new(move |vm: &mut Vm, mod_id: u32, fn_id: u32, osr_pc: u32| {
        if env_max_fn.is_some_and(|max| fn_id > max) || env_only_fn.is_some_and(|id| id != fn_id) {
            return None;
        }
        ibex_vm::jit_rt::ensure_jit_root_stack(vm);
        let snap = crate::snapshot::FeedbackSnapshot::capture_live(vm, mod_id, fn_id);
        remember_callbacks(vm, mod_id, fn_id, &snap);
        // @ref LLP 0032.002#2.4 — a hot loop can repay an entry probe
        // on the next call. Preserve the eviction delay.
        let max_wait = if cfg!(all(target_os = "macos", target_arch = "aarch64")) { 1024 } else { 512 };
        let reset_delay = |vm: &mut Vm, next_call: bool| {
            let id = fn_id as usize;
            if let Some(m) = vm.modules.get_mut(mod_id as usize)
                && let Some(wait) = m.jit_hotness.get_mut(id)
                && (2..=max_wait).contains(wait)
            {
                let limit = if next_call && m.jit_evictions.get(id) == Some(&0) {
                    1
                } else {
                    32
                };
                *wait = (*wait).min(limit);
            }
        };
        if reset_on_osr {
            let doubles = snap
                .param_packed_arr_kinds
                .values()
                .filter(|&&kind| kind == ibex_heap::ElementsKind::PackedDouble as u8)
                .count();
            // Same-frame OSR declines functions with exception handlers.
            // Try ordinary entry while still in the initial warmup window.
            let protected = cfg!(all(unix, target_arch = "x86_64"))
                && vm.modules.get(mod_id as usize).is_some_and(|m| {
                    let id = fn_id as usize;
                    matches!(m.jit_hotness.get(id), Some(2..=31))
                        && m.func_metas.get(id).is_some_and(|meta| {
                            meta.exc_count != 0 && meta.code_len <= crate::osr::MAX_OSR_CODE_BYTES
                        })
                });
            if doubles > 0 || protected {
                reset_delay(vm, doubles >= 2 || protected);
            }
        }
        if filter && env_only_fn.is_none() {
            let view = vm.modules.get(mod_id as usize)?.view();
            let meta = view.function_meta(fn_id)?;
            if meta.exc_count == 0 && meta.code_len <= crate::osr::MAX_OSR_CODE_BYTES {
                let code = ibex_bc::decode::decode_all(view.function_code(&meta)?).ok()?;
                if reset_on_osr && meta.code_len <= 512 && crate::build_cfg::rebuild::build_loop(&code) {
                    reset_delay(vm, false);
                }
                if call_heavy(&code, CallProbe::Loop(osr_pc)) {
                    #[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
                    if regions {
                        try_loop_region(vm, mod_id, fn_id, &code, Some(osr_pc), env_stats);
                    }
                    return None;
                }
            }
        }
        let compile_cfg = JitEngine::for_vm(vm).map(|e| e.config.clone()).unwrap_or_default();
        let t_comp0 = if env_stats { Some(std::time::Instant::now()) } else { None };
        let compiled = {
            let m = vm.modules.get(mod_id as usize)?;
            let view = m.view();
            match crate::osr::compile_osr_host_detailed(&view, fn_id, osr_pc, &snap, compile_cfg) {
                Ok((hir, lir, c)) => {
                    if env_dump_hir {
                        dump_hir(fn_id, &snap, &hir, &lir);
                    }
                    if let Some(t0) = t_comp0 {
                        eprintln!(
                            "[ibex-jit-stats] OSR compiled mod={mod_id} fn#{fn_id}@{osr_pc} us={} hot={}B far={}B roots={}",
                            t0.elapsed().as_micros(),
                            c.hot_len,
                            c.farcode_len(),
                            lir.num_root_slots,
                        );
                    }
                    c
                }
                Err(_e) => {
                    // @ref LLP 0032.003#2.3 — the next ordinary backedge enters the
                    // region. A region returns a resume PC, never an OSR result.
                    #[cfg(all(unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
                    if regions {
                        let meta = view.function_meta(fn_id)?;
                        if meta.code_len as usize <= crate::build::MAX_SSA_CODE_BYTES {
                            let insts = ibex_bc::decode::decode_all(view.function_code(&meta)?).ok()?;
                            // @ref LLP 0032.003#2.3 — compile only the sampled loop if full SSA OSR declined.
                            #[cfg(all(unix, target_arch = "x86_64"))]
                            if std::env::var_os("IBEX_JIT_NO_NUMERIC_OSR").is_none()
                                && let Some(c) = crate::arch::x86_64_baseline::region::numeric::compile(
                                    vm, mod_id, fn_id, &insts, osr_pc, &snap,
                                )
                            {
                                if env_stats {
                                    eprintln!(
                                        "[ibex-jit-stats] numeric fn#{fn_id}@{osr_pc} hot={}B far={}B",
                                        c.hot_len, c.farcode_len()
                                    );
                                }
                                let eng = vm.jit_engine_state.as_mut()?.downcast_mut::<JitEngine>()?;
                                return eng.publish_with_heap(&mut vm.heap, &c.bytes);
                            }
                            try_loop_region(vm, mod_id, fn_id, &insts, Some(osr_pc), env_stats);
                        }
                    }
                    if env_trace {
                        eprintln!("[ibex-jit] OSR declined mod={mod_id} fn#{fn_id}@{osr_pc}: {_e}");
                    }
                    return None;
                }
            }
        };
        let eng = vm
            .jit_engine_state
            .as_mut()
            .and_then(|s| s.downcast_mut::<JitEngine>())?;
        #[cfg(unix)]
        {
            eng.publish_with_heap(&mut vm.heap, &compiled.bytes)
        }
        #[cfg(not(unix))]
        {
            let _ = compiled;
            None
        }
    }));

    vm.jit_lifecycle_hook = Some(Box::new(move |vm: &mut Vm, retire_live: bool| {
        if let Some(eng) = vm
            .jit_engine_state
            .as_mut()
            .and_then(|s| s.downcast_mut::<JitEngine>())
        {
            if retire_live || eng.shape_generation != vm.shapes.shape_generation {
                vm.state.jit_loops = core::ptr::null_mut();
                #[cfg(all(unix, target_arch = "x86_64"))]
                {
                    vm.state.parent_entries.fill(core::ptr::null());
                    vm.state.parent_warm.fill(0);
                }
                eng.retire_all();
                eng.shape_generation = vm.shapes.shape_generation;
                for m in &mut vm.modules {
                    m.jit_fns.fill(None);
                    m.jit_hotness.fill(hotness_threshold.max(1));
                    m.jit_osr_fns.clear();
                    m.jit_loops = None;
                }
            }
            if vm.state.jit_depth == 0 && vm.roots.active_frames == 0 {
                eng.reclaim_retired_safe();
            }
        }
    }));
}

/// Inspect runtime JIT stats attached to `vm`, returning `(compiled_count, live_bytes)`.
pub fn runtime_jit_stats(vm: &Vm) -> Option<(usize, usize)> {
    JitEngine::for_vm(vm).map(|engine| (engine.compiled_count, engine.live_bytes))
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
mod tests {
    mod profitability;
    mod slab_budget;
    use super::*;
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_value::Value;
    use ibex_vm::VmConfig;

    fn new_vm() -> Vm {
        Vm::new(VmConfig {
            lockdown: false,
            ..VmConfig::default()
        })
        .unwrap()
    }

    fn run_sum(vm: &mut Vm) {
        let sum = vm.get_global("sum");
        let result = vm.call_value(sum, Value::UNDEFINED, &[]).unwrap();
        assert_eq!(result, Value::from_f64(40_000.0));
    }

    const SUM: &str = r#"
        globalThis.sum = function () {
            let s = 0;
            for (let i = 0; i < 80000; i++) s += i & 1;
            return s;
        };
    "#;

    #[test]
    fn forwarded_field_chain_reaches_the_original_number() {
        let code = compile_source(
            r#"
            function pass(x,a,b,c,d,e,f,g,h,i) {
                a.v=x; b.v=a.v; c.v=b.v; d.v=c.v; e.v=d.v;
                f.v=e.v; g.v=f.v; h.v=g.v; i.v=h.v;
                return i.v*x+x;
            }
            let total=0;
            for(let j=0;j<80;j++)
                total+=pass(j,{v:0},{v:0},{v:0},{v:0},{v:0},{v:0},{v:0},{v:0},{v:0});
            globalThis.answer=total;
            "#,
            &CompileOptions::default(),
        ).unwrap();
        let mut vm = new_vm();
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        vm.run_module(code).unwrap();
        assert_eq!(vm.get_global("answer"), Value::from_f64(170640.0));
        let m = &vm.modules[0];
        assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
            m.jit_fns[i].is_some()
                && m.view().string_to_rust(meta.name_str).as_deref() == Some("pass")
        }));
    }

    #[test]
    fn nested_dispatch_keeps_the_throw_site_until_a_fresh_throw() {
        let source = r#"
            var mask = 1;
            function Flag(state) { this.state = state; }
            Flag.prototype.test = function() { return (this.state & mask) !== 0 || this.state === 2; };
            function scan(f, n) {
                let total = 0;
                for (let i = 0; i < n; ++i) total += f.test() ? 3 : 7;
                return total;
            }
            const f = new Flag(2);
            for (let i = 0; i < 16; ++i) scan(f, 12);
            mask = 1n;
        "#;
        for (tail, expected) in [
            ("scan(f, 8);", 3),
            ("try { scan(f, 8); } catch (e) { throw e; }", 1),
        ] {
            let code = compile_source(
                &format!("{source}{tail}"),
                &CompileOptions {
                    is_script: true,
                    ..CompileOptions::default()
                },
            )
            .unwrap();
            let run = |jit, stress| {
                let mut vm = Vm::new(VmConfig {
                    fuel_budget: 628,
                    lockdown: false,
                    ..VmConfig::default()
                })
                .unwrap();
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                if jit {
                    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
                }
                assert!(matches!(vm.run_module(code.clone()), Err(ibex_vm::VmError::Thrown(_))));
                if jit {
                    let m = &vm.modules[0];
                    assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                        m.jit_fns[i].is_some()
                            && m.view().string_to_rust(meta.name_str).as_deref() == Some("scan")
                    }));
                }
                let report = vm.inspect_pending_exception();
                assert_eq!(report.vm_frames.len(), expected, "{}", report.format_with_stack());
                (report.format_with_stack(), vm.fuel_spent())
            };
            let reference = run(false, false);
            assert_eq!(run(true, false), reference);
            assert_eq!(run(true, true), reference);
        }
    }

    #[test]
    fn proxy_reads_preserve_trap_entry_fuel_and_resume_once() {
        use ibex_vm::RunOutcome;
        let src = r#"
            function read(o, key) {
                let add = 0;
                for (let i = 0; i < 2; i++) add++;
                return ACCESS + add;
            }
            let hits = 0, sum = 0;
            const p = new Proxy({v:4, 0:4}, {
                get(obj, key) {
                    if (++hits === 9) throw 8;
                    return obj[key];
                }
            });
            for (let i = 0; i < 16; i++) {
                try { sum += read(p, 0); } catch (e) { sum += e; }
            }
            if (sum !== 98 || hits !== 16) throw 99;
        "#;
        for read in ["o[key]", "o.v"] {
            let code =
                compile_source(&src.replace("ACCESS", read), &CompileOptions::default()).unwrap();
            for step in [u64::MAX, 1, 7] {
                let run = |jit, stress| {
                    let mut vm = Vm::new(VmConfig {
                        fuel_budget: step,
                        lockdown: false,
                        ..VmConfig::default()
                    })
                    .unwrap();
                    vm.heap.gc_stress = stress;
                    vm.state.gc_stress = u32::from(stress);
                    if jit {
                        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
                    }
                    let mut result = vm.run_module_stepped(code.clone()).unwrap();
                    let mut ticks = Vec::new();
                    while matches!(result, RunOutcome::OutOfFuel) {
                        assert!(ticks.len() < 200);
                        ticks.push(vm.fuel_spent());
                        result = vm.resume_with_fuel(step).unwrap();
                    }
                    assert!(matches!(result, RunOutcome::Completed(_)));
                    if jit && step == u64::MAX {
                        let m = &vm.modules[0];
                        assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                            m.jit_fns[i].is_some()
                                && m.view().string_to_rust(meta.name_str).as_deref() == Some("read")
                        }));
                    }
                    ticks.push(vm.fuel_spent());
                    ticks
                };
                for stress in [false, true] {
                    assert_eq!(
                        run(true, stress),
                        run(false, stress),
                        "{read} step={step} stress={stress}"
                    );
                }
            }
        }
    }

    #[test]
    fn filter_counts_only_calls_inside_the_sampled_loop() {
        let src = r#"
            function format(x, f) {
                let text = "[" + f(x) + "," + f(x) + "]";
                for (let i = 0; i < x.length; ++i) text += x[i];
                return text;
            }
            function encode(n, f, alphabet) {
                let text = "[" + f(n) + "," + f(n) + "]";
                while (n > 0) {
                    text += alphabet[n & 63] + alphabet[(n >>> 6) & 63] + alphabet[(n >>> 12) & 63];
                    n >>>= 18;
                }
                return text;
            }
        "#;
        let mut vm = new_vm();
        vm.run_module(compile_source(src, &CompileOptions::default()).unwrap())
            .unwrap();
        let view = vm.modules[0].view();
        let meta = view.function_meta(1).unwrap();
        let code = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
        let header = code
            .iter()
            .find_map(|di| di.op.jump_target().filter(|&pc| pc < di.pc))
            .unwrap() as u32;
        assert!(call_heavy(&code, CallProbe::Entry));
        assert!(!call_heavy(&code, CallProbe::Loop(header)));

        // Immediate bit masks and shifts count as work in an encoder.
        let meta = view.function_meta(2).unwrap();
        let encoder = ibex_bc::decode::decode_all(view.function_code(&meta).unwrap()).unwrap();
        assert!(!call_heavy(&encoder, CallProbe::Entry));
    }

    #[test]
    fn repeated_install_keeps_compiled_entry_and_osr_slabs_alive() {
        let mut vm = new_vm();
        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        vm.run_module(compile_source(SUM, &CompileOptions::default()).unwrap())
            .unwrap();
        run_sum(&mut vm);
        run_sum(&mut vm);
        let stats = runtime_jit_stats(&vm).unwrap();
        let stubs = vm.state.jit_stubs;

        install_runtime_jit(&mut vm, CompileConfig::default(), 99);
        assert_eq!(vm.state.jit_stubs, stubs);
        assert_eq!(vm.jit_hotness_threshold, 2);
        assert_eq!(runtime_jit_stats(&vm), Some(stats));
        let m = &vm.modules[0];
        assert!(
            m.jit_osr_fns
                .iter()
                .any(|(id, _, entry)| entry.is_some() && m.jit_fns[*id as usize].is_some())
        );
        run_sum(&mut vm);
    }

    #[test]
    fn loop_sample_and_first_compilation_share_guarded_callbacks() {
        let src = r#"
            function first(x) { return x + 1; }
            function second(x) { return x - 1; }
            function third(x) { return x + 2; }
            function sum(f, n) {
                let total = 0;
                for (let i = 0; i < n; ++i) total += f(i) + f(i);
                return total;
            }
            if (sum(first, 85000) !== 7225085000 || sum(second, 3002) !== 9002998 ||
                sum(first, 23) !== 552 || sum(third, 207) !== 43470)
                throw new Error("bad callback");
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();

        let mut vm = new_vm();
        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        vm.run_module(bc).unwrap();
        assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        let m = &vm.modules[0];
        assert!(m.jit_osr_fns.iter().any(|&(id, _, _)| {
            let i = id as usize;
            m.jit_param_poly2[i].len() == 2
                && m.jit_fns[i].is_some()
                && m.jit_despec_pcs[i].is_empty()
        }));
    }

    #[test]
    fn paired_field_reads_keep_the_loop_when_both_receivers_change_shape() {
        let src = r#"
            function dot(a, b) {
                const x = a.values, y = b.values;
                let total = 0;
                for (let i = 0; i < 4; ++i) total += x[i] * y[i];
                return total;
            }
            const left = {values:[1, 2, 3, 4]}, right = {pad:0, values:[5, 6, 7, 8]};
            for (let i = 0; i < 40; ++i) if (dot(left, left) !== 30) throw 1;
            for (let i = 0; i < 40; ++i) if (dot(left, right) !== 70) throw 2;
            for (let i = 0; i < 40; ++i) if (dot(right, left) !== 70) throw 3;
            let order = 0;
            const x = {get values() { order = order*10+1; return left.values; }};
            const y = {get values() { order = order*10+2; return right.values; }};
            if (dot(x, y) !== 70 || order !== 12) throw 4;
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();
        for stress in [false, true] {
            let mut vm = new_vm();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            vm.run_module(bc.clone()).unwrap();
            assert_eq!(vm.fuel_spent(), interp.fuel_spent());
            let m = &vm.modules[0];
            assert_eq!(m.jit_evictions[1], 1);
            assert!(m.jit_fns[1].is_some());
        }
    }

    #[test]
    fn captured_number_stores_preserve_signed_zero_and_boxed_values() {
        let src = r#"
            let saved = 0;
            function write(x) {
                for (let k = 3; k > 0; --k) saved = x * k;
            }
            for (let i = 0; i < 32; ++i) write(i);
            const values = [0, -0, 0.125, -1.25, 268435455, -268435456,
                            268435456, -268435457, NaN, Infinity, -Infinity, 33];
            for (let i = 0; i < values.length; ++i) {
                write(values[i]);
                if (!Object.is(saved, values[i])) throw i;
            }
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();
        for stress in [false, true] {
            let mut vm = new_vm();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            vm.run_module(bc.clone()).unwrap();
            assert!(vm.modules[0].jit_fns[1].is_some());
            assert!(vm.modules[0].jit_despec_pcs[1].is_empty());
            assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        }
    }

    #[test]
    fn indexed_string_cases_preserve_receiver_calls_and_fuel() {
        let src = r#"
            function collect(stream) {
                let count = 0, out = [];
                let item = stream.next();
                while (item) {
                    const name = item[0];
                    out.push(item);
                    if (name === "a") count += 1;
                    if ("b" === name) count += 2;
                    if (name === "c") count += 4;
                    if (name === "z") count += 8;
                    if (name !== "x") count += 16;
                    item = stream.next();
                }
                out.push(count);
                return out;
            }
            const trap = { toString() { throw 1; } };
            const items = [["a"], ["b"], ["c"], ["z"], ["x"], ["aa"], [""],
                           [false], [23], ["š"], ["🧑"], [trap], "b"];
            const it = { pos: 0, next() { return items[this.pos++]; } };
            let calls = 0;
            function wide(a,b,c,d,e,f,g,h,i,j,k,l,m,n,o,p,q) {
                if (a !== undefined || h !== undefined || i !== undefined ||
                    p !== undefined || q !== undefined) throw 2;
                calls++;
                return items[this.pos++];
            }
            for (let i = 0; i < 32; i++) {
                if (i === 16) it.next = wide;
                it.pos = 0;
                const out = collect(it);
                if (out.length !== 14 || out[13] !== 209 || it.pos !== 14) throw i;
                for (let j = 0; j < 13; j++) if (out[j] !== items[j]) throw i;
            }
            if (calls !== 224) throw calls;
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        use ibex_vm::RunOutcome;
        for step in [u64::MAX, 7, 83] {
            let run = |jit, stress| {
                let mut vm = Vm::new(VmConfig {
                    fuel_budget: step,
                    lockdown: false,
                    ..VmConfig::default()
                }).unwrap();
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                if jit {
                    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
                }
                let mut result = vm.run_module_stepped(bc.clone()).unwrap();
                let mut ticks = Vec::new();
                while matches!(result, RunOutcome::OutOfFuel) {
                    assert!(ticks.len() < 250);
                    ticks.push(vm.fuel_spent());
                    result = vm.resume_with_fuel(step).unwrap();
                }
                assert!(matches!(result, RunOutcome::Completed(_)));
                if jit && !stress && step == u64::MAX {
                    let m = &vm.modules[0];
                    assert!(m.jit_fns[1].is_some());
                    assert!(m.jit_despec_pcs[1].is_empty());
                    let snap = crate::snapshot::FeedbackSnapshot::capture_live(&vm, 0, 1);
                    let (hir, _) = crate::build_and_opt_lir(&m.view(), 1, &snap, &Default::default()).unwrap();
                    let units = hir.insts.iter().filter(|i| {
                        !i.dead && matches!(i.op, crate::hir::HirOp::SingleUnit { .. })
                    });
                    assert_eq!(units.count(), 1);
                }
                ticks.push(vm.fuel_spent());
                ticks
            };
            for stress in [false, true] {
                assert_eq!(run(true, stress), run(false, stress), "step={step} stress={stress}");
            }
        }
    }

    #[test]
    fn literal_pushes_preserve_mixed_values_and_call_order() {
        let src = r#"
            let left = 1, right = 3, input = "abcdef";
            function row(src) {
                let n = 0;
                for (let i = 0; i < 3; i++) n += src.charCodeAt(i);
                if (n < 100) return [];
                switch (src.charCodeAt(0)) {
                  case 97:
                  case 98:
                    return ["start", input.slice(left, right), left, right];
                }
                const c = input.slice(1, 2);
                return [c, c, right];
            }
            for (let i = 0; i < 32; ++i) {
                left = i % 2;
                right = i % 3 + 2;
                const take = row("abc");
                if (take[0] !== "start" || take[1] !== input.slice(left, right) ||
                    take[2] !== left || take[3] !== right || take.length !== 4) throw i;
                const c = row("xyz");
                if (c[0] !== "b" || c[1] !== "b" || c[2] !== right || c.length !== 3) throw i;
            }
            const xs = [0, -0, 0.125, 268435455, -268435456, 268435456, -268435457,
                        NaN, Infinity, -Infinity, "hi", null, undefined, {}];
            let calls = 0;
            input = { slice() { calls++; return left; } };
            for (let i = 0; i < xs.length; ++i) {
                left = xs[i];
                right = xs[xs.length - i - 1];
                const r = row("abc"), s = row("xyz");
                if (!Object.is(r[1], left) || !Object.is(r[2], left) || !Object.is(r[3], right) ||
                    !Object.is(s[0], left) || !Object.is(s[1], left) || !Object.is(s[2], right) ||
                    calls !== 2 * (i + 1)) throw i;
            }
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();
        for stress in [false, true] {
            let mut vm = new_vm();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            vm.run_module(bc.clone()).unwrap();
            assert!(vm.modules[0].jit_fns[1].is_some());
            assert!(vm.modules[0].jit_despec_pcs[1].is_empty());
            assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        }
    }

    #[test]
    fn typed_array_cache_preserves_aliases_and_exits_on_a_shorter_view() {
        let src = r#"
            function sum(a, b, c, d, e, f, i) {
                let s = 0;
                for (let k = 0; k < 5; ++k) {
                    b[i] = a[i] + b[i] + c[i] + d[i] + e[i] + f[i];
                    s += a[i] + b[i] + e[i];
                }
                return s;
            }
            const a = new Uint8Array([5,4,3]), b = new Uint8Array([1,0,1]);
            const c = new Int32Array([3,-2,7]), d = new Uint32Array([15,21,32]);
            const e = new Float64Array([12.5,20,19]), f = new Float64Array([0.25,4,3]);
            let total = 0;
            for (let i = 0; i < 32; ++i) total += sum(a,b,c,d,e,f, i % 3);
            if (total !== 22183.5 || sum(b,b,c,d,e,e,1) !== 710 ||
                sum(a,b,c,d,e,f.subarray(2),2) !== 110)
                throw new Error("bad typed array access");
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();
        let mut vm = new_vm();
        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        vm.run_module(bc).unwrap();
        assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        let m = &vm.modules[0];
        assert!(m.jit_despec_pcs.iter().enumerate().any(|(i, pcs)| {
            m.jit_fns[i].is_some() && pcs.len() == 1
        }));
    }

    #[test]
    fn constructor_stack_records_compiled_call_site() {
        let src = r#"class Thing { constructor() { this.trace = Error("marker").stack; } }
function caller(n) {
  const x = new Thing();
  let acc = 0;
  for (let i = 0; i < n; ++i) acc += i * i;
  return x.trace + acc;
}
globalThis.result = caller(100);"#;
        let opts = CompileOptions {
            filename: "trace.mjs".into(),
            ..CompileOptions::default()
        };
        let bc = compile_source(src, &opts).unwrap();
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();
        let trace = interp.get_global("result");
        let expected = interp.format_value(trace);
        assert!(
            expected.contains("at caller (trace.mjs:3:13)"),
            "{expected}"
        );

        let mut vm = new_vm();
        install_runtime_jit(&mut vm, CompileConfig::default(), 1);
        vm.run_module(bc).unwrap();
        let actual = vm.get_global("result");
        assert_eq!(vm.format_value(actual), expected);
        assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        let m = &vm.modules[0];
        assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
            m.jit_fns[i].is_some()
                && m.view().string_to_rust(meta.name_str).as_deref() == Some("caller")
        }));
    }

    #[test]
    fn missing_stubs_leave_interpreter_usable_and_allow_retry() {
        let mut vm = new_vm();
        let mut engine = JitEngine::new(CompileConfig::default());
        // Model failed publication even when mapping the slab succeeded.
        engine.stub_table.fill(core::ptr::null());
        install_engine(&mut vm, engine, Some(2));
        assert!(vm.state.jit_stubs.is_null());
        assert!(vm.jit_compile_hook.is_none());
        assert!(vm.jit_osr_hook.is_none());
        assert!(vm.jit_lifecycle_hook.is_none());
        assert!(runtime_jit_stats(&vm).is_none());
        vm.run_module(compile_source(SUM, &CompileOptions::default()).unwrap())
            .unwrap();
        run_sum(&mut vm);

        install_runtime_jit(&mut vm, CompileConfig::default(), 2);
        run_sum(&mut vm);
        assert!(runtime_jit_stats(&vm).unwrap().0 > 0);
    }
}
