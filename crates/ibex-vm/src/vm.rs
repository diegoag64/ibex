//! Core `Vm`, `VmRoots`, `Intrinsics`, module loading, lazy function verification,
//! and GC-synchronized allocation & execution entrypoints.
//!
//! @ref LLP 0001#32-ios-safe-heap-cage-and-stop-the-world-generational-gc — exact root tracing
//! @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — lazy per-function verify_function

use crate::abi::{
    CallFrame, DISPATCH_BUDGET, DISPATCH_OK, DISPATCH_OOM, DISPATCH_THROW, DISPATCH_VERIFY_ERR,
    Pic4, StateBox, VmState,
};
use crate::builtins::BuiltinId;
pub use crate::callbacks::{BoundCallback, IterKind, MajorCallbackGc};
use crate::cap_table::CapTable;
use crate::collections::SymbolTable;
use crate::host::{AbortHookTable, HostEnv, HostRootSlot};
use crate::intrinsics::init_intrinsics;
pub use crate::modules_rt::LoadedModule;
use crate::object;
use crate::regexp::RegExpCache;
use crate::shape::ShapeTable;
use crate::string::{
    AtomTable, alloc_ascii_owned, alloc_ascii_string, alloc_rust_string, alloc_utf16_raw_bytes,
    alloc_utf16_string,
};
use ibex_heap::{
    BoxedDoubleCell, CellHeader, CellKind, ClosureCell, DEFAULT_MAX_HEAP_BYTES, Heap, OutOfMemory,
    RootVisitor, SlotVisitor,
};
use ibex_value::{HeapPtr32, HostCap, SmallValue, Value};
use std::collections::VecDeque;

pub const DEFAULT_REG_STACK_LEN: usize = 65_536;
pub const DEFAULT_MAX_FRAMES: usize = 4_096;
pub const DEFAULT_FUEL_SLICE: u32 = 16_384;
pub const DEFAULT_NESTED_OVERDRAW_CAP: u64 = 65_536;

/// Pre-interned common property atoms for O(1) builtin and VM access.
#[derive(Copy, Clone, Debug, Default)]
pub struct WellKnownAtoms {
    pub length: u32,
    pub prototype: u32,
    pub constructor: u32,
    pub name: u32,
    pub message: u32,
    pub stack: u32,
    pub to_string: u32,
    pub value_of: u32,
    pub byte_length: u32,
    pub byte_offset: u32,
    pub buffer: u32,
    pub proto_key: u32,
    pub enumerable: u32,
    pub configurable: u32,
    pub value: u32,
    pub writable: u32,
    pub get: u32,
    pub set: u32,
    pub then: u32,
    pub next: u32,
    pub done: u32,
    pub return_: u32,
}

impl WellKnownAtoms {
    pub fn intern_all(atoms: &mut AtomTable) -> Self {
        Self {
            length: atoms.intern("length"),
            prototype: atoms.intern("prototype"),
            constructor: atoms.intern("constructor"),
            name: atoms.intern("name"),
            message: atoms.intern("message"),
            stack: atoms.intern("stack"),
            to_string: atoms.intern("toString"),
            value_of: atoms.intern("valueOf"),
            byte_length: atoms.intern("byteLength"),
            byte_offset: atoms.intern("byteOffset"),
            buffer: atoms.intern("buffer"),
            proto_key: atoms.intern("__proto__"),
            enumerable: atoms.intern("enumerable"),
            configurable: atoms.intern("configurable"),
            value: atoms.intern("value"),
            writable: atoms.intern("writable"),
            get: atoms.intern("get"),
            set: atoms.intern("set"),
            then: atoms.intern("then"),
            next: atoms.intern("next"),
            done: atoms.intern("done"),
            return_: atoms.intern("return"),
        }
    }
}

/// Queued FIFO microtask job (traced by GC via `VmRoots`).
#[derive(Copy, Clone, Debug)]
pub struct MicrotaskJob {
    pub callback: Value,
    pub arg: Value,
    pub child: HeapPtr32,
    pub is_reject: bool,
}

/// All GC roots owned by a `Vm`, separated from `Heap` for borrow-clean GC tracing.
pub struct VmRoots {
    pub reg_stack: Box<[Value]>,
    pub frames: Box<[CallFrame]>,
    pub active_frames: usize,
    pub handles: Vec<Value>,
    #[cfg(feature = "host-source-text")]
    pub(crate) explicit_gc: Option<crate::weakref::ExplicitGc>,
    pub intrinsics: Intrinsics,
    pub atoms: AtomTable,
    pub mod_strings: Vec<Vec<HeapPtr32>>,
    pub obj_tmpl_slots: Vec<Vec<Box<[SmallValue]>>>,
    pub pending_exception: Value,
    pub(crate) last_throw_exc: Value,
    pub microtasks: VecDeque<MicrotaskJob>,
    pub c_microtasks: Box<[crate::abi::CMicrotaskJob; 64]>,
    pub bound_callbacks: Vec<BoundCallback>,
    /// O(1) running host-heap byte footprint of `BoundCallback::BoundFn::preset_args` (`T2` aux budget).
    pub bound_preset_bytes: usize,
    pub promise_settled: Vec<bool>,
    pub combinator_remaining: Vec<u32>,
    pub(crate) settled_pins: Vec<u32>,
    pub(crate) counter_pins: Vec<u32>,
    pub(crate) callback_gc: MajorCallbackGc,
    pub proto_root_shapes: Vec<(HeapPtr32, u32)>,
    pub host_roots: Vec<HostRootSlot>,
    pub host_root_free: Vec<u32>,
    pub live_host_roots: usize,
    pub cap_table: CapTable,
    pub empty_str: HeapPtr32,
    pub ascii_chars: Box<[HeapPtr32; 128]>,
    pub iter_proto: HeapPtr32,
    /// GC-traced, template-relocated, IBS0-persisted internal `WeakMap` root for unforgeable host slots.
    pub host_slots: HeapPtr32,
    /// GC-traced, template-relocated, snapshot-persisted internal Web Core realm bridge slots.
    ///
    /// @ref LLP 0010#layer-0-vm--compiler-prerequisites-ibex-heap-ibex-bc-ibex-vm-ibex-compile-ibex-aot — web_slots realm bridges
    pub web_slots: [Value; 4],
    /// Private atom storing `(signal_id, aborted)` metadata on `AbortSignal` instances (`0` = uninstalled).
    pub abort_signal_atom: u32,
    /// Bounded GC-traced list of rejected `Promise` cells with zero attached handlers.
    ///
    /// @ref LLP 0014.000#23-bounded-deterministic-unhandled-promise-rejection-tracking — bounded unhandled rejections
    pub unhandled_rejections: Vec<HeapPtr32>,
    #[cfg(feature = "host-async-context")]
    pub(crate) rejection_events: Option<Box<crate::diagnostics::RejectionEvents>>,
    /// GC-traced realm-side ES2024 tagged-template object cache keyed by `(loaded_mod_id, site_key)`.
    /// Unreachable from JS so packages cannot collide or poison each other's template arrays.
    pub template_cache: std::collections::HashMap<(u32, String), Value>,
    pub template_cache_bytes: usize,
    /// Bitset of `ObjectCell` shape IDs marked live during the most recent major GC.
    pub(crate) live_object_shapes: Vec<u64>,
    /// True iff `live_object_shapes` corresponds to a committed major GC awaiting dict-shape sweep.
    pub(crate) live_object_shapes_committed: bool,
    /// Dedicated GC-traced temporary root stack for compiled SSA/JIT frames (`LLP 0029` §3.1).
    pub jit_root_stack: Box<[Value]>,
    /// Live prefix of `jit_root_stack`, synced from `VmState::jit_root_sp` before GC (`LLP 0032.000` §2.4).
    pub jit_root_active_len: usize,
    /// Optional GC-traced prototype/constant handle slots used by compiled code (`LLP 0029` §3.4).
    pub jit_handles: Vec<HeapPtr32>,
    /// @ref LLP 0036#22-native-cursors — `(collection, entries, entry index)` of each active native cursor
    pub(crate) active_coll_cursors: Vec<(HeapPtr32, HeapPtr32, u32)>,
}

include!("vm_config.rs");

pub struct Vm {
    /// @ref LLP 0019.003#61-native-addons — Drop first so native workers finish before heap storage is released.
    #[cfg(feature = "host-native-state")]
    pub host_native_state: Option<Box<dyn core::any::Any>>,
    pub heap: Heap,
    pub roots: VmRoots,
    pub shapes: ShapeTable,
    pub wk: WellKnownAtoms,
    pub regexps: RegExpCache,
    pub symbols: SymbolTable,
    pub state: StateBox,
    /// Demand-zeroed ~263.8 KiB lookup-cache slab (`LLP 0021.005`).
    pub caches: Box<crate::abi::VmCaches>,
    pub(crate) caches_dirty: u16,
    /// True if any persistent `Pic4` holds a nursery prototype pointer or any `CollectionCell`
    /// hash table hashes a nursery object key since the last epoch bump.
    pub(crate) has_nursery_pic_holders: core::cell::Cell<bool>,
    pub obj_to_str_atoms: [u32; 8],
    pub modules: Vec<LoadedModule>,
    pub active_module: u32,
    pub host_cap_handler: Option<HostCapFn>,
    pub(crate) runtime_profile: crate::modules_rt::RuntimeProfile,
    pub(crate) capability_resolver: Option<Box<dyn crate::modules_rt::CapabilityResolver>>,
    /// A separate, opt-in compiler for global-scope Function bodies.
    pub function_compiler: Option<FunctionCompilerFn>,
    pub eval_compiler: Option<EvalCompilerFn>,
    /// Trusted source hosts may check the calling thread's native stack
    /// before continuing a deeply nested spread call.
    #[cfg(feature = "host-source-text")]
    pub spread_stack_available: Option<fn() -> bool>,
    /// Optional opt-in profiler sink (LLP 0005.004); `None` by default with zero hot-path overhead.
    pub profiler: Option<Box<dyn crate::inspect_hooks::ProfilerSink>>,
    pub locked_down: bool,
    /// True while `builtin_host_cap_resolve` has temporarily taken `capability_resolver`.
    /// Prevents re-entrant `load_module_id` from bypassing `verify_module_load`.
    pub(crate) resolver_active: bool,
    pub allow_eval: bool,
    pub host_env: HostEnv,
    #[cfg(feature = "intl")]
    pub(crate) intl_state: crate::intl_bridge::IntlState,
    #[cfg(feature = "shared-memory")]
    pub shared_mem: Option<crate::typed_array_shared::SharedMemSlot>,
    pub start_instant: std::time::Instant,
    pub(crate) system_origin_ms: Option<f64>,
    pub(crate) last_perf_now_ms: f64,
    pub abort_hooks: std::sync::Arc<AbortHookTable>,
    pub rng_state: u64,
    pub(crate) entropy_draws: u64,
    pub(crate) deadline: Option<std::time::Instant>,
    pub(crate) preempt_check: Option<Box<dyn Fn() -> bool>>,
    pub(crate) timed_out: bool,
    pub print_sink: Option<PrintSinkFn>,
    pub slow_get_by_id_cnt: u64,
    pub slow_put_by_id_cnt: u64,
    pub slow_new_obj_cnt: u64,
    pub slow_call_cnt: u64,
    pub slow_budget_cnt: u64,
    pub slow_stats: crate::slow_stats::SlowStats,
    pub pause_pending: bool,
    pub nested_overdraw_used: u64,
    pub nested_overdraw_cap: u64,
    pub(crate) nested_rust_depth: u32,
    pub(crate) overdraw_slice_active: bool,
    pub(crate) aot_serial: u32,
    pub(crate) overdraw_exceeded: bool,
    pub(crate) restore_unlimited_after_drain: bool,
    pub(crate) null_proto_root_shape: u32,
    pub(crate) iter_obj_shape: u32,
    pub(crate) iter_result_shape: u32,
    pub(crate) match_props_shape: u32,
    pub(crate) fast_array_iter_epoch: u32,
    pub(crate) for_in_obj_proto_epoch: u32,
    pub(crate) for_in_obj_proto_clean: bool,
    pub(crate) obj_proto_assign_epoch: u32,
    pub(crate) obj_proto_assign_clean: bool,
    pub(crate) obj_proto_desc_epoch: u32,
    pub(crate) obj_proto_desc_clean: bool,
    pub(crate) promise_then_epoch: u32,
    pub(crate) promise_then_slot: u32,
    pub(crate) construct_targets: Vec<(usize, usize)>,
    pub(crate) prelude_cap_invoked: bool,
    pub(crate) fast_array_iter_ok: bool,
    pub(crate) regexp_test_epoch: u32,
    pub(crate) regexp_test_ok: bool,
    pub(crate) regexp_lit_cache: Box<[(u32, u32, u32, u32); 64]>,
    pub(crate) regexp_lit_cache_gc: u64,
    pub(crate) last_template_id: u64,
    pub(crate) json_trial: Option<crate::subsystems::JsonTrial>,
    pub(crate) regexp_trial: Option<crate::subsystems::RegExpTrial>,
    pub(crate) regexp_scratch: Option<crate::regexp_exec::ExecScratch>,
    pub(crate) external_natives: Vec<crate::host::ExternalNativeEntry>,
    pub(crate) join: crate::array_generic::JoinState,
    pub(crate) interrupt_handle: Option<crate::interrupt::InterruptHandle>,
    pub(crate) interrupted_abort: bool,
    pub(crate) allow_pause_active: bool,
    pub(crate) runtime_charge: crate::fuel::RuntimeCharge,
    pub(crate) last_pause_reason: Option<crate::interrupt::PauseReason>,
    pub(crate) last_throw_frames: Vec<crate::inspect_hooks::RawFrame>,
    pub(crate) last_stop_context: Option<crate::diagnostics::StopContext>,
    pub(crate) unhandled_rejections_overflow: usize,
    pub console_state: crate::console::ConsoleState,
    /// Bytes currently charged to `Heap::aux_bytes` for kernel vectors outside the GC cage (`T2`).
    pub(crate) kernel_aux_charged_bytes: usize,
    /// Surviving `bound_callbacks` count after the most recent major GC (prevents O(N^2) minor-GC scans).
    pub(crate) last_major_live_callbacks: usize,
    /// Surviving dictionary shape count after the most recent major GC (bounds dead dict shape accumulation).
    pub(crate) last_major_live_dict_shapes: usize,
    /// Host-configurable floor for proactive `bound_callbacks` major-GC compaction.
    pub(crate) callback_gc_threshold: usize,
    pub(crate) bound_fn_fast: crate::callbacks::BoundFnFastTable,
    /// True if any module IC recorded a nursery holder or dynamic synthetic-proto shape since reset.
    pub(crate) ephemeral_pic_dirty: bool,
    /// Optional ES2024 subsystem hook tables (`SubsystemHooks::all()` by default; trimmed by `--aot-size`).
    pub subsystems: crate::subsystems::SubsystemHooks,
    /// Per-VM opaque storage for descriptor-driven native SEAM C leaves (`LLP 0020.027 §3.2`).
    /// @ref LLP 0020.027#32-single-audited-dispatcher-cratesibex-seamsrcc_leafrs — per-VM leaf registry
    pub host_seam_registry: Option<Box<dyn core::any::Any>>,
    /// Opt-in runtime JIT compile callback (`0 B` when `jit` feature is disabled, `LLP 0029` §3.5).
    #[cfg(feature = "jit")]
    pub jit_compile_hook: Option<crate::jit_rt::JitCompileHook>,
    /// Opt-in selective loop-header OSR compile callback (`LLP 0032.003` §2.3, `0 B` when `jit` disabled).
    #[cfg(feature = "jit")]
    pub jit_osr_hook: Option<crate::jit_rt::JitOsrHook>,
    /// Opt-in runtime JIT lifecycle hook (called at turn boundaries & `reset_from_template` when `jit_depth == 0`).
    #[cfg(feature = "jit")]
    pub jit_lifecycle_hook: Option<crate::jit_rt::JitLifecycleHook>,
    /// Opaque per-VM runtime JIT engine slab owner (`crates/ibex-ssa` `JitEngine`, `0 B` when `jit` disabled).
    #[cfg(feature = "jit")]
    pub jit_engine_state: Option<Box<dyn core::any::Any>>,
    /// Default hotness threshold applied to newly loaded modules when runtime JIT is enabled.
    #[cfg(feature = "jit")]
    pub jit_hotness_threshold: u16,
}

impl Vm {
    /// Allocate an uninitialized VM shell with full ES2024 hooks (used by `snapshot::restore_snapshot`).
    pub fn new_empty(cfg: VmConfig) -> Result<Self, VmError> {
        Self::new_empty_with_subsystems(cfg, crate::subsystems::SubsystemHooks::all())
    }

    /// Allocate an uninitialized VM shell with explicit optional-subsystem hooks (no static
    /// references to unused hooks so `ld -dead_strip` can drop unreachable ES2024 subsystems).
    pub(crate) fn new_empty_with_subsystems(
        cfg: VmConfig,
        subsystems: crate::subsystems::SubsystemHooks,
    ) -> Result<Self, VmError> {
        let heap = cfg.new_heap()
            .map_err(|e| VmError::Internal(e.to_owned()))?;
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        if cfg.prefer_huge_pages {
            heap.prefer_huge_pages();
        }
        // @ref LLP 0021.005#3-settled-design-option-4a — demand-zeroed reg_stack, frames & VmCaches slab
        // SAFETY: `Value(0)` (+0.0) and `CallFrame::zeroed()` are all-zero bit patterns.
        let (max_frames, registers) = cfg.stack_capacity()?;
        let mut reg_stack: Box<[Value]> =
            unsafe { Box::<[Value]>::new_zeroed_slice(registers).assume_init() };
        let mut frames: Box<[CallFrame]> =
            unsafe { Box::<[CallFrame]>::new_zeroed_slice(max_frames + 1).assume_init() }; // a compiled caller writes the next frame before the limit check
        let cage_base = heap.cage_base();
        let nursery_start = heap.nursery_start;
        let nursery_end = heap.nursery_end;
        let nursery_ptr = heap.nursery_ptr;
        let gc_stress = if heap.gc_stress { 1 } else { 0 };

        let mut caches = crate::abi::VmCaches::new_zeroed();
        let mut c_microtasks = Box::new([crate::abi::CMicrotaskJob::default(); 64]);
        let c_mt_cap = if heap.max_heap_bytes >= 256 * 1024 { 64 } else { 0 };
        let ascii_chars = Box::new([HeapPtr32::NULL; 128]);

        let state = StateBox::new(VmState {
            vm_ptr: core::ptr::null_mut(),
            cage_base,
            nursery_ptr,
            nursery_start,
            nursery_end,
            // @ref LLP 0029#3.5 — barriers classify live pointers over the full
            // reservation. The synchronized nursery_end bounds allocations.
            nursery_size: heap.old_start_for(false) - nursery_start,
            fp: frames.as_mut_ptr(),
            frames_base: frames.as_mut_ptr(),
            frames_end: unsafe { frames.as_mut_ptr().add(max_frames) },
            entry_fp: frames.as_mut_ptr(),
            reg_stack_base: reg_stack.as_mut_ptr() as *mut u64,
            reg_stack_end: unsafe { (reg_stack.as_mut_ptr() as *mut u64).add(reg_stack.len()) },
            funcs: core::ptr::null_mut(),
            num_funcs: 0,
            proto_epoch: 1,
            obj_tmpls: core::ptr::null_mut(),
            num_obj_tmpls: 0,
            empty_shape_id: 1,
            global_obj: HeapPtr32::NULL,
            object_proto: HeapPtr32::NULL,
            array_proto: HeapPtr32::NULL,
            function_proto: HeapPtr32::NULL,
            exception: Value::UNDEFINED,
            return_val: Value::UNDEFINED,
            status: DISPATCH_OK,
            fuel_remaining: cfg.fuel_budget.min(u32::MAX as u64) as u32,
            gc_stress,
            pad0: 0,
            cur_ip: core::ptr::null(),
            consts: core::ptr::null(),
            typeof_strs: [HeapPtr32::NULL; 8],
            fuel_remaining_u64: cfg.fuel_budget,
            fuel_spent: 0,
            fuel_slice_granted: 0,
            fuel_budget_left: 0,
            paused_regs: core::ptr::null_mut(),
            paused_ics: core::ptr::null_mut(),
            mod_strings: core::ptr::null(),
            num_mod_strings: 0,
            pad1: 0,
            by_val_get: caches.by_val_get.as_mut_ptr(),
            by_val_put: caches.by_val_put.as_mut_ptr(),
            arr_tmpls: core::ptr::null_mut(),
            num_arr_tmpls: 0,
            aot_depth: 0,
            cur_module_id: 0,
            ascii_chars: ascii_chars.as_ptr(),
            map_proto: HeapPtr32::NULL,
            set_proto: HeapPtr32::NULL,
            regexp_proto: HeapPtr32::NULL,
            dataview_shape_id: 0,
            mega_get: caches.mega_get.as_mut_ptr(),
            ctor_proto_shapes: [0; 4],
            ctor_proto_slots: [0; 4],
            regexp_fast: core::ptr::null(),
            num_regexp_fast: 0,
            fast_array_valid_epoch: 0,
            to_string_tag_clean_epoch: 0,
            iter_obj_shape: 0,
            obj_to_str: [HeapPtr32::NULL; 8],
            iter_result_shape: 0,
            promise_proto: HeapPtr32::NULL,
            priv_brand_cache: caches.priv_brand_cache.as_mut_ptr(),
            iter_protos: [HeapPtr32::NULL; 3],
            array_buffer_proto: HeapPtr32::NULL,
            weakmap_proto: HeapPtr32::NULL,
            empty_str: HeapPtr32::NULL,
            null_proto_shape_id: 0,
            array_push_clean_epoch: 0,
            obj_len_shapes: [0; 4],
            obj_len_slots: [0; 4],
            ept_entries: heap.ept.gc_raw_parts().0,
            arena_ept_entries: heap.ept.arena_raw_parts().0,
            ept_len: heap.ept.gc_raw_parts().1,
            arena_ept_len: heap.ept.arena_raw_parts().1,
            cap_fast_entries: core::ptr::null(),
            num_cap_fast: 0,
            cage_size: u32::try_from(heap.cage_len()).unwrap_or(u32::MAX),
            mega_put: caches.mega_put.as_mut_ptr(),
            regexp_ctor_cache: caches.regexp_ctor_cache.as_mut_ptr(),
            regexp_replace_valid_epoch: 0,
            promise_clean_epoch: 0,
            proxy_get_shapes: [0; 4], proxy_get_slots: [0; 4],
            for_in_cache: caches.for_in_cache.as_mut_ptr(), for_in_clean_epoch: 0,
            args_cache_epoch: 0, args_iter_sv: 0, args_callee_sv: 0,
            args_shapes: [0; 17], set_proto_shape: 0,
            str_append_base: core::ptr::null_mut(), str_append_ext_id: u32::MAX, str_append_ept_handle: 0,
            str_append_used: 0, str_append_cap: 0,
            assign_cache: caches.assign_cache.as_mut_ptr(),
            array_ctor: HeapPtr32::NULL, array_ctor_slot: u32::MAX,
            bound_fn_fast: core::ptr::null(), num_bound_fn_fast: 0, set_add_slot: 0, join_active: 0, nursery_epoch_refs: 0,
            c_microtasks: c_microtasks.as_mut_ptr(), c_microtasks_len: 0, c_microtasks_cap: c_mt_cap,
            proxy_set_shapes: [0; 4], proxy_set_slots: [0; 4], rest_cache: caches.rest_cache.as_mut_ptr(), gen_proto_cache: caches.gen_proto_cache.as_mut_ptr(), instanceof_cache: caches.instanceof_cache.as_ptr(),
            map_proto_shape: 0, map_set_slot: 0, iter_proto_clean_epoch: 0,
            ta_subarray_clean_epoch: 0,
            uint8_array_proto: HeapPtr32::NULL,
            int32_array_proto: HeapPtr32::NULL,
            float64_array_proto: HeapPtr32::NULL,
            #[cfg(feature = "host-async-context")]
            async_context_atom: 0,
            proto_mutation_epoch: 1,
            match_props_shape: 0,
            obj_hash_epoch: 1,
            regexp_split_valid_epoch: 0,
            record_box_floor: 0, record_box_end: 0,
            jit_root_sp: core::ptr::null_mut(), jit_root_end: core::ptr::null_mut(),
            jit_helpers: crate::jit_rt::initial_helper_table(),
            jit_stubs: core::ptr::null(),
            #[cfg(feature = "jit")]
            jit_fns: core::ptr::null_mut(),
            #[cfg(feature = "jit")]
            jit_hotness: core::ptr::null_mut(),
            #[cfg(feature = "jit")]
            jit_depth: 0,
            #[cfg(any(feature = "jit", target_arch = "aarch64"))]
            map_key_slot: 0,
            #[cfg(feature = "jit")]
            jit_loops: core::ptr::null_mut(),
            concat_keys: [0; 2], concat_results: [0; 2],
            #[cfg(any(feature = "jit", target_arch = "aarch64"))]
            decimals: Default::default(),
            #[cfg(feature = "jit")]
            forward_cache: crate::abi::ForwardCache::new(),
            #[cfg(feature = "jit")]
            method_hints: [[0; 4]; 4],
            #[cfg(feature = "jit")]
            mixed_recipe: crate::abi::MixedRecipe::new(heap.max_heap_bytes),
            #[cfg(feature = "jit")]
            append_path: crate::abi::AppendPath::default(),
            #[cfg(feature = "jit")]
            wide_captures: u32::from(std::env::var_os("IBEX_JIT_NO_WIDE_CAPTURES").is_none()),
            #[cfg(feature = "jit")]
            no_regexp_route: u32::from(std::env::var_os("IBEX_JIT_NO_REGEXP_ROUTE").is_some()),
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            literals: crate::abi::LiteralCache::new(heap.max_heap_bytes),
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            forward_index: u8::from(std::env::var_os("IBEX_JIT_NO_FORWARD_INDEX").is_none()),
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            direct_view: u8::from(std::env::var_os("IBEX_JIT_NO_DIRECT_VIEW").is_none()),
            #[cfg(all(feature = "jit", target_os = "macos", target_arch = "aarch64"))]
            compiled_fields: u8::from(std::env::var_os("IBEX_JIT_NO_COMPILED_FIELDS").is_none()),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            numeric_powers: Default::default(),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            forward_proof_generation: 1,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            forward_proofs: [crate::abi::ForwardProof::default(); 32],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            parent_methods: [crate::abi::ParentMethods::default(); 8],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            use_parent_links: u32::from(std::env::var_os("IBEX_JIT_NO_PARENT_LINKS").is_none()),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            parent_links: [crate::abi::ParentLink::default(); 16],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            normalized_fields: [crate::abi::NormalizedFields::default(); 16],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            forward_layout_keys: [0; 32],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            forward_layout_keys_used: 0,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            forward_layout_keys_enabled: std::env::var_os("IBEX_JIT_NO_LIVE_KEY").is_none(),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            shared_frames: std::env::var_os("IBEX_JIT_NO_SHARED_FRAMES").is_none(),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            capture_chains: std::env::var_os("IBEX_JIT_NO_CAPTURE_CHAINS").is_none(),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            pair_proof: crate::abi::PairProof::default(),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            step_proof: crate::abi::StepProof::default(),
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            parent_entries: [core::ptr::null(); 16],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            parent_warm: [0; 16],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            train_parent: None,
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            closure_keys: [u32::MAX; 64],
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            factory_owners: [[0; 4]; 4],
        });

        let mut atoms = AtomTable::with_capacity(0);
        atoms.set_limit(heap.max_heap_bytes);

        Ok(Self {
            heap,
            roots: VmRoots {
                reg_stack,
                frames,
                active_frames: 0,
                handles: Vec::with_capacity(64),
                #[cfg(feature = "host-source-text")]
                explicit_gc: None,
                intrinsics: Intrinsics::default(),
                atoms,
                mod_strings: Vec::new(),
                obj_tmpl_slots: Vec::new(),
                pending_exception: Value::UNDEFINED,
                last_throw_exc: Value::UNDEFINED,
                microtasks: VecDeque::new(), c_microtasks,
                bound_callbacks: Vec::new(),
                bound_preset_bytes: 0,
                promise_settled: Vec::new(),
                combinator_remaining: Vec::new(),
                settled_pins: Vec::new(),
                counter_pins: Vec::new(),
                callback_gc: MajorCallbackGc::default(),
                proto_root_shapes: Vec::new(),
                host_roots: Vec::new(),
                host_root_free: Vec::new(),
                live_host_roots: 0,
                cap_table: CapTable::new(),
                empty_str: HeapPtr32::NULL,
                ascii_chars,
                iter_proto: HeapPtr32::NULL,
                host_slots: HeapPtr32::NULL,
                web_slots: [Value::UNDEFINED; 4],
                abort_signal_atom: 0,
                unhandled_rejections: Vec::new(),
                #[cfg(feature = "host-async-context")]
                rejection_events: None,
                template_cache: std::collections::HashMap::new(),
                template_cache_bytes: 0,
                live_object_shapes: Vec::new(),
                live_object_shapes_committed: false,
                jit_root_stack: Box::default(),
                jit_root_active_len: 0,
                jit_handles: Vec::new(),
                active_coll_cursors: Vec::new(),
            },
            shapes: ShapeTable::empty_for_init(),
            wk: WellKnownAtoms::default(),
            regexps: RegExpCache::default(),
            symbols: SymbolTable::default(),
            state,
            caches,
            caches_dirty: 0,
            has_nursery_pic_holders: core::cell::Cell::new(false),
            obj_to_str_atoms: [0; 8],
            modules: Vec::new(),
            active_module: 0,
            host_cap_handler: None,
            runtime_profile: crate::modules_rt::RuntimeProfile::default(),
            capability_resolver: None,
            function_compiler: None,
            #[cfg(feature = "host-source-text")]
            spread_stack_available: None,
            eval_compiler: None,
            profiler: None,
            locked_down: false,
            resolver_active: false,
            allow_eval: cfg.allow_eval,
            host_env: cfg.host_env,
            #[cfg(feature = "intl")]
            intl_state: crate::intl_bridge::IntlState::default(),
            #[cfg(feature = "shared-memory")]
            shared_mem: None,
            start_instant: std::time::Instant::now(),
            system_origin_ms: None,
            last_perf_now_ms: 0.0,
            abort_hooks: std::sync::Arc::new(AbortHookTable::default()),
            rng_state: 0x9e37_79b9_7f4a_7c15,
            entropy_draws: 0,
            deadline: None,
            preempt_check: None,
            timed_out: false,
            print_sink: None,
            slow_get_by_id_cnt: 0,
            slow_put_by_id_cnt: 0,
            slow_new_obj_cnt: 0,
            slow_call_cnt: 0,
            slow_budget_cnt: 0,
            slow_stats: crate::slow_stats::SlowStats::from_env(),
            pause_pending: false,
            nested_overdraw_used: 0,
            nested_overdraw_cap: cfg.nested_overdraw_cap,
            nested_rust_depth: 0,
            overdraw_slice_active: false,
            aot_serial: crate::aot_typed_rt::next_serial(),
            overdraw_exceeded: false,
            restore_unlimited_after_drain: false,
            null_proto_root_shape: 0,
            iter_obj_shape: 0,
            iter_result_shape: 0,
            match_props_shape: 0,
            fast_array_iter_epoch: 0,
            for_in_obj_proto_epoch: u32::MAX,
            for_in_obj_proto_clean: false,
            obj_proto_assign_epoch: u32::MAX,
            obj_proto_assign_clean: false,
            obj_proto_desc_epoch: u32::MAX,
            obj_proto_desc_clean: false,
            promise_then_epoch: u32::MAX,
            promise_then_slot: u32::MAX,
            construct_targets: Vec::new(),
            prelude_cap_invoked: false,
            fast_array_iter_ok: false,
            regexp_test_epoch: 0,
            regexp_test_ok: false,
            regexp_lit_cache: Box::new([(0, 0, 0, 0); 64]),
            regexp_lit_cache_gc: u64::MAX,
            last_template_id: 0,
            json_trial: None,
            regexp_trial: None,
            regexp_scratch: None,
            external_natives: cfg
                .external_natives
                .into_iter()
                .map(|(name, func)| crate::host::ExternalNativeEntry {
                    name: Some(name),
                    func,
                })
                .collect(),
            join: crate::array_generic::JoinState::default(),
            interrupt_handle: None,
            interrupted_abort: false,
            allow_pause_active: false,
            runtime_charge: crate::fuel::RuntimeCharge::Ordinary,
            last_pause_reason: None,
            last_throw_frames: Vec::new(),
            last_stop_context: None,
            unhandled_rejections_overflow: 0,
            console_state: crate::console::ConsoleState::default(),
            kernel_aux_charged_bytes: 0,
            last_major_live_callbacks: 0,
            last_major_live_dict_shapes: 0,
            callback_gc_threshold: cfg.callback_gc_threshold.max(1024),
            bound_fn_fast: crate::callbacks::BoundFnFastTable::default(),
            ephemeral_pic_dirty: false,
            subsystems,
            host_seam_registry: None,
            #[cfg(feature = "jit")]
            jit_compile_hook: None,
            #[cfg(feature = "jit")]
            jit_osr_hook: None,
            #[cfg(feature = "jit")]
            jit_lifecycle_hook: None,
            #[cfg(feature = "jit")]
            jit_engine_state: None,
            #[cfg(feature = "jit")]
            jit_hotness_threshold: 16,
            #[cfg(feature = "host-native-state")]
            host_native_state: None,
        })
    }

    pub fn new(cfg: VmConfig) -> Result<Self, VmError> {
        Self::new_with_subsystems(cfg, crate::subsystems::SubsystemHooks::all())
    }

    pub(crate) fn init_after_empty(&mut self, lockdown: bool) -> Result<(), VmError> {
        self.roots.atoms = AtomTable::new();
        self.roots.atoms.set_limit(self.heap.max_heap_bytes);
        self.wk = WellKnownAtoms::intern_all(&mut self.roots.atoms);
        self.shapes = ShapeTable::new();
        init_intrinsics(self).map_err(|_| VmError::OutOfMemory)?;
        if lockdown {
            self.lockdown_intrinsics();
        } else {
            for p in [
                self.roots.intrinsics.object_proto,
                self.roots.intrinsics.array_proto,
                self.roots.intrinsics.string_proto,
                self.roots.intrinsics.function_proto,
                self.roots.intrinsics.number_proto,
                self.roots.intrinsics.boolean_proto,
                self.roots.intrinsics.map_proto,
                self.roots.intrinsics.set_proto,
                self.roots.intrinsics.regexp_proto,
                self.roots.intrinsics.promise_proto,
                self.roots.intrinsics.uint8_array_proto,
                self.roots.intrinsics.int32_array_proto,
                self.roots.intrinsics.float64_array_proto,
                self.roots.intrinsics.base_iter_proto,
                self.roots.intrinsics.array_iter_proto,
                self.roots.intrinsics.string_iter_proto,
                self.roots.intrinsics.map_iter_proto,
                self.roots.intrinsics.set_iter_proto,
                self.roots.intrinsics.regexp_str_iter_proto,
            ] {
                if !p.is_null() {
                    object::mark_as_prototype_chain(self, p);
                }
            }
        }
        self.sync_atom_aux_bytes().map_err(|_| VmError::OutOfMemory)?;
        self.sync_kernel_aux_bytes().map_err(|_| VmError::OutOfMemory)?;
        self.sync_state_from_heap();
        Ok(())
    }

    /// Pre-check whether growing a kernel vector by `extra_bytes` fits inside `max_heap_bytes`.
    /// On violation, latches OOM and `DISPATCH_OOM` (recoverable via `RealmTemplate` reset).
    #[inline]
    pub(crate) fn precheck_aux_growth(&mut self, extra_bytes: usize) -> bool {
        if self.heap.charged_bytes().saturating_add(extra_bytes) > self.heap.max_heap_bytes {
            self.heap.latch_oom();
            self.state.status = DISPATCH_OOM;
            return false;
        }
        true
    }

    pub fn register_bound_callback(&mut self, cb: BoundCallback) -> u32 {
        let preset_bytes = if let BoundCallback::BoundFn { ref preset_args, .. } = cb {
            preset_args
                .capacity()
                .saturating_mul(core::mem::size_of::<Value>())
        } else {
            0
        };
        let id = self.roots.bound_callbacks.len() as u32;
        let will_grow = self.roots.bound_callbacks.len() == self.roots.bound_callbacks.capacity();
        if will_grow {
            let grow_bytes = self
                .roots
                .bound_callbacks
                .capacity()
                .max(8)
                .saturating_mul(core::mem::size_of::<BoundCallback>())
                .saturating_add(preset_bytes);
            self.precheck_aux_growth(grow_bytes);
        } else if preset_bytes > 0 {
            self.precheck_aux_growth(preset_bytes);
        }
        self.roots.bound_preset_bytes = self.roots.bound_preset_bytes.saturating_add(preset_bytes);
        self.roots.bound_callbacks.push(cb);
        self.push_bound_fn_fast();
        if will_grow || preset_bytes > 0 {
            let _ = self.sync_kernel_aux_bytes();
        }
        id
    }

    /// Register `cb` and bind it onto an already-allocated `NativeFnCell` with zero intervening allocations.
    pub fn attach_bound_callback(&mut self, nf_ptr: HeapPtr32, cb: BoundCallback) -> u32 {
        let id = self.register_bound_callback(cb);
        if self.heap.is_nursery(nf_ptr) {
            self.roots.callback_gc.note_young_owner(id as usize);
        }
        unsafe {
            let nf = self.heap.ptr_to_raw(nf_ptr) as *mut ibex_heap::NativeFnCell;
            (*nf).bound_cap = id;
        }
        id
    }

    pub(crate) fn pin_promise_settled(&mut self, initial: bool) -> usize {
        let id = self.roots.promise_settled.len() as u32;
        let will_grow = self.roots.promise_settled.len() == self.roots.promise_settled.capacity();
        if will_grow {
            let grow_bytes = self.roots.promise_settled.capacity().max(16);
            self.precheck_aux_growth(grow_bytes);
        }
        self.roots.promise_settled.push(initial);
        let pin = self.roots.settled_pins.len();
        self.roots.settled_pins.push(id);
        if will_grow {
            let _ = self.sync_kernel_aux_bytes();
        }
        pin
    }

    #[inline]
    pub(crate) fn pinned_settled(&self, pin: usize) -> u32 {
        self.roots.settled_pins[pin]
    }

    #[inline]
    pub(crate) fn unpin_settled(&mut self, pin: usize) {
        self.roots.settled_pins.truncate(pin);
    }

    pub(crate) fn pin_combinator_remaining(&mut self, count: u32) -> usize {
        let id = self.roots.combinator_remaining.len() as u32;
        let will_grow =
            self.roots.combinator_remaining.len() == self.roots.combinator_remaining.capacity();
        if will_grow {
            let grow_bytes = self
                .roots
                .combinator_remaining
                .capacity()
                .max(16)
                .saturating_mul(4);
            self.precheck_aux_growth(grow_bytes);
        }
        self.roots.combinator_remaining.push(count);
        let pin = self.roots.counter_pins.len();
        self.roots.counter_pins.push(id);
        if will_grow {
            let _ = self.sync_kernel_aux_bytes();
        }
        pin
    }

    #[inline]
    pub(crate) fn pinned_counter(&self, pin: usize) -> u32 {
        self.roots.counter_pins[pin]
    }

    #[inline]
    pub(crate) fn unpin_counter(&mut self, pin: usize) {
        self.roots.counter_pins.truncate(pin);
    }

    #[inline(always)]
    pub fn push_root(&mut self, v: Value) -> usize {
        let idx = self.roots.handles.len();
        let will_grow = idx == self.roots.handles.capacity();
        if will_grow {
            let grow_bytes = self
                .roots
                .handles
                .capacity()
                .max(16)
                .saturating_mul(core::mem::size_of::<Value>());
            self.precheck_aux_growth(grow_bytes);
        }
        self.roots.handles.push(v);
        if will_grow {
            let _ = self.sync_kernel_aux_bytes();
        }
        idx
    }

    #[inline(always)]
    pub fn root_at(&self, idx: usize) -> Value {
        self.roots.handles[idx]
    }

    #[inline(always)]
    pub fn set_root(&mut self, idx: usize, v: Value) {
        self.roots.handles[idx] = v;
    }

    #[inline(always)]
    pub fn pop_roots(&mut self, saved_len: usize) {
        self.roots.handles.truncate(saved_len);
    }

    #[inline(always)]
    pub fn sync_heap_from_state(&mut self) {
        // Invalidate before collection, including unsuccessful allocation paths.
        self.state.invalidate_weak_offsets();
        crate::pic_cache::flush_str_append_tip(self);
        self.heap.nursery_ptr = self.state.nursery_ptr;
        if self.state.fp >= self.state.frames_base {
            let depth = (self.state.fp as usize - self.state.frames_base as usize)
                / core::mem::size_of::<CallFrame>();
            if self.roots.active_frames > 0 || depth > 0 {
                self.roots.active_frames = (depth + 1).min(self.roots.frames.len());
            }
        }
        // @ref LLP 0032.000#24-active-prefix-jit_root_stack-gc-scan-cratesibex-vmsrcvm_configrs425-vmrs776 — sync live jit_root_stack watermark
        self.roots.jit_root_active_len = if !self.state.jit_root_sp.is_null()
            && !self.roots.jit_root_stack.is_empty()
        {
            let base = self.roots.jit_root_stack.as_ptr() as usize;
            let sp = self.state.jit_root_sp as usize;
            sp.saturating_sub(base) / core::mem::size_of::<Value>()
        } else {
            0
        }
        .min(self.roots.jit_root_stack.len());
    }

    #[inline(always)]
    pub fn sync_state_from_heap(&mut self) {
        // @ref LLP 0024.002#2.1 — discard weak nursery offsets before reusing a cage.
        self.state.invalidate_weak_offsets();
        self.state.nursery_ptr = self.heap.nursery_ptr;
        if self.heap.is_poisoned() || self.heap.remembered_overflow {
            self.state.nursery_end = self.heap.nursery_ptr;
        } else {
            let rem = self.heap.max_heap_bytes.saturating_sub(self.heap.charged_bytes());
            self.state.nursery_end = self.heap.nursery_end.min(
                self.heap.nursery_ptr.saturating_add(rem.min(u32::MAX as usize) as u32),
            );
        }
        self.state.cage_base = self.heap.cage_base();
        self.state.cage_size = u32::try_from(self.heap.cage_len()).unwrap_or(u32::MAX);
        let (ept_entries, ept_len) = self.heap.ept.gc_raw_parts();
        let (arena_ept_entries, arena_ept_len) = self.heap.ept.arena_raw_parts();
        self.state.ept_entries = ept_entries;
        self.state.arena_ept_entries = arena_ept_entries;
        self.state.ept_len = ept_len;
        self.state.arena_ept_len = arena_ept_len;
        self.sync_cap_fast_state();
        self.sync_bound_fn_fast();
        self.state.global_obj = self.roots.intrinsics.global_obj;
        self.state.object_proto = self.roots.intrinsics.object_proto;
        self.state.array_proto = self.roots.intrinsics.array_proto;
        self.state.array_ctor = self.roots.intrinsics.array_ctor;
        self.state.function_proto = self.roots.intrinsics.function_proto;
        self.state.map_proto = self.roots.intrinsics.map_proto;
        self.state.set_proto = self.roots.intrinsics.set_proto;
        self.state.regexp_proto = self.roots.intrinsics.regexp_proto;
        self.state.promise_proto = self.roots.intrinsics.promise_proto;
        self.state.array_buffer_proto = self.roots.intrinsics.array_buffer_proto;
        self.state.uint8_array_proto = self.roots.intrinsics.uint8_array_proto;
        self.state.int32_array_proto = self.roots.intrinsics.int32_array_proto;
        self.state.float64_array_proto = self.roots.intrinsics.float64_array_proto;
        self.state.weakmap_proto = self.roots.intrinsics.weakmap_proto;
        self.state.iter_protos = [
            self.roots.intrinsics.array_iter_proto,
            self.roots.intrinsics.map_iter_proto,
            self.roots.intrinsics.set_iter_proto,
        ];
        self.state.empty_str = self.roots.empty_str;
        if self.state.status == DISPATCH_THROW {
            self.state.exception = self.roots.pending_exception;
        }
        self.sync_epoch_and_caches();
        self.state.typeof_strs = self.roots.intrinsics.typeof_strs;
        self.state.regexp_fast = self.regexps.fast_table.as_ptr();
        self.state.num_regexp_fast = self.regexps.fast_table.len() as u32;
        self.state.iter_obj_shape = self.iter_obj_shape;
        self.state.iter_result_shape = self.iter_result_shape;
        self.state.match_props_shape = self.match_props_shape;
        if self.obj_to_str_atoms[0] != 0 {
            for i in 0..8 {
                let a = self.obj_to_str_atoms[i] as usize;
                self.state.obj_to_str[i] = self.roots.atoms.cells.get(a).copied().unwrap_or(HeapPtr32::NULL);
            }
        }
        if let Some(ms) = self.roots.mod_strings.get(self.active_module as usize) {
            self.state.mod_strings = ms.as_ptr();
            self.state.num_mod_strings = ms.len() as u32;
        } else {
            self.state.mod_strings = core::ptr::null();
            self.state.num_mod_strings = 0;
        }
    }

    /// Sweep dictionary shapes left unreachable by a committed major GC; release their `aux_bytes`.
    #[inline]
    pub(crate) fn reclaim_dead_dict_shapes_after_major(&mut self) {
        if self.roots.live_object_shapes_committed {
            self.roots.live_object_shapes_committed = false;
            let reclaimed = self
                .shapes
                .sweep_dead_dict_shapes(&self.roots.live_object_shapes);
            self.roots.live_object_shapes.clear();
            if reclaimed > 0 {
                self.state.ctor_proto_shapes = [0; 4];
                self.state.ctor_proto_slots = [0; 4];
            }
            self.last_major_live_dict_shapes = self.shapes.live_dict_shapes;
            let _ = self.shapes.sync_to_heap(&mut self.heap);
        }
    }

    /// Charge dictionary-shape growth to `Heap::aux_bytes` without triggering GC (safe from
    /// contexts holding unrooted pointers) and clamp `state.nursery_end` when headroom drops or
    /// live dictionary shapes hit the proactive major-GC reclamation threshold.
    #[inline]
    pub(crate) fn note_dict_shape_growth_no_gc(&mut self) {
        let dict_threshold = self
            .last_major_live_dict_shapes
            .saturating_mul(2)
            .max(1024);
        if self.shapes.sync_to_heap(&mut self.heap).is_err()
            || self.shapes.live_dict_shapes >= dict_threshold
        {
            self.state.nursery_end = self.state.nursery_ptr;
            return;
        }
        self.clamp_nursery_to_heap_limit();
    }

    #[inline]
    pub(crate) fn clamp_nursery_to_heap_limit(&mut self) {
        let rem = self
            .heap
            .max_heap_bytes
            .saturating_sub(self.heap.charged_bytes());
        let cap_end = self
            .state
            .nursery_ptr
            .saturating_add(rem.min(u32::MAX as usize) as u32);
        if cap_end < self.state.nursery_end {
            self.state.nursery_end = cap_end;
        }
    }

    /// GC-safe `ShapeTable` aux-byte sync: if charging fails, runs a major GC to reclaim dead
    /// nursery/old cells and dead dictionary shapes before retrying and failing with OOM.
    #[inline]
    pub(crate) fn sync_shapes_gc(&mut self) -> Result<(), OutOfMemory> {
        if self.shapes.sync_to_heap(&mut self.heap).is_ok() {
            return Ok(());
        }
        self.sync_heap_from_state();
        if !self.heap.is_poisoned() {
            let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
            if self.heap.collect_major(&mut self.roots).is_err() {
                self.state.nursery_ptr = self.heap.nursery_ptr;
                if self.heap.is_poisoned() {
                    self.state.nursery_end = self.heap.nursery_ptr;
                }
                self.state.status = DISPATCH_OOM;
                return Err(OutOfMemory);
            }
            self.after_gc_caches(prev_minor, prev_major);
            self.sync_state_from_heap();
            if self.shapes.sync_to_heap(&mut self.heap).is_ok() {
                self.sync_state_from_heap();
                return Ok(());
            }
        }
        self.heap.latch_oom();
        self.state.nursery_end = self.state.nursery_ptr;
        self.state.status = DISPATCH_OOM;
        Err(OutOfMemory)
    }

    /// Reconcile PICs and C runtime caches after a GC-capable allocation (`LLP 0007.024` §2.1).
    ///
    /// On a minor GC with no nursery `Pic4` holders, keeps `proto_epoch` (and all tenured PIC /
    /// cache entries) hot, sweeping only nursery-pointing cache slots.
    ///
    /// @ref LLP 0007.024#21-minor-gc-tenured-cache--pic-survival — post-GC cache reconciliation
    #[inline]
    pub(crate) fn bump_obj_hash_epoch(&mut self) {
        let next = self.state.obj_hash_epoch.wrapping_add(1);
        self.state.obj_hash_epoch = if next == 0 { 1 } else { next };
    }

    // @ref LLP 0007.024#2.1 — the RegExp prototype check holds no heap
    // pointers. A collection moves objects but does not mutate prototypes.
    // Preserve only a check that was current immediately before collection.
    fn bump_gc_proto_epoch(&mut self) {
        let checked = self.state.regexp_replace_valid_epoch == self.shapes.proto_epoch;
        self.shapes.bump_gc_proto_epoch();
        self.state.regexp_replace_valid_epoch = if checked { self.shapes.proto_epoch } else { 0 };
    }

    #[inline]
    pub(crate) fn after_gc_caches(&mut self, prev_minor: u64, prev_major: u64) {
        if self.heap.major_gcs != prev_major {
            self.reclaim_dead_dict_shapes_after_major();
            self.bump_gc_proto_epoch();
            self.bump_obj_hash_epoch();
            self.has_nursery_pic_holders.set(false);
            self.state.nursery_epoch_refs = 0;
            self.last_major_live_callbacks = self.roots.bound_callbacks.len();
            // Immediately release compacted `bound_callbacks` / `promise_settled` / `combinator_remaining`
            // aux bytes back to `Heap` so long-lived realms stay strictly inside `max_heap_bytes`.
            let _ = self.sync_kernel_aux_bytes();
        } else if self.heap.minor_gcs != prev_minor {
            // Decouple object-key Map/Set/WeakMap nursery invalidation from `proto_epoch` so
            // minor GCs preserve `Pic4`, `by_val_get`/`put`, `mega_get`/`put`, `for_in_cache`, etc.
            if self.state.nursery_epoch_refs != 0 {
                self.bump_obj_hash_epoch();
                self.state.nursery_epoch_refs = 0;
            }
            if self.has_nursery_pic_holders.get() {
                self.bump_gc_proto_epoch();
                self.has_nursery_pic_holders.set(false);
            } else {
                crate::fast_paths_w18::sweep_nursery_caches_after_minor_gc(self);
            }
        }
    }

    /// GC-safe external payload allocation synchronized with `VmState` (syncs `fp` and `nursery_ptr`!).
    ///
    /// @ref LLP 0015#41-t1b-in-cage-attacker-sandbox-model-primary-host-boundary — returns `(ext_id, ept_handle)`
    pub fn alloc_external_gc(
        &mut self,
        data: Box<[u8]>,
        kind: u32,
    ) -> Result<(u32, u32), OutOfMemory> {
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let res = self
            .heap
            .alloc_external_gc(data, kind, &mut self.roots)
            .inspect_err(|_| self.state.nursery_ptr = self.heap.nursery_ptr)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(res)
    }

    /// Fallible, cap-checked atom interning charged to `Heap::charge_aux`.
    #[inline]
    pub fn try_intern_atom(&mut self, s: &str) -> Result<u32, OutOfMemory> {
        self.roots.atoms.try_intern(&mut self.heap, s)
    }

    #[inline]
    pub(crate) fn cache_ctor_proto_shape(&mut self, cl_ptr: HeapPtr32, proto_atom: u32, root_shape: u32) {
        crate::es2024_wave2::cache_ctor_proto_shape_impl(self, cl_ptr, proto_atom, root_shape);
    }

    /// Return (and cache in GC-traced `roots.atoms.cells`) a pointer-stable heap string for `atom`.
    #[inline]
    pub fn get_atom_str_cell(&mut self, atom: u32) -> Result<HeapPtr32, OutOfMemory> {
        crate::object_fast::get_atom_str_cell_impl(self, atom)
    }

    #[inline]
    pub(crate) fn sync_atom_aux_bytes(&mut self) -> Result<(), OutOfMemory> {
        self.roots.atoms.sync_to_heap(&mut self.heap).inspect_err(|_| { self.state.status = DISPATCH_OOM; })?;
        self.shapes.sync_to_heap(&mut self.heap).inspect_err(|_| { self.state.status = DISPATCH_OOM; })?;
        self.symbols.sync_to_heap(&mut self.heap).inspect_err(|_| { self.state.status = DISPATCH_OOM; })
    }

    /// GC-safe allocation synchronized with `VmState`.
    pub fn alloc_gc(&mut self, size: usize) -> Result<HeapPtr32, OutOfMemory> {
        self.sync_heap_from_state();
        if self.memory_exhausted() {
            self.state.status = DISPATCH_OOM;
            return Err(OutOfMemory);
        }
        // Proactively compact dead `BoundCallback` entries (e.g., settled Promise resolvers in
        // long-running async servers) before minor GC scans turn O(N^2) or aux growth trips OOM.
        let cb_threshold = self
            .last_major_live_callbacks
            .saturating_mul(2)
            .max(self.callback_gc_threshold);
        let dict_threshold = self
            .last_major_live_dict_shapes
            .saturating_mul(2)
            .max(1024);
        if self.roots.bound_callbacks.len() >= cb_threshold
            || self.shapes.live_dict_shapes >= dict_threshold
        {
            let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
            if self.heap.collect_major(&mut self.roots).is_err() {
                self.state.nursery_ptr = self.heap.nursery_ptr;
                if self.heap.is_poisoned() {
                    self.state.nursery_end = self.heap.nursery_ptr;
                }
                self.state.status = DISPATCH_OOM;
                return Err(OutOfMemory);
            }
            self.after_gc_caches(prev_minor, prev_major);
        }
        let prev_status = self.state.status;
        if self.sync_atom_aux_bytes().is_err() {
            if !self.heap.is_poisoned() && !self.roots.atoms.is_oom() {
                let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
                if self.heap.collect_major(&mut self.roots).is_err() {
                    self.state.nursery_ptr = self.heap.nursery_ptr;
                    if self.heap.is_poisoned() {
                        self.state.nursery_end = self.heap.nursery_ptr;
                    }
                    self.state.status = DISPATCH_OOM;
                    return Err(OutOfMemory);
                }
                self.after_gc_caches(prev_minor, prev_major);
                if self.heap.is_poisoned() || self.roots.atoms.is_oom() {
                    self.state.status = DISPATCH_OOM;
                    return Err(OutOfMemory);
                }
                self.sync_atom_aux_bytes()?;
                self.state.status = prev_status;
            } else {
                self.state.status = DISPATCH_OOM;
                return Err(OutOfMemory);
            }
        }
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let ptr = self
            .heap
            .alloc_gc(size, &mut self.roots)
            .inspect_err(|_| {
                self.state.nursery_ptr = self.heap.nursery_ptr;
                if self.heap.is_poisoned() {
                    self.state.nursery_end = self.heap.nursery_ptr;
                }
                self.state.status = DISPATCH_OOM;
            })?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(ptr)
    }

    /// Whether inline nursery bump allocation is currently permitted (no gc_stress, OOM latch, or
    /// remembered-set overflow awaiting major GC escalation).
    #[inline(always)]
    pub(crate) fn can_nursery_bump(&self) -> bool {
        !self.heap.gc_stress && !self.heap.remembered_overflow && !self.memory_exhausted()
    }

    /// Pack a 64-bit `Value` into a 32-bit `SmallValue`, allocating a `BoxedDouble` if needed.
    #[inline]
    pub fn pack_small_value(&mut self, v: Value) -> Result<SmallValue, OutOfMemory> {
        match SmallValue::try_pack_inline(v) {
            Ok(sv) => Ok(sv),
            Err(n) => {
                // @ref LLP 0007.004#3-serde-seam-hot-path-optimizations-vmrs-viewsrs-serde_bridgers — inline nursery bump-alloc for BoxedDoubleCell
                let sz = core::mem::size_of::<BoxedDoubleCell>();
                let ptr = if self.can_nursery_bump()
                    && self.state.nursery_ptr.checked_add(sz as u32).is_some_and(|nx| nx <= self.state.nursery_end)
                {
                    let off = self.state.nursery_ptr;
                    self.state.nursery_ptr = off + sz as u32;
                    self.heap.nursery_ptr = off + sz as u32;
                    HeapPtr32::new(off)
                } else {
                    self.alloc_gc(sz)?
                };
                unsafe {
                    let cell = self.state.cage_base.add(ptr.raw() as usize) as *mut BoxedDoubleCell;
                    (*cell).header = CellHeader::new(CellKind::BoxedDouble, 0, 0, 0);
                    (*cell).value = if n.is_nan() { f64::from_bits(ibex_value::CANONICAL_NAN_BITS) } else { n };
                }
                Ok(SmallValue::from_boxed_double(ptr))
            }
        }
    }

    /// Unpack a 32-bit `SmallValue` into a 64-bit `Value`.
    #[inline(always)]
    pub fn unpack_small_value(&self, sv: SmallValue) -> Value {
        match sv.unpack_inline() {
            Ok(v) => v,
            Err(ptr) => unsafe {
                let cell = &*(self.heap.ptr_to_raw(ptr) as *const BoxedDoubleCell);
                let val = cell.value;
                Value::from_f64(val)
            },
        }
    }

    pub fn alloc_str(&mut self, s: &str) -> Result<HeapPtr32, OutOfMemory> {
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let ptr = alloc_rust_string(&mut self.heap, s, &mut self.roots)
            .inspect_err(|_| self.state.nursery_ptr = self.heap.nursery_ptr)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(ptr)
    }

    pub fn alloc_ascii(&mut self, bytes: &[u8]) -> Result<HeapPtr32, OutOfMemory> {
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let ptr = alloc_ascii_string(&mut self.heap, bytes, &mut self.roots)
            .inspect_err(|_| self.state.nursery_ptr = self.heap.nursery_ptr)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(ptr)
    }

    /// Fast nursery-first ASCII string allocation with deferred hash (`hash = 0`),
    /// avoiding per-byte FNV-1a hashing in `JSON.parse` / `JSON.stringify` / `concat`.
    #[inline]
    pub fn alloc_ascii_fast(&mut self, bytes: &[u8]) -> Result<HeapPtr32, OutOfMemory> {
        let len = bytes.len();
        if self.can_nursery_bump()
            && len <= ibex_heap::LARGE_PAYLOAD_THRESHOLD.saturating_sub(32)
        {
            let sz = ibex_heap::string_inline_size(len) as u32;
            let next = self.state.nursery_ptr.wrapping_add(sz);
            if next <= self.state.nursery_end {
                let off = self.state.nursery_ptr;
                self.state.nursery_ptr = next;
                self.heap.nursery_ptr = next;
                let ptr = HeapPtr32::new(off);
                unsafe {
                    let raw = self.state.cage_base.add(off as usize);
                    let cell = raw as *mut ibex_heap::StringInlineCell;
                    (*cell).header = CellHeader::new(CellKind::StringInline, 0, 0, len as u32);
                    (*cell).hash = 0;
                    (*cell).byte_len = len as u32;
                    core::ptr::copy_nonoverlapping(
                        bytes.as_ptr(),
                        raw.add(core::mem::size_of::<ibex_heap::StringInlineCell>()),
                        len,
                    );
                }
                return Ok(ptr);
            }
        }
        self.alloc_ascii(bytes)
    }

    pub fn alloc_ascii_owned(&mut self, bytes: Vec<u8>) -> Result<HeapPtr32, OutOfMemory> {
        if bytes.len() <= ibex_heap::LARGE_PAYLOAD_THRESHOLD.saturating_sub(32) {
            return self.alloc_ascii_fast(&bytes);
        }
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let ptr = alloc_ascii_owned(&mut self.heap, bytes, &mut self.roots)
            .inspect_err(|_| self.state.nursery_ptr = self.heap.nursery_ptr)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(ptr)
    }

    pub fn alloc_utf16_raw(&mut self, raw_bytes: Vec<u8>) -> Result<HeapPtr32, OutOfMemory> {
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let ptr = alloc_utf16_raw_bytes(&mut self.heap, raw_bytes, &mut self.roots)
            .inspect_err(|_| self.state.nursery_ptr = self.heap.nursery_ptr)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(ptr)
    }

    pub fn alloc_utf16(&mut self, units: &[u16]) -> Result<HeapPtr32, OutOfMemory> {
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let ptr = alloc_utf16_string(&mut self.heap, units, &mut self.roots)
            .inspect_err(|_| self.state.nursery_ptr = self.heap.nursery_ptr)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(ptr)
    }

    /// Read deterministic realm host environment (clock, default locale, time zone offset).
    #[inline]
    pub fn host_env(&self) -> &HostEnv {
        &self.host_env
    }

    /// Mutably borrow the realm host environment (e.g., to advance a fixed replay clock).
    #[inline]
    pub fn host_env_mut(&mut self) -> &mut HostEnv {
        &mut self.host_env
    }

    /// Read current UTC epoch milliseconds from the realm's `HostEnv::clock`.
    #[inline]
    pub fn now_ms(&self) -> i64 {
        let raw = self.host_env.clock.now_ms();
        if matches!(self.host_env.clock, crate::host::HostClock::System)
            && self.host_env.timer_resolution_us >= 1000
        {
            let step_ms = (self.host_env.timer_resolution_us / 1000) as i64;
            if step_ms > 0 {
                return raw.div_euclid(step_ms).saturating_mul(step_ms);
            }
        }
        raw
    }

    /// Read always-on separate minor/major GC pause telemetry from this realm's heap.
    ///
    /// @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — Vm::heap_stats()
    #[inline]
    pub fn heap_stats(&self) -> ibex_heap::HeapStats {
        self.heap.stats()
    }

    pub fn format_slow_stats_detail(&self) -> String {
        self.slow_stats.format_detail(&self.roots.atoms.names)
    }

    #[cfg(feature = "intl")]
    pub fn intl_cache_len(&self) -> (usize, usize) {
        self.intl_state.cache_len()
    }

    /// Tune the proactive `bound_callbacks` major-GC compaction threshold (clamped to `>= 1024`).
    #[inline]
    pub fn set_callback_gc_threshold(&mut self, threshold: usize) {
        self.callback_gc_threshold = threshold.max(1024);
    }

    /// Host-triggered minor (nursery) GC between turns. Refuses execution while a JS frame is active.
    pub fn collect_minor(&mut self) -> Result<(), VmError> {
        if self.is_module_paused_or_active() || self.state.pad0 != crate::fuel::TURN_IDLE {
            return Err(VmError::Internal(
                "cannot run explicit collect_minor while JS execution is active".into(),
            ));
        }
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        self.heap
            .collect_minor(&mut self.roots)
            .map_err(|_| VmError::OutOfMemory)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(())
    }

    /// Return synced idle-reclamation telemetry: `(nursery_dirty_bytes, external_bytes, cumulative_external_alloc_bytes, major_gcs)` (`LLP 0026.001` §2.3).
    pub fn reclaim_telemetry(&mut self) -> (usize, usize, u64, u64) {
        self.sync_heap_from_state();
        (
            self.heap.nursery_dirty_bytes(),
            self.heap.external_bytes(),
            self.heap.cumulative_external_alloc_bytes(),
            self.heap.major_gcs,
        )
    }

    /// Host-triggered compacting major GC between turns (without clearing `WeakRef`s).
    /// Refuses execution while a JS frame is active.
    pub fn collect_major(&mut self) -> Result<(), VmError> {
        if self.is_module_paused_or_active() || self.state.pad0 != crate::fuel::TURN_IDLE {
            return Err(VmError::Internal(
                "cannot run explicit collect_major while JS execution is active".into(),
            ));
        }
        self.sync_heap_from_state();
        let (prev_minor, prev_major) = (self.heap.minor_gcs, self.heap.major_gcs);
        self.heap
            .collect_major(&mut self.roots)
            .map_err(|_| VmError::OutOfMemory)?;
        self.after_gc_caches(prev_minor, prev_major);
        self.sync_state_from_heap();
        Ok(())
    }

    /// Explicit deterministic between-turn `WeakRef` clearing checkpoint:
    /// runs a compacting major GC treating `WeakRef` target slots as weak after the strong +
    /// ephemeron fixpoint, clears unmarked targets to `undefined`, and rewrites surviving targets
    /// to their evacuated addresses. Returns the number of cleared `WeakRef` cells.
    /// With `web-apis`, drain microtasks afterwards to run queued `FinalizationRegistry` callbacks.
    ///
    /// Refuses execution if a JS frame is currently active or fuel-paused.
    ///
    /// @ref LLP 0005.005#3-deterministic-weakref--always-on-minormajor-gc-pause-telemetry — Vm::clear_weak_refs()
    pub fn clear_weak_refs(&mut self) -> Result<usize, VmError> {
        if self.is_module_paused_or_active()
            || self.state.pad0 != crate::fuel::TURN_IDLE || self.has_pending_microtasks()
        {
            return Err(VmError::Internal(
                "cannot clear WeakRefs while JS execution or microtasks are pending".into(),
            ));
        }
        self.sync_heap_from_state();
        let (minor, major) = (self.heap.minor_gcs, self.heap.major_gcs);
        let cleared = self
            .heap
            .collect_major_clearing_weak_refs(&mut self.roots)
            .map_err(|_| VmError::OutOfMemory)?;
        self.after_gc_caches(minor, major);
        self.sync_state_from_heap();
        #[cfg(feature = "web-apis")]
        if cleared != 0 {
            crate::web_apis::finalizers::queue_cleanups(self).map_err(|_| VmError::OutOfMemory)?;
        }
        Ok(cleared)
    }

    /// Expose a global property on `globalThis` (used by host/tests to inject a `HostCap` or API).
    pub fn set_global(&mut self, name: &str, val: Value) -> Result<(), VmError> {
        let atom = self.roots.atoms.intern(name);
        let g = self.roots.intrinsics.global_obj;
        object::put_own_prop_unchecked(self, g, atom, val).map_err(|_| VmError::OutOfMemory)
    }

    pub fn get_global(&mut self, name: &str) -> Value {
        let Some(atom) = self.roots.atoms.lookup(name) else {
            return Value::UNDEFINED;
        };
        let g = self.roots.intrinsics.global_obj;
        object::get_prop_by_atom(self, Value::from_object(g), atom)
    }
}

#[path = "vm_exec.rs"]
mod exec;
