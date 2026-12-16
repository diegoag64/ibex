//! @ref LLP 0007.021#2.5 — verified promise callbacks sharing a top-level entry.
//! @ref LLP 0032.002#2.4 — preserve JIT entry and callback warmup across handoffs.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Options {
    handoff: bool,
    renew: bool,
    forward: bool,
    reuse: bool,
    warmup: bool,
}

#[cfg(not(feature = "jit"))]
pub(super) fn select(vm: &Vm, allow_pause: bool) -> Option<Options> {
    if !allow_pause
        || vm.state.fuel_remaining_u64 != u64::MAX
        || (vm.state.c_microtasks_len == 0 && vm.roots.microtasks.is_empty())
    {
        return None;
    }
    Some(Options {
        handoff: true,
        renew: true,
        forward: true,
        reuse: true,
        warmup: false,
    })
}

#[cfg(feature = "jit")]
pub(super) fn select(vm: &Vm, allow_pause: bool) -> Option<Options> {
    if !allow_pause
        || vm.jit_compile_hook.is_none()
        || vm.state.fuel_remaining_u64 != u64::MAX
        || std::env::var_os("IBEX_JIT_NO_STAGED").is_some()
    {
        return None;
    }
    let handoff = std::env::var_os("IBEX_JIT_NO_HANDOFF").is_none();
    let renew = handoff && std::env::var_os("IBEX_JIT_NO_JOB_SLICE").is_none();
    let forward = std::env::var_os("IBEX_JIT_NO_JOB_RESOLVE").is_none();
    let reuse = forward && handoff && std::env::var_os("IBEX_JIT_NO_JOB_REUSE").is_none();
    let warmup = std::env::var_os("IBEX_JIT_NO_JOB_WARMUP").is_none();
    Some(Options {
        handoff,
        renew,
        forward,
        reuse,
        warmup,
    })
}

// @ref LLP 0007.021#2.5 — batch verified continuations on the outer frame.
// @ref LLP 0032.002#2.4 — load each live JIT entry anew and preserve the ordinary exit.
struct VerifiedJob {
    fn_id: u32,
    mod_id: u32,
    code: *const u8,
    ics: *mut crate::abi::Pic4,
    nregs: u16,
    jit: Option<crate::abi::IbexAotFn>,
    #[cfg(feature = "jit")]
    count_down: bool,
}

// Both callers pass a constant frame state. Inline the hot handoff so
// the validator can reuse its guards and return the frame fields in registers.
#[inline(always)]
fn next_verified_job(vm: &Vm, in_frame: bool, _warmup: bool) -> Option<VerifiedJob> {
    let job = vm.roots.microtasks.front()?;
    if !job.child.is_null()
        || !job.callback.is_object()
        || vm.roots.active_frames != usize::from(in_frame)
        || vm.roots.frames.is_empty()
        || vm.profiler.is_some()
        || vm.deadline.is_some()
        || vm.interrupt_handle().is_some()
        || vm.timed_out
        || vm.interrupted_abort
        || vm.pause_pending
        || vm.memory_exhausted()
        || vm.state.fuel_remaining_u64 != u64::MAX
        || vm.heap.gc_stress
        || vm.state.funcs.is_null()
        || (!in_frame && vm.roots.handles.len() + 2 > vm.roots.handles.capacity())
    {
        return None;
    }
    // The job still roots its callback. No safepoint between checking
    // the kind and reading the closure header.
    let raw = vm.heap.ptr_to_raw(job.callback.as_ptr()?);
    let hdr = unsafe { *(raw as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Closure) {
        return None;
    }
    let mod_id = unsafe { (*(raw as *const ibex_heap::ClosureCell)).module_id };
    let fn_id = hdr.extra;
    if mod_id != vm.active_module {
        return None;
    }
    let m = vm.current_module()?;
    let i = fn_id as usize;
    let fm = m.funcs.get(i)?;
    let nregs = fm.num_regs.max(1);
    let code = fm.code;
    let ics = fm.ics;
    if !m.verified[i]
        || code.is_null()
        || fm.aot_fn.is_some()
        || nregs as usize > vm.roots.reg_stack.len()
    {
        return None;
    }
    #[cfg(feature = "jit")]
    let (jit, count_down) = {
        let jit = m.jit_fns[i];
        if vm.state.jit_depth != 0 {
            return None;
        }
        // @ref LLP 0032.002#2.4 — leave the call that can compile or rearm
        // the counter to ordinary entry, with its own frame and live arguments.
        let count_down = jit.is_none() && m.jit_hotness[i] != u16::MAX;
        if count_down && (!_warmup || m.jit_hotness[i] <= 1 || vm.jit_compile_hook.is_none()) {
            return None;
        }
        (jit, count_down)
    };
    #[cfg(not(feature = "jit"))]
    let jit = None;
    Some(VerifiedJob {
        fn_id,
        mod_id,
        code,
        ics,
        nregs,
        jit,
        #[cfg(feature = "jit")]
        count_down,
    })
}

// @ref LLP 0032.002#2.4 — a verified handoff already reserved enough
// queue capacity. Moving jobs cannot change the heap charge or collect.
#[inline(always)]
fn flush_reserved_jobs(vm: &mut Vm) -> Result<(), OutOfMemory> {
    if vm.heap.is_poisoned() {
        return vm.flush_c_microtasks();
    }
    let count =
        (core::mem::take(&mut vm.state.c_microtasks_len) as usize).min(vm.roots.c_microtasks.len());
    debug_assert!(count <= vm.roots.microtasks.capacity() - vm.roots.microtasks.len());
    for slot in &mut vm.roots.c_microtasks[..count] {
        let job = core::mem::take(slot);
        vm.roots.microtasks.push_back(MicrotaskJob {
            callback: job.callback,
            arg: job.arg,
            child: job.child,
            is_reject: false,
        });
    }
    Ok(())
}

#[inline(never)]
pub(super) fn drain_verified_jobs(
    vm: &mut Vm,
    options: Options,
) -> Result<Option<DrainStepOutcome>, VmError> {
    let Options {
        handoff,
        renew,
        forward,
        reuse,
        warmup,
    } = options;
    loop {
        if vm.state.c_microtasks_len != 0 {
            if vm.roots.microtasks.len() + vm.state.c_microtasks_len as usize
                > vm.roots.microtasks.capacity()
            {
                break;
            }
            flush_reserved_jobs(vm).map_err(|_| VmError::OutOfMemory)?;
        }
        let Some(mut next) = next_verified_job(vm, false, warmup) else {
            break;
        };
        let mod_id = next.mod_id;
        vm.sync_heap_from_state();
        vm.sync_state_from_heap();
        vm.state.vm_ptr = (vm as *mut Vm).cast();
        vm.charge_fuel(1)?;
        let mut job = vm.roots.microtasks.pop_front().unwrap();
        let mut scope = vm.root_scope();
        let callback = scope.root(job.callback);
        let arg = scope.root(job.arg);
        let vm = scope.vm();
        let depth = vm.roots.handles.len();
        let prev_entry_fp = vm.state.entry_fp;
        let prev_fp = vm.state.fp;
        let prev_ip = vm.state.cur_ip;
        let prev_pause = vm.allow_pause_active;
        let generation = vm.shapes.shape_generation;
        // Bound the delay before the outer exit can reclaim retired JIT slabs.
        let mut left = if renew {
            128
        } else if handoff {
            32
        } else {
            1
        };
        let mut budget = vm.take_fuel_slice();
        let status = loop {
            let vm = scope.vm();
            let VerifiedJob {
                fn_id,
                nregs,
                code,
                ics,
                jit,
                #[cfg(feature = "jit")]
                count_down,
                ..
            } = next;
            // Only a charged, dequeued job counts. No guest code ran since
            // validation, and even a direct resolution consumes this call.
            #[cfg(feature = "jit")]
            if count_down {
                vm.modules[mod_id as usize].jit_hotness[fn_id as usize] -= 1;
            }
            // @ref LLP 0032.002#2.4 — a direct resolver with no allocation
            // or barrier can leave the preceding frame installed. Both
            // callback and argument are rooted for this job.
            let mut resolver = if forward && nregs == 5 && jit.is_none() {
                forward::target(vm, fn_id, job.callback)
            } else {
                None
            };
            let resolved = reuse
                && vm.roots.active_frames == 1
                && forward::try_reuse(vm, &mut resolver, job.arg);
            let status = if resolved {
                DISPATCH_OK
            } else {
                vm.roots.reg_stack[0] = job.arg;
                vm.roots.reg_stack[1..nregs as usize].fill(Value::UNDEFINED);
                let regs = vm.roots.reg_stack.as_mut_ptr().cast();
                vm.roots.frames[0] = crate::abi::CallFrame {
                    saved_ip: core::ptr::null(),
                    saved_regs: core::ptr::null_mut(),
                    saved_ics: core::ptr::null_mut(),
                    regs,
                    closure: job.callback,
                    this_val: Value::UNDEFINED,
                    fn_id,
                    num_regs: nregs,
                    dst_reg: 0,
                    call_len: 0,
                    argc: 1,
                    mod_id,
                };
                vm.roots.active_frames = 1;
                vm.state.fp = vm.roots.frames.as_mut_ptr();
                vm.state.entry_fp = vm.state.fp;
                vm.state.cur_ip = code;
                vm.state.status = DISPATCH_OK;
                vm.allow_pause_active = true;
                let cage = vm.state.cage_base;
                // Same-module verified code and ICs. The frame and both live values
                // are rooted before the single active C entry (LLP 0015 §4.2).
                #[cfg(feature = "jit")]
                let native_result = jit.map(|entry| unsafe { vm.run_jit_frame(entry) });
                #[cfg(not(feature = "jit"))]
                let native_result = None;
                if let Some(status) = native_result {
                    status
                } else if resolver.is_some_and(|p| forward::resolve(vm, p, job.arg)) {
                    vm.state.cur_ip = code.wrapping_add(forward::RETURN_PC);
                    DISPATCH_OK
                } else {
                    unsafe { vm.enter_c_dispatch(code, regs, cage, ics, budget) }
                }
            };
            left -= 1;
            // Keep the frame active only on an ordinary return. A change to
            // shape IDs must reach the lifecycle hook before the next entry.
            if status != DISPATCH_OK
                || left == 0
                || vm.active_module != mod_id
                || vm.state.status != DISPATCH_OK
                || vm.state.fp != vm.state.entry_fp
                || vm.shapes.shape_generation != generation
                || vm.roots.handles.len() != depth
                || vm.heap.remembered_overflow
                || vm.roots.microtasks.len() + vm.state.c_microtasks_len as usize
                    > vm.roots.microtasks.capacity()
            {
                break status;
            }
            // The previous handoff already synchronized the cursor. A
            // reused frame can only stage jobs in the fixed-size queue.
            if !resolved {
                vm.sync_heap_from_state();
                // The dispatch heap limit must still fit after any host allocations.
                let room = vm
                    .heap
                    .max_heap_bytes
                    .saturating_sub(vm.heap.charged_bytes());
                if vm.state.nursery_end.saturating_sub(vm.state.nursery_ptr) as usize > room {
                    break status;
                }
            }
            if vm.state.c_microtasks_len != 0 && flush_reserved_jobs(vm).is_err() {
                break DISPATCH_OOM;
            }
            let Some(target) = next_verified_job(vm, true, warmup) else {
                break status;
            };
            // Same one-tick charge as charge_fuel(1). The guards above ruled
            // out finite fuel, an interrupt, or a deadline before dequeueing.
            budget = if renew && !vm.overdraw_slice_active {
                vm.renew_job_slice()
            } else {
                vm.settle_fuel_slice();
                vm.state.fuel_spent = vm.state.fuel_spent.saturating_add(1);
                vm.take_fuel_slice()
            };
            next = target;
            job = vm.roots.microtasks.pop_front().unwrap();
            scope.set(callback, job.callback);
            scope.set(arg, job.arg);
        };
        let vm = scope.vm();
        let outcome = vm.finish_entry(
            status,
            true,
            prev_pause,
            0,
            prev_entry_fp,
            prev_fp,
            prev_ip,
            mod_id,
            depth,
        );
        match outcome {
            Ok(RunOutcome::Completed(_)) => (),
            Ok(RunOutcome::OutOfFuel) => {
                return Ok(Some(DrainStepOutcome::PausedFrame(HeapPtr32::NULL)));
            }
            Err(VmError::Thrown(msg)) => {
                let exc = vm.roots.pending_exception;
                clear_throw_status(vm);
                vm.roots.pending_exception = exc;
                return Err(VmError::Thrown(msg));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(None)
}
