//! `Vm` JS/native call dispatch and closure frame entry (`call_value`, `construct_closure`, `enter_closure_inner`).

use super::*;

#[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
const FIRST_OSR_SLICE: u32 = 1024;

impl Vm {
    /// Invoke any callable JS `Value` via `[[Call]]` (rejecting class constructors).
    #[inline]
    pub fn call_value(
        &mut self,
        callee: Value,
        this_val: Value,
        args: &[Value],
    ) -> Result<Value, Value> {
        self.call_value_inner(callee, this_val, args, false)
    }
    /// Invoke a constructor (`new` / `super()`) preserving `this_val` and allowing class constructors.
    #[inline]
    pub fn construct_closure(
        &mut self,
        callee: Value,
        this_val: Value,
        args: &[Value],
    ) -> Result<Value, Value> {
        self.call_value_inner(callee, this_val, args, true)
    }
    fn call_value_inner(
        &mut self,
        callee: Value,
        this_val: Value,
        args: &[Value],
        allow_class_ctor: bool,
    ) -> Result<Value, Value> {
        if !callee.is_object() {
            return Err(self.make_type_error("value is not a function"));
        }
        let saved = self.push_root(callee);
        self.push_root(this_val);
        let arg_base = self.roots.handles.len();
        for &a in args {
            self.push_root(a);
        }
        let ptr = self.root_at(saved).as_ptr().unwrap();
        let hdr = unsafe { *(self.heap.ptr_to_raw(ptr) as *const CellHeader) };
        let n = args.len();
        let mut stack_args = [Value::UNDEFINED; 8];
        let mut heap_args: Option<crate::root::VmScratch<Value>> = None;
        let live_args: &[Value] = if n <= 8 {
            for (i, slot) in stack_args.iter_mut().enumerate().take(n) {
                *slot = self.root_at(arg_base + i);
            }
            &stack_args[..n]
        } else {
            let Ok(mut sc) = crate::root::VmScratch::<Value>::try_with_capacity(&mut self.heap, n) else {
                self.heap.latch_oom();
                self.pop_roots(saved);
                self.state.status = DISPATCH_OOM;
                return Err(self.make_range_error("Out of memory"));
            };
            for i in 0..n {
                let v = self.root_at(arg_base + i);
                if sc.try_push(&mut self.heap, v).is_err() {
                    sc.release(&mut self.heap);
                    self.heap.latch_oom();
                    self.pop_roots(saved);
                    self.state.status = DISPATCH_OOM;
                    return Err(self.make_range_error("Out of memory"));
                }
            }
            heap_args = Some(sc);
            heap_args.as_ref().unwrap().as_slice()
        };
        let res = match hdr.kind() {
            Some(CellKind::Closure) => {
                let (fn_id, mod_id) = unsafe {
                    let cl = &*(self.heap.ptr_to_raw(ptr) as *const ClosureCell);
                    (cl.header.extra, cl.module_id)
                };
                let fn_flags = self.modules.get(mod_id as usize)
                    .and_then(|m| m.func_metas.get(fn_id as usize))
                    .map_or(0, |fm| fm.flags);
                if !allow_class_ctor && (fn_flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) != 0 {
                    if let Some(sc) = heap_args {
                        sc.release(&mut self.heap);
                    }
                    self.pop_roots(saved);
                    return Err(self.make_type_error("Class constructor cannot be invoked without 'new'"));
                }
                let code_ptr = match self.ensure_verified_in(mod_id, fn_id) {
                    Ok(p) => p,
                    Err(e) => {
                        if let Some(sc) = heap_args {
                            sc.release(&mut self.heap);
                        }
                        self.pop_roots(saved);
                        return Err(self.make_type_error(&e.to_string()));
                    }
                };
                let live_callee = self.root_at(saved);
                let live_this = self.root_at(saved + 1);
                match self.enter_closure_in(mod_id, fn_id, code_ptr, live_callee, live_this, live_args) {
                    Ok(v) if allow_class_ctor && (fn_flags & ibex_bc::FUNC_FLAG_DERIVED_CTOR) != 0 => {
                        crate::es2024_ops::check_derived_ctor_return(self, v)
                    }
                    Ok(v) => Ok(v),
                    Err(VmError::Thrown(_)) => Err(self.roots.pending_exception),
                    Err(VmError::BudgetExceeded) => {
                        self.state.status = DISPATCH_BUDGET;
                        Err(Value::UNDEFINED)
                    }
                    Err(VmError::OutOfMemory) => {
                        self.state.status = DISPATCH_OOM;
                        Err(Value::UNDEFINED)
                    }
                    Err(e) => Err(self.make_type_error(&e.to_string())),
                }
            }
            Some(CellKind::NativeFn) => {
                let (extra, aux, bound_cap, name_str) = unsafe {
                    let nf = &*(self.heap.ptr_to_raw(ptr) as *const ibex_heap::NativeFnCell);
                    (nf.header.extra, nf.header.aux(), nf.bound_cap, nf.name_str)
                };
                let bid = BuiltinId::from_u32(extra);
                if allow_class_ctor {
                    let live_this = self.root_at(saved + 1);
                    crate::object_es2024::construct_native_builtin(
                        self, bid, aux, name_str, live_this, live_args, bound_cap,
                    )
                } else if bid.requires_new_for(bound_cap) {
                    Err(self.make_type_error("Class constructor cannot be invoked without 'new'"))
                } else {
                    let live_this = self.root_at(saved + 1);
                    if matches!(bid, BuiltinId::FunctionApply | BuiltinId::ReflectApply) {
                        self.continue_apply(|vm| {
                            vm.dispatch_native(bid, aux, name_str, live_this, live_args, bound_cap)
                        })
                    } else {
                        self.dispatch_native(bid, aux, name_str, live_this, live_args, bound_cap)
                    }
                }
            }
            Some(CellKind::Proxy) => {
                let live_this = self.root_at(saved + 1);
                crate::collections::proxy_apply(self, ptr, live_this, live_args)
            }
            Some(CellKind::Object) if !allow_class_ctor && ptr == self.roots.intrinsics.function_proto => Ok(Value::UNDEFINED),
            _ => Err(self.make_type_error("value is not a function")),
        };
        if let Some(sc) = heap_args {
            sc.release(&mut self.heap);
        }
        self.pop_roots(saved);
        res
    }

    fn enter_closure_in(
        &mut self,
        mod_id: u32,
        fn_id: u32,
        code_ptr: *const u8,
        closure_val: Value,
        this_val: Value,
        args: &[Value],
    ) -> Result<Value, VmError> {
        match self.enter_closure_inner(
            mod_id,
            fn_id,
            code_ptr,
            closure_val,
            this_val,
            args,
            false,
        )? {
            RunOutcome::Completed(v) => Ok(v),
            RunOutcome::OutOfFuel => Err(VmError::BudgetExceeded),
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn enter_closure_inner(
        &mut self,
        mod_id: u32,
        fn_id: u32,
        code_ptr: *const u8,
        closure_val: Value,
        this_val: Value,
        args: &[Value],
        allow_pause: bool,
    ) -> Result<RunOutcome, VmError> {
        if self.memory_exhausted() {
            return Err(VmError::OutOfMemory);
        }
        let root_depth_before = self.roots.handles.len();
        let (num_regs, ics_ptr, aot_fn) = {
            let m = self
                .modules
                .get(mod_id as usize)
                .ok_or_else(|| VmError::Internal(format!("module #{mod_id} not loaded")))?;
            let fm = &m.funcs[fn_id as usize];
            (fm.num_regs as usize, fm.ics, fm.aot_fn)
        };
        #[cfg(feature = "jit")]
        let jit_fn = self
            .modules
            .get(mod_id as usize)
            .and_then(|m| m.jit_fns.get(fn_id as usize).copied().flatten());

        self.sync_heap_from_state();

        let prev_active = self.roots.active_frames;
        let prev_entry_fp = self.state.entry_fp;
        let prev_fp = self.state.fp;
        let prev_cur_ip = self.state.cur_ip;
        let prev_mod = self.active_module;
        let reg_offset = if prev_active == 0 {
            0
        } else {
            let top = &self.roots.frames[prev_active - 1];
            let base_addr = self.roots.reg_stack.as_ptr() as usize;
            ((top.regs as usize - base_addr) / core::mem::size_of::<Value>())
                + (top.num_regs as usize)
        };
        let frame_regs = num_regs.max(args.len());
        if frame_regs > u16::MAX as usize
            || reg_offset + frame_regs > self.roots.reg_stack.len()
            || prev_active + 1 >= self.roots.frames.len()
            // Each host-to-JS entry consumes native stack, unlike JS frame pushes.
            || self.nested_rust_depth >= crate::vm::MAX_NATIVE_REENTRIES
        {
            let err = self.make_range_error("Maximum call stack size exceeded");
            self.roots.pending_exception = err;
            return Err(VmError::Thrown(
                "RangeError: Maximum call stack size exceeded".into(),
            ));
        }

        // Preserve all incoming arguments (including rest args beyond num_regs) and clear tail slots.
        self.roots.reg_stack[reg_offset..reg_offset + args.len()].copy_from_slice(args);
        for r in &mut self.roots.reg_stack[reg_offset + args.len()..reg_offset + frame_regs] {
            *r = Value::UNDEFINED;
        }

        let regs_ptr = unsafe { self.roots.reg_stack.as_mut_ptr().add(reg_offset) as *mut u64 };
        let frame_ptr = unsafe { self.roots.frames.as_mut_ptr().add(prev_active) };
        let saved_caller_ip = if prev_active > 0 && !prev_cur_ip.is_null() {
            unsafe { prev_cur_ip.add(1) }
        } else {
            core::ptr::null()
        };
        unsafe {
            *frame_ptr = CallFrame {
                saved_ip: saved_caller_ip,
                saved_regs: core::ptr::null_mut(),
                saved_ics: core::ptr::null_mut(),
                regs: regs_ptr,
                closure: closure_val,
                this_val,
                fn_id,
                num_regs: frame_regs as u16,
                dst_reg: 0,
                call_len: 0,
                argc: args.len() as u32,
                mod_id,
            };
        }
        if self.profiler.is_some() {
            let kind = if prev_active > 0 {
                crate::inspect_hooks::JsBoundaryKind::ReentrantEnter
            } else {
                crate::inspect_hooks::JsBoundaryKind::TopLevelEnter
            };
            self.notify_profiler_js_boundary(kind);
        }
        self.roots.active_frames = prev_active + 1;
        self.state.fp = frame_ptr;
        self.state.entry_fp = frame_ptr;
        self.state.cur_ip = code_ptr;
        self.state.status = DISPATCH_OK;
        self.state.vm_ptr = (self as *mut Vm) as *mut core::ffi::c_void;
        if self.active_module != mod_id || self.state.funcs.is_null() {
            self.activate_module(mod_id);
        }
        self.sync_state_from_heap();

        // @ref LLP 0032.003#2.3 — a second Rust crossing can interrupt
        // the caller's short first OSR sample. Remember only its distance
        // to the poll. The consumed part is settled here as usual.
        #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
        let previous_sample = if prev_active > 0
            && self.state.fuel_slice_granted <= FIRST_OSR_SLICE
            && self.state.fuel_remaining_u64 == u64::MAX
        {
            self.state.fuel_budget_left.min(self.state.fuel_slice_granted)
        } else {
            0
        };
        if prev_active > 0 {
            self.settle_fuel_slice();
            self.nested_rust_depth += 1;
        }
        let prev_allow_pause = self.allow_pause_active;
        self.allow_pause_active = allow_pause && prev_active == 0;
        let mut budget = self.take_fuel_slice();
        // @ref LLP 0032.003#2.3 — give a cold reentrant invocation one early
        // loop sample. Keep finite grants and all later refills unchanged.
        #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
        if prev_active > 0
            && budget > FIRST_OSR_SLICE
            && self.state.fuel_remaining_u64 == u64::MAX
            && self.jit_osr_hook.is_some()
            && aot_fn.is_none()
            && jit_fn.is_none()
        {
            budget = FIRST_OSR_SLICE;
            self.state.fuel_slice_granted = budget;
            self.state.fuel_budget_left = budget;
        }
        if budget == 0 && self.nested_rust_depth > 0 {
            budget = self.take_overdraw_slice();
        }
        if budget == 0 {
            self.allow_pause_active = prev_allow_pause;
            if allow_pause
                && prev_active == 0
                && !self.overdraw_exceeded
                && !self.timed_out
                && !self.interrupted_abort
            {
                if self.last_pause_reason.is_none() {
                    self.last_pause_reason = Some(crate::interrupt::PauseReason::OutOfFuel);
                }
                self.state.cur_ip = code_ptr;
                self.state.paused_regs = regs_ptr;
                self.state.paused_ics = ics_ptr;
                return Ok(RunOutcome::OutOfFuel);
            }
            if self.last_stop_context.is_none() {
                let reason = self.classify_budget_stop_reason();
                self.record_stop_context(reason);
            }
            if prev_active > 0 {
                self.nested_rust_depth -= 1;
            }
            self.roots.active_frames = prev_active;
            self.state.entry_fp = prev_entry_fp;
            self.state.fp = prev_fp;
            self.state.cur_ip = prev_cur_ip;
            if self.active_module != prev_mod {
                self.activate_module(prev_mod);
            }
            if self.overdraw_exceeded {
                self.state.status = DISPATCH_BUDGET;
            } else if prev_active > 0 && self.take_fuel_slice() == 0 {
                if self.nested_rust_depth > 0 {
                    let _ = self.take_overdraw_slice();
                } else {
                    self.install_unwind_sentinel_slice();
                }
            }
            return Err(VmError::BudgetExceeded);
        }

        let cage_ptr = self.state.cage_base;
        #[cfg(feature = "jit")]
        let jit_entry = if aot_fn.is_none()
            && self.state.jit_depth < crate::abi::AOT_MAX_DEPTH
        {
            if jit_fn.is_some() {
                jit_fn
            } else if self.jit_compile_hook.is_some()
                && let Some(m) = self.modules.get_mut(mod_id as usize)
                && let Some(hc) = m.jit_hotness.get_mut(fn_id as usize)
                && *hc != u16::MAX
            {
                *hc = hc.saturating_sub(1);
                if *hc == 0 {
                    unsafe { crate::jit_rt::ibex_slow_jit_compile(self.state.as_ptr(), fn_id) }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };
        #[cfg(not(feature = "jit"))]
        let jit_entry: Option<crate::abi::IbexAotFn> = None;
        let status = if let Some(aot) = aot_fn {
            if self.state.aot_depth >= crate::abi::AOT_MAX_DEPTH {
                let err = self.make_range_error("Maximum call stack size exceeded");
                self.state.exception = err;
                self.state.status = DISPATCH_THROW;
                DISPATCH_THROW
            } else {
                self.state.aot_depth += 1;
                let mut ret_raw = Value::UNDEFINED.raw();
                let st = unsafe { self.enter_aot_fn(aot, frame_ptr, &mut ret_raw) };
                self.state.aot_depth -= 1;
                if st == DISPATCH_OK {
                    self.state.return_val = Value(ret_raw);
                }
                st
            }
        } else if let Some(jf) = jit_entry {
            #[cfg(feature = "jit")]
            {
                // SAFETY: this is the current verified function and its frame is active.
                unsafe { self.run_jit_frame(jf) }
            }
            #[cfg(not(feature = "jit"))]
            {
                let _ = jf;
                unreachable!()
            }
        } else {
            unsafe { self.enter_c_dispatch(code_ptr, regs_ptr, cage_ptr, ics_ptr, budget) }
        };
        let result = self.finish_entry(
            status,
            allow_pause,
            prev_allow_pause,
            prev_active,
            prev_entry_fp,
            prev_fp,
            prev_cur_ip,
            prev_mod,
            root_depth_before,
        )?;
        #[cfg(all(feature = "jit", unix, target_arch = "x86_64"))]
        if previous_sample > 0
            && self.state.fuel_remaining_u64 == u64::MAX
            && self.state.fuel_slice_granted == DEFAULT_FUEL_SLICE
            && self.jit_osr_hook.is_some()
            && matches!(result, RunOutcome::Completed(_))
        {
            static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
            if *ENABLED.get_or_init(|| std::env::var_os("IBEX_JIT_NO_RESUME_SAMPLE").is_none()) {
                self.state.fuel_slice_granted = previous_sample;
                self.state.fuel_budget_left = previous_sample;
            }
        }
        Ok(result)
    }

    /// # Safety
    /// The active frame must belong to this live entry and have a fuel slice.
    #[cfg(feature = "jit")]
    #[inline]
    pub(crate) unsafe fn run_jit_frame(&mut self, entry: crate::abi::IbexAotFn) -> i32 {
        self.state.jit_depth += 1;
        let mut ret = Value::UNDEFINED.raw();
        let status = unsafe { self.enter_aot_fn(entry, self.state.fp, &mut ret) };
        self.state.jit_depth -= 1;
        if status == DISPATCH_OK {
            self.state.return_val = Value(ret);
        }
        status
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn finish_entry(
        &mut self,
        status: i32,
        allow_pause: bool,
        prev_allow_pause: bool,
        prev_active: usize,
        prev_entry_fp: *mut CallFrame,
        prev_fp: *mut CallFrame,
        prev_cur_ip: *const u8,
        prev_mod: u32,
        root_depth_before: usize,
    ) -> Result<RunOutcome, VmError> {
        self.allow_pause_active = prev_allow_pause;
        self.settle_fuel_slice();
        self.sync_heap_from_state();
        if self.profiler.is_some() {
            self.notify_profiler_js_boundary(crate::inspect_hooks::JsBoundaryKind::FrameExit);
        }
        if prev_active > 0 {
            self.nested_rust_depth -= 1;
        }

        if status == DISPATCH_BUDGET
            && allow_pause
            && prev_active == 0
            && !self.overdraw_exceeded
            && !self.timed_out
            && !self.interrupted_abort
        {
            if self.last_pause_reason.is_none() {
                self.last_pause_reason = Some(crate::interrupt::PauseReason::OutOfFuel);
            }
            self.pause_pending = false;
            if (cfg!(debug_assertions) || self.heap.gc_stress) && !self.memory_exhausted() {
                assert_eq!(
                    self.roots.handles.len(),
                    root_depth_before,
                    "enter_closure_inner(OutOfFuel) leaked GC roots"
                );
            }
            return Ok(RunOutcome::OutOfFuel);
        }

        if status == DISPATCH_THROW
            && (self.last_throw_frames.is_empty()
                || self.roots.last_throw_exc.raw() != self.state.exception.raw())
        {
            let exc = self.state.exception;
            self.capture_throw_frames(exc);
        } else if status == DISPATCH_BUDGET && self.last_stop_context.is_none() {
            let reason = self.classify_budget_stop_reason();
            self.record_stop_context(reason);
        } else if status == DISPATCH_OOM && self.last_stop_context.is_none() {
            let src = self.classify_oom_source();
            self.record_stop_context(crate::diagnostics::StopReason::Oom(src));
        }

        self.roots.active_frames = prev_active;
        self.state.entry_fp = prev_entry_fp;
        self.state.fp = prev_fp;
        self.state.cur_ip = prev_cur_ip;
        #[cfg(feature = "jit")]
        if prev_active == 0 && self.state.jit_depth == 0
            && let Some(mut hook) = self.jit_lifecycle_hook.take()
        {
            hook(self, false);
            self.jit_lifecycle_hook = Some(hook);
        }
        if self.active_module != prev_mod {
            self.activate_module(prev_mod);
        }
        if prev_active > 0 {
            if status == DISPATCH_BUDGET || self.overdraw_exceeded {
                self.state.status = DISPATCH_BUDGET;
            } else if self.take_fuel_slice() == 0 {
                if self.nested_rust_depth > 0 {
                    let _ = self.take_overdraw_slice();
                } else {
                    self.install_unwind_sentinel_slice();
                }
            }
        }

        if (cfg!(debug_assertions) || self.heap.gc_stress)
            && !self.memory_exhausted()
            && status != DISPATCH_OOM
        {
            assert_eq!(
                self.roots.handles.len(),
                root_depth_before,
                "enter_closure_inner(status={status}) leaked GC roots"
            );
        }

        match status {
            DISPATCH_OK => Ok(RunOutcome::Completed(self.state.return_val)),
            DISPATCH_THROW => {
                let exc = self.state.exception;
                self.roots.pending_exception = exc;
                // Callers that catch it run no guest `toString`; reporters call `report_thrown`.
                Err(VmError::Thrown(String::new()))
            }
            DISPATCH_OOM => Err(VmError::OutOfMemory),
            DISPATCH_BUDGET => {
                if prev_active == 0 {
                    self.overdraw_exceeded = false;
                    self.pause_pending = false;
                }
                Err(VmError::BudgetExceeded)
            }
            DISPATCH_VERIFY_ERR => Err(VmError::Verify("bytecode verification failed".into())),
            other => Err(VmError::Internal(format!(
                "unexpected dispatch status {other}"
            ))),
        }
    }
}
