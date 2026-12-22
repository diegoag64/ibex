// VM error, configuration, and callback type definitions (included from `vm.rs`).

pub const MAX_SUPPORTED_FRAMES: usize = 65_536;
pub(crate) const MAX_NATIVE_REENTRIES: u32 = 2_047;

impl VmConfig {
    // @ref LLP 0005.001#settled-design-post-panel — scale VM storage independently of native depth.
    fn stack_capacity(&self) -> Result<(usize, usize), VmError> {
        if self.max_frames > MAX_SUPPORTED_FRAMES {
            return Err(VmError::Internal(format!(
                "VmConfig::max_frames {} exceeds the supported maximum {MAX_SUPPORTED_FRAMES}",
                self.max_frames
            )));
        }
        let frames = self.max_frames.max(8);
        let registers = frames.max(DEFAULT_MAX_FRAMES) * (DEFAULT_REG_STACK_LEN / DEFAULT_MAX_FRAMES);
        Ok((frames, registers))
    }
}

#[derive(Debug, Clone)]
pub enum VmError {
    Verify(String),
    Thrown(String),
    OutOfMemory,
    BudgetExceeded,
    Internal(String),
}

impl core::fmt::Display for VmError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Verify(s) => write!(f, "verify error: {s}"),
            Self::Thrown(s) => write!(f, "uncaught exception: {s}"),
            Self::OutOfMemory => write!(f, "out of memory"),
            Self::BudgetExceeded => write!(f, "execution budget exceeded"),
            Self::Internal(s) => write!(f, "internal error: {s}"),
        }
    }
}

impl std::error::Error for VmError {}

pub type HostCapFn = Box<dyn FnMut(&mut Vm, HostCap, &[Value]) -> Result<Value, Value>>;
pub type PrintSinkFn = Box<dyn FnMut(&str)>;
/// Inputs to CreateDynamicFunction, coerced in argument order by the VM.
pub struct FunctionSource<'a> {
    pub params: &'a str,
    pub body: &'a str,
    pub is_async: bool,
    pub generator: bool,
}

pub type FunctionCompilerFn = fn(&Vm, FunctionSource<'_>) -> Result<Vec<u8>, String>;
/// @ref LLP 0019.003#6-source-loader — a script can evaluate another script.
/// Copy the hook before calling it so nested evaluation retains the compiler.
pub type EvalCompilerFn = fn(&mut Vm, &str) -> Result<Value, Value>;

/// Outcome of a stepped/resumable execution (`run_module_stepped` / `resume_with_fuel`).
#[derive(Copy, Clone, Debug)]
pub enum RunOutcome {
    Completed(Value),
    OutOfFuel,
}

pub struct VmConfig {
    pub max_heap_bytes: usize,
    /// Ask Linux to use large pages for the nursery and first 2 MiB of old
    /// space. Each partial page can occupy 2 MiB on the first write. Later
    /// promotions can prefault up to 128 KiB ahead of the allocation cursor.
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    pub prefer_huge_pages: bool,
    /// Allow a larger nursery after sustained promotion on large JIT heaps.
    /// Save and restore snapshots with the same setting and heap budget.
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    pub grow_nursery: bool,
    /// Let the nursery grow to one eighth of the heap cap (at most 32 MiB) while little survives.
    /// Save and restore snapshots with the same setting and heap budget. Ignored in a hardened cage.
    pub adaptive_nursery: bool,
    /// JS frame budget, rounded up to at least 8. Values above 65,536 are
    /// rejected. Wide frames can exhaust registers first. Native calls
    /// have an independent limit even when the JS stack is enlarged.
    pub max_frames: usize,
    pub fuel_budget: u64,
    pub nested_overdraw_cap: u64,
    pub lockdown: bool,
    pub allow_eval: bool,
    pub host_env: HostEnv,
    /// Optional named external native dispatchers pre-registered on the VM (used by IBS0 restore).
    pub external_natives: Vec<(&'static str, crate::ExternalNativeFn)>,
    /// Reserve a 44 GiB hardware-guarded virtual address cage (4 GiB usable + 40 GiB `PROT_NONE`
    /// trailing guard) on 64-bit Unix hosts for hardened multi-tenant isolation.
    ///
    /// @ref LLP 0015#41-t1b-in-cage-attacker-sandbox-model-primary-host-boundary — optional 44 GiB hardware-guarded VA cage
    pub hardened_va_cage: bool,
    /// Minimum `bound_callbacks` count before `alloc_gc` proactively triggers major GC compaction
    /// (default `16_384`; raise for high-throughput async hosts that run explicit off-path GC).
    pub callback_gc_threshold: usize,
}

impl Default for VmConfig {
    fn default() -> Self {
        Self {
            max_heap_bytes: DEFAULT_MAX_HEAP_BYTES,
            #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
            prefer_huge_pages: false,
            #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
            grow_nursery: false,
            adaptive_nursery: false,
            max_frames: DEFAULT_MAX_FRAMES,
            fuel_budget: u64::MAX,
            nested_overdraw_cap: DEFAULT_NESTED_OVERDRAW_CAP,
            lockdown: true,
            allow_eval: false,
            host_env: HostEnv::default(),
            external_natives: Vec::new(),
            hardened_va_cage: false,
            callback_gc_threshold: 16_384,
        }
    }
}

impl VmConfig {
    // @ref LLP 0028.003#2.1 — check the same old-space offsets before allocating the VM.
    pub(crate) fn heap_layout(&self) -> Result<ibex_heap::HeapLayout, &'static str> {
        if self.adaptive_nursery && !self.hardened_va_cage {
            return Heap::adaptive_layout(self.max_heap_bytes);
        }
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        if self.grow_nursery && !self.hardened_va_cage {
            return Heap::growable_layout(self.max_heap_bytes);
        }
        Heap::compute_layout(self.max_heap_bytes)
    }

    fn new_heap(&self) -> Result<Heap, &'static str> {
        if self.adaptive_nursery && !self.hardened_va_cage {
            return Heap::new_with_adaptive_nursery(self.max_heap_bytes);
        }
        #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
        if self.grow_nursery && !self.hardened_va_cage {
            return Heap::new_with_nursery_growth(self.max_heap_bytes);
        }
        Heap::new_with_hardened_va(self.max_heap_bytes, self.hardened_va_cage)
    }
}

/// All intrinsic GC object roots held by a realm.
#[derive(Copy, Clone, Debug, Default)]
pub struct Intrinsics {
    pub global_obj: HeapPtr32,
    pub object_proto: HeapPtr32,
    pub array_proto: HeapPtr32,
    pub function_proto: HeapPtr32,
    pub string_proto: HeapPtr32,
    pub number_proto: HeapPtr32,
    pub boolean_proto: HeapPtr32,
    pub error_proto: HeapPtr32,
    pub type_error_proto: HeapPtr32,
    pub range_error_proto: HeapPtr32,
    pub reference_error_proto: HeapPtr32,
    pub syntax_error_proto: HeapPtr32,
    pub array_buffer_proto: HeapPtr32,
    pub uint8_array_proto: HeapPtr32,
    pub int32_array_proto: HeapPtr32,
    pub float64_array_proto: HeapPtr32,
    pub regexp_proto: HeapPtr32,
    pub promise_proto: HeapPtr32,
    pub map_proto: HeapPtr32,
    pub set_proto: HeapPtr32,
    pub weakmap_proto: HeapPtr32,
    pub weakset_proto: HeapPtr32,
    pub weakref_proto: HeapPtr32,
    pub symbol_proto: HeapPtr32,
    pub bigint_proto: HeapPtr32,
    pub date_proto: HeapPtr32,
    pub object_ctor: HeapPtr32,
    pub array_ctor: HeapPtr32,
    pub function_ctor: HeapPtr32,
    pub string_ctor: HeapPtr32,
    pub number_ctor: HeapPtr32,
    pub boolean_ctor: HeapPtr32,
    pub error_ctor: HeapPtr32,
    pub type_error_ctor: HeapPtr32,
    pub range_error_ctor: HeapPtr32,
    pub reference_error_ctor: HeapPtr32,
    pub syntax_error_ctor: HeapPtr32,
    pub math_obj: HeapPtr32,
    pub json_obj: HeapPtr32,
    pub date_obj: HeapPtr32,
    pub console_obj: HeapPtr32,
    pub array_buffer_ctor: HeapPtr32,
    pub uint8_array_ctor: HeapPtr32,
    pub int32_array_ctor: HeapPtr32,
    pub float64_array_ctor: HeapPtr32,
    pub regexp_ctor: HeapPtr32,
    pub promise_ctor: HeapPtr32,
    pub map_ctor: HeapPtr32,
    pub set_ctor: HeapPtr32,
    pub weakmap_ctor: HeapPtr32,
    pub weakset_ctor: HeapPtr32,
    pub weakref_ctor: HeapPtr32,
    pub symbol_ctor: HeapPtr32,
    pub bigint_ctor: HeapPtr32,
    pub proxy_ctor: HeapPtr32,
    pub reflect_obj: HeapPtr32,
    pub base_iter_proto: HeapPtr32,
    pub array_iter_proto: HeapPtr32,
    pub string_iter_proto: HeapPtr32,
    pub map_iter_proto: HeapPtr32,
    pub set_iter_proto: HeapPtr32,
    pub regexp_str_iter_proto: HeapPtr32,
    pub extra_ta_protos: [HeapPtr32; EXTRA_TA_COUNT],
    pub extra_ta_ctors: [HeapPtr32; EXTRA_TA_COUNT],
    pub typeof_strs: [HeapPtr32; 8],
}

const CORE_INTRINSICS: usize = 62;
const EXTRA_TA_COUNT: usize = 9;

impl Intrinsics {
    pub(crate) const EXTRA_CTORS_START: usize = CORE_INTRINSICS + EXTRA_TA_COUNT;
    pub(crate) const TYPEOF_START: usize = Self::EXTRA_CTORS_START + EXTRA_TA_COUNT;
    pub(crate) const SNAPSHOT_LEN: usize = Self::TYPEOF_START + 8;

    pub(crate) fn all_ptrs(&self) -> [HeapPtr32; CORE_INTRINSICS] {
        [
            self.global_obj,
            self.object_proto,
            self.array_proto,
            self.function_proto,
            self.string_proto,
            self.number_proto,
            self.boolean_proto,
            self.error_proto,
            self.type_error_proto,
            self.range_error_proto,
            self.reference_error_proto,
            self.syntax_error_proto,
            self.array_buffer_proto,
            self.uint8_array_proto,
            self.int32_array_proto,
            self.float64_array_proto,
            self.regexp_proto,
            self.promise_proto,
            self.map_proto,
            self.set_proto,
            self.weakmap_proto,
            self.weakset_proto,
            self.weakref_proto,
            self.symbol_proto,
            self.bigint_proto,
            self.date_proto,
            self.object_ctor,
            self.array_ctor,
            self.function_ctor,
            self.string_ctor,
            self.number_ctor,
            self.boolean_ctor,
            self.error_ctor,
            self.type_error_ctor,
            self.range_error_ctor,
            self.reference_error_ctor,
            self.syntax_error_ctor,
            self.math_obj,
            self.json_obj,
            self.date_obj,
            self.console_obj,
            self.array_buffer_ctor,
            self.uint8_array_ctor,
            self.int32_array_ctor,
            self.float64_array_ctor,
            self.regexp_ctor,
            self.promise_ctor,
            self.map_ctor,
            self.set_ctor,
            self.weakmap_ctor,
            self.weakset_ctor,
            self.weakref_ctor,
            self.symbol_ctor,
            self.bigint_ctor,
            self.proxy_ctor,
            self.reflect_obj,
            self.base_iter_proto,
            self.array_iter_proto,
            self.string_iter_proto,
            self.map_iter_proto,
            self.set_iter_proto,
            self.regexp_str_iter_proto,
        ]
    }

    fn all_ptrs_mut(&mut self) -> [&mut HeapPtr32; CORE_INTRINSICS] {
        [
            &mut self.global_obj,
            &mut self.object_proto,
            &mut self.array_proto,
            &mut self.function_proto,
            &mut self.string_proto,
            &mut self.number_proto,
            &mut self.boolean_proto,
            &mut self.error_proto,
            &mut self.type_error_proto,
            &mut self.range_error_proto,
            &mut self.reference_error_proto,
            &mut self.syntax_error_proto,
            &mut self.array_buffer_proto,
            &mut self.uint8_array_proto,
            &mut self.int32_array_proto,
            &mut self.float64_array_proto,
            &mut self.regexp_proto,
            &mut self.promise_proto,
            &mut self.map_proto,
            &mut self.set_proto,
            &mut self.weakmap_proto,
            &mut self.weakset_proto,
            &mut self.weakref_proto,
            &mut self.symbol_proto,
            &mut self.bigint_proto,
            &mut self.date_proto,
            &mut self.object_ctor,
            &mut self.array_ctor,
            &mut self.function_ctor,
            &mut self.string_ctor,
            &mut self.number_ctor,
            &mut self.boolean_ctor,
            &mut self.error_ctor,
            &mut self.type_error_ctor,
            &mut self.range_error_ctor,
            &mut self.reference_error_ctor,
            &mut self.syntax_error_ctor,
            &mut self.math_obj,
            &mut self.json_obj,
            &mut self.date_obj,
            &mut self.console_obj,
            &mut self.array_buffer_ctor,
            &mut self.uint8_array_ctor,
            &mut self.int32_array_ctor,
            &mut self.float64_array_ctor,
            &mut self.regexp_ctor,
            &mut self.promise_ctor,
            &mut self.map_ctor,
            &mut self.set_ctor,
            &mut self.weakmap_ctor,
            &mut self.weakset_ctor,
            &mut self.weakref_ctor,
            &mut self.symbol_ctor,
            &mut self.bigint_ctor,
            &mut self.proxy_ctor,
            &mut self.reflect_obj,
            &mut self.base_iter_proto,
            &mut self.array_iter_proto,
            &mut self.string_iter_proto,
            &mut self.map_iter_proto,
            &mut self.set_iter_proto,
            &mut self.regexp_str_iter_proto,
        ]
    }

    pub fn to_u32_vec(&self) -> Vec<u32> {
        let mut out = Vec::with_capacity(Self::SNAPSHOT_LEN);
        for p in self.all_ptrs() {
            out.push(p.offset());
        }
        for p in self.extra_ta_protos {
            out.push(p.offset());
        }
        for p in self.extra_ta_ctors {
            out.push(p.offset());
        }
        for s in self.typeof_strs {
            out.push(s.offset());
        }
        out
    }

    pub fn from_u32_slice(slice: &[u32]) -> Option<Self> {
        if slice.len() != Self::SNAPSHOT_LEN {
            return None;
        }
        let mut intr = Self::default();
        for (dst, &v) in intr.all_ptrs_mut().into_iter().zip(slice.iter()) {
            *dst = HeapPtr32::try_new(v)?;
        }
        for (i, &v) in slice[CORE_INTRINSICS..Self::EXTRA_CTORS_START].iter().enumerate() {
            intr.extra_ta_protos[i] = HeapPtr32::try_new(v)?;
        }
        for (i, &v) in slice[Self::EXTRA_CTORS_START..Self::TYPEOF_START].iter().enumerate() {
            intr.extra_ta_ctors[i] = HeapPtr32::try_new(v)?;
        }
        for (i, &v) in slice[Self::TYPEOF_START..].iter().enumerate() {
            intr.typeof_strs[i] = HeapPtr32::try_new(v)?;
        }
        Some(intr)
    }

    pub(crate) fn visit(&mut self, v: &mut dyn SlotVisitor) {
        for ptr in self.all_ptrs_mut() {
            v.visit_ptr(ptr);
        }
        for p in &mut self.extra_ta_protos {
            v.visit_ptr(p);
        }
        for p in &mut self.extra_ta_ctors {
            v.visit_ptr(p);
        }
        for s in &mut self.typeof_strs {
            v.visit_ptr(s);
        }
    }
}

impl RootVisitor for VmRoots {
    fn visit_roots(&mut self, v: &mut dyn SlotVisitor) {
        // 1. Visit active call frames and the contiguous live prefix of reg_stack.
        let mut reg_high_water = 0usize;
        let base_addr = self.reg_stack.as_ptr() as usize;
        for f in &mut self.frames[..self.active_frames] {
            v.visit_value(&mut f.closure);
            v.visit_value(&mut f.this_val);
            if !f.regs.is_null() {
                let start = (f.regs as usize - base_addr) / core::mem::size_of::<Value>();
                let end = start + (f.num_regs as usize);
                if end > reg_high_water {
                    reg_high_water = end;
                }
            }
        }
        let limit = reg_high_water.min(self.reg_stack.len());
        for slot in &mut self.reg_stack[..limit] {
            v.visit_value(slot);
        }
        // 2. Rust-side temporary GC handles.
        for h in &mut self.handles {
            v.visit_value(h);
        }
        #[cfg(feature = "host-source-text")]
        if let Some(gc) = &mut self.explicit_gc {
            for target in &mut gc.kept {
                v.visit_value(target);
            }
        }
        // 3. Realm intrinsics.
        self.intrinsics.visit(v);
        // 4. Cached atom string cells and single-char ASCII string singletons.
        v.visit_ptr_slice(&mut self.atoms.cells);
        v.visit_ptr(&mut self.empty_str);
        v.visit_ptr(&mut self.iter_proto);
        v.visit_ptr(&mut self.host_slots);
        v.visit_ptr_slice(&mut self.ascii_chars[..]);
        // 5. Lazily materialized module string cells across all loaded modules.
        for ms in &mut self.mod_strings {
            v.visit_ptr_slice(ms);
        }
        // 6. Pre-materialized object template slots across all loaded modules.
        for mod_tmpls in &mut self.obj_tmpl_slots {
            for tmpl in mod_tmpls {
                for sv in tmpl.iter_mut() {
                    v.visit_small_value(sv);
                }
            }
        }
        // 7. Pending exception & last throw-site identity (GC-relocated for async/Promise errors).
        v.visit_value(&mut self.pending_exception);
        v.visit_value(&mut self.last_throw_exc);
        // 8. Queued microtasks (Rust VecDeque + pure-C staging buffer).
        for job in &mut self.microtasks {
            v.visit_value(&mut job.callback);
            v.visit_value(&mut job.arg);
            v.visit_ptr(&mut job.child);
        }
        for job in self.c_microtasks.iter_mut() {
            v.visit_value(&mut job.callback);
            v.visit_value(&mut job.arg);
            v.visit_ptr(&mut job.child);
        }
        // 9. The minor collector visits new captures when their owners
        // are promoted. Major collection traces every capture that way.
        if !self.callback_gc.active {
            let prefix = self.bound_callbacks.len() - self.callback_gc.young_count();
            for cb in &mut self.bound_callbacks[..prefix] {
                cb.visit_slots(v);
            }
        }
        for (p, _) in &mut self.proto_root_shapes {
            v.visit_ptr(p);
        }
        // 10. Persistent Tier-3 HostRoot / HostPromise handles.
        for slot in &mut self.host_roots {
            if slot.live {
                v.visit_value(&mut slot.value);
            }
        }
        // 11. Internal Web Core realm bridge slots.
        for slot in &mut self.web_slots {
            v.visit_value(slot);
        }
        // 12. Bounded candidate unhandled rejected Promise pointers.
        for p in &mut self.unhandled_rejections {
            v.visit_ptr(p);
        }
        #[cfg(feature = "host-async-context")]
        if let Some(events) = &mut self.rejection_events {
            for (promise, context) in &mut events.pending {
                v.visit_ptr(promise);
                v.visit_value(context);
            }
            for promise in &mut events.handled {
                v.visit_ptr(promise);
            }
        }
        // 13. Realm-side ES2024 tagged-template object cache.
        for val in self.template_cache.values_mut() {
            v.visit_value(val);
        }
        // 14. Dedicated SSA/JIT GC-traced temporary root stack & prototype handles (`LLP 0029` §3.1/§3.4, `LLP 0032.000` §2.4).
        let jit_limit = self.jit_root_active_len.min(self.jit_root_stack.len());
        for slot in &mut self.jit_root_stack[..jit_limit] {
            v.visit_value(slot);
        }
        for p in &mut self.jit_handles {
            v.visit_ptr(p);
        }
        for (col, entries, _) in &mut self.active_coll_cursors {
            v.visit_ptr(col);
            v.visit_ptr(entries);
        }
    }

    fn begin_minor_gc(&mut self) {
        self.callback_gc.begin_minor(self.bound_callbacks.len());
    }

    fn on_promoted_native_fn(
        &mut self, builtin_id: u32, bound_cap: u32, visitor: &mut dyn SlotVisitor,
    ) -> bool {
        self.callback_gc.trace_promoted(&mut self.bound_callbacks, builtin_id, bound_cap, visitor)
    }

    fn finish_minor_gc(&mut self) -> (usize, Vec<u32>) {
        let gc = &mut self.callback_gc;
        if gc.young_count() == 0 {
            return (0, Vec::new());
        }
        let old_len = self.bound_callbacks.len();
        let result = gc.compact_young(&mut self.bound_callbacks);
        if old_len != self.bound_callbacks.len() {
            gc.begin_shared(
                &mut self.promise_settled,
                &mut self.combinator_remaining,
                &mut self.settled_pins,
                &mut self.counter_pins,
            );
            for cb in &mut self.bound_callbacks {
                gc.remap_shared(cb);
            }
            gc.finish_shared(true, &mut self.promise_settled, &mut self.combinator_remaining);
            self.bound_preset_bytes =
                crate::aux_budget::bound_callbacks_preset_bytes(&self.bound_callbacks);
        }
        result
    }

    fn visit_native_cursors(&mut self, f: &mut dyn FnMut(&mut HeapPtr32, &mut u32)) {
        for (_, entries, idx) in &mut self.active_coll_cursors {
            f(entries, idx);
        }
    }

    fn for_each_active_cursor_col(&self, f: &mut dyn FnMut(HeapPtr32)) {
        for &(col, _, _) in &self.active_coll_cursors {
            f(col);
        }
    }

    fn begin_major_gc(&mut self) {
        self.cap_table.begin_gc_mark();
        self.live_object_shapes.clear();
        self.live_object_shapes_committed = false;
        self.callback_gc.begin(
            &mut self.bound_callbacks,
            &mut self.promise_settled,
            &mut self.combinator_remaining,
            &mut self.settled_pins,
            &mut self.counter_pins,
        );
    }

    fn on_live_native_fn(
        &mut self,
        builtin_id: u32,
        bound_cap: &mut u32,
        visitor: &mut dyn SlotVisitor,
    ) {
        self.callback_gc
            .on_live_native_fn(builtin_id, bound_cap, visitor);
    }

    fn on_live_host_cap(&mut self, builtin_id: u32, slot: u32, aux: u16) {
        if builtin_id == crate::builtins::BuiltinId::InvokeHostCap as u32 {
            self.cap_table.mark_live(slot, aux);
        }
    }

    fn on_live_object_shape(&mut self, shape_id: u32) {
        let word = (shape_id >> 6) as usize;
        if word >= self.live_object_shapes.len() {
            self.live_object_shapes.resize(word + 1, 0);
        }
        self.live_object_shapes[word] |= 1u64 << (shape_id & 63);
    }

    fn finish_major_gc(&mut self, commit: bool) {
        if commit {
            self.cap_table.sweep_unmarked();
            self.live_object_shapes_committed = true;
        } else {
            self.live_object_shapes.clear();
            self.live_object_shapes_committed = false;
        }
        self.callback_gc.finish(
            commit,
            &mut self.bound_callbacks,
            &mut self.promise_settled,
            &mut self.combinator_remaining,
        );
        self.bound_preset_bytes =
            crate::aux_budget::bound_callbacks_preset_bytes(&self.bound_callbacks);
    }
}

unsafe extern "C" {
    pub(crate) fn ibex_dispatch_enter(
        state: *mut VmState,
        ip: *const u8,
        regs: *mut u64,
        cage: *mut u8,
        ics: *mut Pic4,
        budget: u32,
    ) -> i32;
    fn ibex_vm_laser_arith_dispatch_active() -> u32;
}

/// Returns true iff `dispatch.c` was compiled with `IBEX_LASER_ARITH_DISPATCH=1`
/// (Laser A3 inline arithmetic/bitwise/comparison/`IncDec`/`IncAndJLessN8` handlers).
pub fn laser_arith_dispatch_active() -> bool {
    unsafe { ibex_vm_laser_arith_dispatch_active() != 0 }
}
