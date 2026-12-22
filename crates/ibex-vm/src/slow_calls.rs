//! Slow-path closure, cell, native call, construct, and builtin FFI entry points.

use super::*;

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_closure(
    state: *mut VmState,
    fn_id: u32,
    num_upvals: u32,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let Ok(ptr) = vm.alloc_gc(closure_size(num_upvals as u16)) else {
        vm.state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    let fproto = vm.roots.intrinsics.function_proto;
    unsafe {
        let raw = vm.heap.ptr_to_raw(ptr);
        let cl = raw as *mut ClosureCell;
        (*cl).header = CellHeader::new(CellKind::Closure, 0, num_upvals as u16, fn_id);
        (*cl).proto = fproto;
        (*cl).instance_shape = 0;
        (*cl).props = HeapPtr32::NULL;
        (*cl).module_id = vm.active_module;
        let uvs = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<ClosureCell>()) as *mut SmallValue,
            num_upvals as usize,
        );
        uvs.fill(SmallValue::UNDEFINED);
    }
    Value::from_object(ptr).raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_closure1(
    state: *mut VmState,
    fn_id: u32,
    uv0_raw: u64,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let mut scope = vm.root_scope();
    let h_uv0 = scope.root(Value(uv0_raw));
    let Ok(ptr) = scope.vm().alloc_gc(closure_size(1)) else {
        scope.vm().state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    let fproto = scope.vm_ref().roots.intrinsics.function_proto;
    let active_mod = scope.vm_ref().active_module;
    unsafe {
        let raw = scope.vm_ref().heap.ptr_to_raw(ptr);
        let cl = raw as *mut ClosureCell;
        (*cl).header = CellHeader::new(CellKind::Closure, 0, 1, fn_id);
        (*cl).proto = fproto;
        (*cl).instance_shape = 0;
        (*cl).props = HeapPtr32::NULL;
        (*cl).module_id = active_mod;
        *(raw.add(core::mem::size_of::<ClosureCell>()) as *mut SmallValue) = SmallValue::UNDEFINED;
    }
    let h_cl = scope.root(Value::from_object(ptr));
    let uv0_live = scope.get(h_uv0);
    let sv_live = match scope.vm().pack_small_value(uv0_live) {
        Ok(s) => s,
        Err(_) => {
            scope.vm().state.status = DISPATCH_OOM;
            return Value::UNDEFINED.raw();
        }
    };
    let ptr_live = scope.get_ptr(h_cl);
    unsafe {
        let raw = scope.vm_ref().heap.ptr_to_raw(ptr_live);
        *(raw.add(core::mem::size_of::<ClosureCell>()) as *mut SmallValue) = sv_live;
    }
    scope.vm().heap.write_barrier_sv(ptr_live, sv_live);
    Value::from_object(ptr_live).raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_cell(state: *mut VmState, init_raw: u64) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let mut scope = vm.root_scope();
    let h_init = scope.root(Value(init_raw));
    let Ok(ptr) = scope.vm().alloc_gc(core::mem::size_of::<UpvalCell>()) else {
        scope.vm().state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    unsafe {
        let cell = scope.vm_ref().heap.ptr_to_raw(ptr) as *mut UpvalCell;
        (*cell).header = CellHeader::new(CellKind::UpvalCell, 0, 0, 0);
        (*cell).value = SmallValue::UNDEFINED;
        (*cell).pad = 0;
    }
    let h_cell = scope.root(Value::from_cell(ptr));
    let init_live = scope.get(h_init);
    let sv_live = match scope.vm().pack_small_value(init_live) {
        Ok(s) => s,
        Err(_) => {
            scope.vm().state.status = DISPATCH_OOM;
            return Value::UNDEFINED.raw();
        }
    };
    let ptr_live = scope.get_ptr(h_cell);
    unsafe {
        let cell = scope.vm_ref().heap.ptr_to_raw(ptr_live) as *mut UpvalCell;
        (*cell).value = sv_live;
    }
    scope.vm().heap.write_barrier_sv(ptr_live, sv_live);
    Value::from_cell(ptr_live).raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_store_cell(
    state: *mut VmState,
    cell_raw: u64,
    val_raw: u64,
) -> i32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let cell_v = Value(cell_raw);
    let val_v = Value(val_raw);
    let Some(_ptr) = cell_v.as_ptr() else {
        return 0;
    };
    let mut scope = vm.root_scope();
    let h_cell = scope.root(cell_v);
    let _h_val = scope.root(val_v);
    let Ok(sv) = scope.vm().pack_small_value(val_v) else {
        scope.vm().state.status = DISPATCH_OOM;
        return 1;
    };
    let ptr_live = scope.get_ptr(h_cell);
    unsafe {
        let cell = scope.vm_ref().heap.ptr_to_raw(ptr_live) as *mut UpvalCell;
        (*cell).value = sv;
    }
    scope.vm().heap.write_barrier_sv(ptr_live, sv);
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_box_double(state: *mut VmState, val: f64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match vm.pack_small_value(Value::from_f64(val)) {
        Ok(sv) => sv.0,
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_verify_fn(state: *mut VmState, fn_id: u32) -> *const u8 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match vm.ensure_verified(fn_id) {
        Ok(ptr) => ptr,
        Err(_) => {
            vm.state.status = DISPATCH_VERIFY_ERR;
            core::ptr::null()
        }
    }
}

/// @ref LLP 0005.001#tier-1--rootscope-scope-branded-handlescope-and-from-space-poisoning — RootScope on native call slow paths
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_call_native(
    state: *mut VmState,
    callee_raw: u64,
    this_raw: u64,
    args_ptr: *const u64,
    argc: u32,
) -> u64 {
    // A native call from a helper or compiled caller always needs its result.
    unsafe { call_native(state, callee_raw, this_raw, args_ptr, argc, false) }
}

// PREP_SLOW publishes the exact bytecode call site on interpreter entry.
#[unsafe(no_mangle)]
unsafe extern "C" fn ibex_slow_call_native_dispatch(
    state: *mut VmState,
    callee_raw: u64,
    this_raw: u64,
    args_ptr: *const u64,
    argc: u32,
) -> u64 {
    unsafe { call_native(state, callee_raw, this_raw, args_ptr, argc, true) }
}

#[inline]
unsafe fn unused_result(vm: &mut Vm, dispatch: bool, builtin: BuiltinId) -> bool {
    use std::sync::OnceLock;
    if !dispatch || vm.available_fuel() != u64::MAX {
        return false;
    }
    static EXEC: OnceLock<bool> = OnceLock::new();
    static REPLACE: OnceLock<bool> = OnceLock::new();
    let argc = match builtin {
        BuiltinId::RegExpExec
            if *EXEC.get_or_init(|| std::env::var_os("IBEX_JIT_NO_UNREAD_EXEC").is_none()) => 1,
        BuiltinId::StringReplace
            if *REPLACE.get_or_init(|| std::env::var_os("IBEX_JIT_NO_UNREAD_REPLACE").is_none()) => 2,
        BuiltinId::StringSplit => 1,
        _ => return false,
    };
    // SAFETY: interpreter dispatch publishes the active frame and its
    // verified call site together. Helpers never enter this path.
    let Some(fp) = (unsafe { vm.state.fp.as_ref() }) else {
        return false;
    };
    let Some(module) = vm.modules.get_mut(fp.module_id() as usize) else {
        return false;
    };
    module.unread_native_call(fp.fn_id, vm.state.cur_ip, argc)
}

// @ref LLP 0003#2 — only the interpreter can supply the actual bytecode destination.
unsafe fn call_native(
    state: *mut VmState,
    callee_raw: u64,
    this_raw: u64,
    args_ptr: *const u64,
    argc: u32,
    dispatch: bool,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_call_cnt += 1;
    // @ref LLP 0003#2 — these one-argument trials permit neither guest
    // callbacks nor collection. A miss must leave the rooted call intact.
    if argc == 1
        && !args_ptr.is_null()
        && Value(callee_raw).is_object()
        && let Some(ptr) = Value(callee_raw).as_ptr()
        && let Some(header) = unsafe { (vm.heap.ptr_to_raw(ptr) as *const CellHeader).as_ref() }.copied()
        && header.kind() == Some(CellKind::NativeFn)
        && vm.profiler.is_none()
    {
        let input = Value(unsafe { *args_ptr });
        let result = if header.extra == BuiltinId::RegExpExec as u32
            && unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).bound_cap } == 0
            && Value(this_raw).is_object()
            && let Some(trial) = vm.regexp_trial
            && vm.subsystems.regexp.is_some_and(|active| core::ptr::eq(active, trial.hooks))
        {
            let discard = input.is_string()
                && unsafe { unused_result(vm, dispatch, BuiltinId::RegExpExec) };
            (trial.exec)(vm, Value(this_raw), input, discard)
        } else if (header.extra == BuiltinId::RegExpTest as u32
            || header.extra == BuiltinId::StringMatch as u32)
            && unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).bound_cap } == 0
            && let Some(trial) = vm.regexp_trial
        {
            if header.extra == BuiltinId::RegExpTest as u32 {
                (trial.read)(vm, Value(this_raw), input, true)
            } else {
                (trial.read)(vm, input, Value(this_raw), false)
            }
        } else if header.extra == BuiltinId::JsonParse as u32
            && unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const NativeFnCell)).bound_cap } == 0
            && let Some((hooks, trial)) = vm.json_trial
            && vm.subsystems.json.is_some_and(|active| core::ptr::eq(active, hooks))
        {
            trial(vm, input)
        } else {
            None
        };
        if let Some(value) = result {
            vm.slow_stats.record_native_call(header.extra);
            if vm.sync_atom_aux_bytes().is_err() {
                return Value::UNDEFINED.raw();
            }
            return value.raw();
        }
    }
    // @ref LLP 0003#7 — project only an unbound intrinsic with a primitive
    // subject. On any miss keep the original call, arguments and cursor.
    #[cfg(not(feature = "jit"))]
    if argc == 2
        && !args_ptr.is_null()
        && Value(this_raw).is_string()
        && Value(unsafe { *args_ptr.add(1) }).is_object()
        && crate::collections::collections_builtins::is_intrinsic_native(
            vm, Value(callee_raw), BuiltinId::StringReplace,
        )
        && let Some(trial) = vm.regexp_trial
        && let Some(out) = (trial.project)(
            vm, Value(this_raw), Value(unsafe { *args_ptr }), Value(unsafe { *args_ptr.add(1) }),
        )
    {
        vm.slow_stats.record_native_call(BuiltinId::StringReplace as u32);
        if vm.sync_atom_aux_bytes().is_err() { return Value::UNDEFINED.raw(); }
        return out.raw();
    }
    // @ref LLP 0003#2 — only the interpreter publishes a proven-unused
    // destination. A declined trial must run the complete rooted call.
    if argc == 2
        && !args_ptr.is_null()
        && Value(this_raw).is_string()
        && crate::collections::collections_builtins::is_intrinsic_native(
            vm, Value(callee_raw), BuiltinId::StringReplace,
        )
        && unsafe { unused_result(vm, dispatch, BuiltinId::StringReplace) }
        && let Some(trial) = vm.regexp_trial
        && (trial.replace)(
            vm, Value(this_raw), Value(unsafe { *args_ptr }), Value(unsafe { *args_ptr.add(1) }),
        ).is_some()
    {
        vm.slow_stats.record_native_call(BuiltinId::StringReplace as u32);
        // As in dispatch_native, a synchronization failure publishes OOM.
        let _ = vm.sync_atom_aux_bytes();
        return Value::UNDEFINED.raw();
    }
    // @ref LLP 0003#2 — only the single-argument intrinsic may skip its output.
    if argc == 1
        && !args_ptr.is_null()
        && Value(this_raw).is_string()
        && crate::collections::collections_builtins::is_intrinsic_native(
            vm, Value(callee_raw), BuiltinId::StringSplit,
        )
        && Value(unsafe { *args_ptr }).is_object()
        && unsafe { unused_result(vm, dispatch, BuiltinId::StringSplit) }
        && let Some(trial) = vm.regexp_trial
        && (trial.split)(
            vm, Value(this_raw), Value(unsafe { *args_ptr }),
        ).is_some()
    {
        vm.slow_stats.record_native_call(BuiltinId::StringSplit as u32);
        let _ = vm.sync_atom_aux_bytes();
        return Value::UNDEFINED.raw();
    }
    unsafe { rooted_native(vm, callee_raw, this_raw, args_ptr, argc) }
}

// @ref LLP 0003#2 — leaf trials never need the rooted argument frame.
#[cfg_attr(feature = "jit", inline(never))]
#[cfg_attr(not(feature = "jit"), inline(always))]
unsafe fn rooted_native(
    vm: &mut Vm,
    callee_raw: u64,
    this_raw: u64,
    args_ptr: *const u64,
    argc: u32,
) -> u64 {
    let mut scope = vm.root_scope();
    let h_callee = scope.root(Value(callee_raw));
    let h_this = scope.root(Value(this_raw));
    let n = argc as usize;
    let h_args = if n > 0 && !args_ptr.is_null() {
        let slice = unsafe { core::slice::from_raw_parts(args_ptr as *const Value, n) };
        scope.root_slice(slice)
    } else {
        scope.root_slice(&[])
    };

    let live_callee = scope.get(h_callee);
    let live_this = scope.get(h_this);
    let mut stack_args = [Value::UNDEFINED; 8];
    let mut heap_args: Option<crate::root::VmScratch<Value>> = None;
    let live_args: &[Value] = if n <= 8 {
        for (i, slot) in stack_args.iter_mut().enumerate().take(n) {
            *slot = scope.slice_get(h_args, i);
        }
        &stack_args[..n]
    } else {
        match scope.try_slice_to_scratch(h_args) {
            Ok(s) => {
                heap_args = Some(s);
                heap_args.as_ref().unwrap().as_slice()
            }
            Err(_) => {
                scope.vm().state.status = DISPATCH_OOM;
                return Value::UNDEFINED.raw();
            }
        }
    };
    let res = if live_callee.is_object() {
        let ptr = live_callee.as_ptr().unwrap();
        let hdr = unsafe { *(scope.vm_ref().heap.ptr_to_raw(ptr) as *const CellHeader) };
        match hdr.kind() {
            Some(CellKind::NativeFn) => {
                let (extra, aux, bound_cap, name_str) = unsafe {
                    let nf = &*(scope.vm_ref().heap.ptr_to_raw(ptr) as *const NativeFnCell);
                    (nf.header.extra, nf.header.aux(), nf.bound_cap, nf.name_str)
                };
                let bid = BuiltinId::from_u32(extra);
                scope.vm().slow_stats.record_native_call(extra);
                if bid == BuiltinId::ArrayFill
                    && crate::fast_paths::defer_array_fill(scope.vm(), live_callee, live_this, live_args)
                {
                    Err(Value::UNDEFINED)
                } else if bid.requires_new_for(bound_cap) {
                    Err(scope
                        .vm()
                        .make_type_error("Class constructor cannot be invoked without 'new'"))
                } else {
                    scope
                        .vm()
                        .dispatch_native(bid, aux, name_str, live_this, live_args, bound_cap)
                }
            }
            Some(CellKind::Proxy) => {
                crate::collections::proxy_apply(scope.vm(), ptr, live_this, live_args)
            }
            Some(CellKind::Closure) => scope.vm().call_value(live_callee, live_this, live_args),
            Some(CellKind::Object) if ptr == scope.vm_ref().roots.intrinsics.function_proto => Ok(Value::UNDEFINED),
            _ => Err(scope.vm().make_type_error("value is not a function")),
        }
    } else {
        Err(scope.vm().make_type_error("value is not a function"))
    };
    if let Some(s) = heap_args {
        s.release(&mut scope.vm().heap);
    }
    match res {
        Ok(v) => v.raw(),
        Err(exc) => {
            let vm = scope.vm();
            if vm.overdraw_exceeded || vm.timed_out || vm.state.status == DISPATCH_BUDGET {
                vm.state.status = DISPATCH_BUDGET;
            } else if vm.state.status != DISPATCH_OOM {
                set_throw(vm, exc);
            }
            Value::UNDEFINED.raw()
        }
    }
}

/// Begin a Proxy call that missed the trap cache. Returns 1 with
/// `[trap, handler, target, thisArgument, argumentsList]` in `out` when the dispatcher must push
/// the trap's frame. Otherwise the call is over and `out[0]` is its result.
///
/// @ref LLP 0001#8 — the trap frame keeps the resolved trap and its arguments across a pause
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_begin_proxy_apply(
    state: *mut VmState,
    proxy_raw: u64,
    this_raw: u64,
    args_ptr: *const u64,
    argc: u32,
    out: *mut u64,
) -> i32 {
    use crate::proxy::ProxyApply;
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_call_cnt += 1;
    let args = if argc == 0 {
        &[][..]
    } else {
        unsafe { core::slice::from_raw_parts(args_ptr as *const Value, argc as usize) }
    };
    let proxy = Value(proxy_raw).as_ptr().unwrap();
    let res = match crate::proxy::begin_proxy_apply(vm, proxy, Value(this_raw), args) {
        // The lookup can swallow a refused or throwing guest call. Do not enter the trap then.
        Ok(ProxyApply::Trap(_)) if vm.end_turn_if_spent() || vm.state.status != DISPATCH_OK => Ok(Value::UNDEFINED),
        Ok(ProxyApply::Trap(call)) => {
            let mut scope = vm.root_scope();
            let roots = call.map(|v| scope.root(v));
            let ready = trap_frame_fits(scope.vm(), call[0], 0);
            let call = roots.map(|h| scope.get(h));
            if ready {
                unsafe { core::ptr::copy_nonoverlapping(call.as_ptr() as *const u64, out, 5) };
                return 1;
            }
            let [trap, handler, target, this, list] = call;
            scope.vm().call_value(trap, handler, &[target, this, list])
        }
        Ok(ProxyApply::Done(v)) => Ok(v),
        Err(exc) => Err(exc),
    };
    unsafe { *out = crate::slow::settle_slow_call(vm, res) };
    2
}

/// Whether the dispatcher can enter `trap` as an ordinary call from the current frame.
fn trap_frame_fits(vm: &mut Vm, trap: Value, extra: u16) -> bool {
    let Some(ptr) = trap.as_ptr().filter(|_| trap.is_object()) else {
        return false;
    };
    let cell = vm.heap.ptr_to_raw(ptr);
    if unsafe { (*(cell as *const CellHeader)).kind() } != Some(CellKind::Closure) {
        return false;
    }
    let (fn_id, mod_id) = unsafe {
        let cl = &*(cell as *const ClosureCell);
        (cl.header.extra, cl.module_id)
    };
    if mod_id != vm.state.cur_module_id || vm.ensure_verified_in(mod_id, fn_id).is_err() {
        return false;
    }
    let fm = &vm.modules[mod_id as usize].funcs[fn_id as usize];
    // @ref LLP 0032.003#2.1 — dispatch owns the call tick and the
    // post-trap check, including after a compiled read exits to the VM.
    let Some(num_regs) = fm.num_regs.max(3).checked_add(extra) else { return false };
    let fp = vm.state.fp;
    (fm.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR) == 0 && unsafe {
        fp.add(1) < vm.state.frames_end
            && vm.state.reg_stack_end.offset_from((*fp).regs.add(usize::from((*fp).num_regs))) >= num_regs as isize
    }
}

/// A miss includes the first named read, an empty handler hint and a numeric key
/// that needs allocation. None of these changes the cost of entering the trap.
/// @ref LLP 0001#8 — preserve the lookup and normalized arguments across a pause
///
/// # Safety
/// The dispatcher supplies an active state, a Proxy, and a module string index,
/// -1 for a computed key or -2 for length. Consume the five outputs before GC.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_begin_proxy_get(
    state: *mut VmState,
    proxy_raw: u64,
    key_raw: u64,
    name: i32,
    out: *mut u64,
) -> i32 {
    use crate::proxy::ProxyGet;
    let mut guard = unsafe { vm_from_state(state) };
    let vm = &mut *guard;
    let mut proxy = Value(proxy_raw);
    let atom = if name >= 0 {
        vm.slow_get_by_id_cnt += 1;
        let Some(atom) = vm.resolve_mod_atom(name as u32) else {
            vm.state.status = DISPATCH_OOM;
            return 0;
        };
        atom
    } else if name == -2 {
        vm.slow_stats.get_length += 1;
        vm.wk.length
    } else {
        vm.slow_stats.get_by_val += 1;
        // ToPropertyKey may run guest code, move or revoke the receiver.
        let mut scope = vm.root_scope();
        let saved = scope.root(proxy);
        let atom = match crate::es2024_wave2::to_property_key_atom(scope.vm(), Value(key_raw)) {
            Ok(atom) => atom,
            Err(err) => {
                if scope.vm_ref().state.status != DISPATCH_OOM {
                    scope.vm().record_throw(err);
                }
                return 0;
            }
        };
        if scope.vm_ref().roots.atoms.is_oom() || scope.vm().sync_atom_aux_bytes().is_err() {
            scope.vm().state.status = DISPATCH_OOM;
            return 0;
        }
        proxy = scope.get(saved);
        atom
    };
    let resolved = crate::proxy::begin_proxy_get(vm, proxy.as_ptr().unwrap(), atom, proxy);
    if name >= 0 {
        crate::object_fast::sync_proxy_mod_str_cached(vm, name as u32, atom);
    }
    let result = match resolved {
        Ok(ProxyGet::Trap(_)) if vm.end_turn_if_spent() || vm.state.status != DISPATCH_OK => return 0,
        Ok(ProxyGet::Trap(call)) => {
            let mut scope = vm.root_scope();
            let roots = call.map(|v| scope.root(v));
            let raw = scope.vm_ref().heap.ptr_to_raw(call[2].as_ptr().unwrap());
            let kind = unsafe { (*raw.cast::<CellHeader>()).kind() };
            let ready = matches!(kind, Some(CellKind::Object | CellKind::Array))
                && trap_frame_fits(scope.vm(), call[0], 2);
            let call = roots.map(|h| scope.get(h));
            if ready {
                unsafe { core::ptr::copy_nonoverlapping(call.as_ptr().cast::<u64>(), out, 5) };
                return 1;
            }
            crate::proxy::call_proxy_get(scope.vm(), atom, call)
        }
        Ok(ProxyGet::Done(v)) => Ok(v),
        Err(e) => Err(e),
    };
    unsafe { *out = crate::slow::settle_slow_call(vm, result) };
    0
}

/// # Safety
/// The caller has already popped the trap. The target, normalized property key
/// and result are live values from that frame, passed before any other VM work.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_finish_proxy_get(
    state: *mut VmState,
    target: u64,
    key: u64,
    value: u64,
) -> u64 {
    let mut guard = unsafe { vm_from_state(state) };
    let vm = &mut *guard;
    let atom = crate::collections::prop_key_to_atom(vm, Value(key));
    if vm.roots.atoms.is_oom() || vm.sync_atom_aux_bytes().is_err() {
        vm.state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    }
    let res = crate::proxy::verify_proxy_get_invariants(vm, Value(target), atom, Value(key), Value(value));
    crate::slow::settle_slow_call(vm, res)
}

/// Estimate inline slot capacity for a constructor by counting distinct `PutById` property
/// atoms written to `this` (from `LoadThis` and `Mov` aliases) in its bytecode.
/// Returns `0` when no direct `this.<prop> = ...` stores exist; otherwise an even cap in `2..=32`.
fn estimate_ctor_inline_cap(code: &[u8]) -> u16 {
    let mut this_regs = [0u64; 4];
    let mut atoms = [0u16; 32];
    let mut n_atoms = 0usize;
    let mut pc = 0usize;
    while pc < code.len() {
        let Ok(inst) = ibex_bc::decode_inst(code, pc) else {
            break;
        };
        let op = inst.op;
        match op {
            ibex_bc::DecodedOp::LoadThis(dst) => {
                this_regs[(dst >> 6) as usize] |= 1u64 << (dst & 63);
            }
            ibex_bc::DecodedOp::Mov { dst, src } => {
                let is_this = (this_regs[(src >> 6) as usize] & (1u64 << (src & 63))) != 0;
                if is_this {
                    this_regs[(dst >> 6) as usize] |= 1u64 << (dst & 63);
                } else {
                    this_regs[(dst >> 6) as usize] &= !(1u64 << (dst & 63));
                }
            }
            ibex_bc::DecodedOp::PutById { obj, atom, .. } => {
                if (this_regs[(obj >> 6) as usize] & (1u64 << (obj & 63))) != 0
                    && !atoms[..n_atoms].contains(&atom)
                    && n_atoms < atoms.len()
                {
                    atoms[n_atoms] = atom;
                    n_atoms += 1;
                }
            }
            ibex_bc::DecodedOp::GetUpvals { dst, count, .. } => {
                for r in dst..dst.saturating_add(count) {
                    this_regs[(r >> 6) as usize] &= !(1u64 << (r & 63));
                }
            }
            _ => {
                if let Some(opcode) = ibex_bc::Opcode::from_u8(code[pc]) {
                    for operand in opcode.spec().operands {
                        if matches!(
                            operand.kind,
                            ibex_bc::OperandKind::RegDst | ibex_bc::OperandKind::RegInOut
                        ) {
                            let r = code[pc + operand.byte_offset as usize];
                            this_regs[(r >> 6) as usize] &= !(1u64 << (r & 63));
                        }
                    }
                }
            }
        }
        pc += inst.len;
    }
    if n_atoms == 0 {
        0
    } else {
        (((n_atoms as u16) + 1) & !1).clamp(2, 32)
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_construct(
    state: *mut VmState,
    callee_raw: u64,
    args_ptr: *const u64,
    argc: u32,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let mut scope = vm.root_scope();
    let h_callee = scope.root(Value(callee_raw));
    let n = argc as usize;
    let h_args = if n > 0 && !args_ptr.is_null() {
        let slice = unsafe { core::slice::from_raw_parts(args_ptr as *const Value, n) };
        scope.root_slice(slice)
    } else {
        scope.root_slice(&[])
    };
    let live_callee = scope.get(h_callee);
    if !live_callee.is_object() {
        let err = scope.vm().make_type_error("constructor is not a function");
        set_throw(scope.vm(), err);
        return Value::UNDEFINED.raw();
    }
    let ptr = live_callee.as_ptr().unwrap();
    let hdr = unsafe { *(scope.vm_ref().heap.ptr_to_raw(ptr) as *const CellHeader) };
    scope.vm().slow_stats.record_construct(hdr);
    if hdr.kind() == Some(CellKind::Proxy) {
        let Ok(live_args) = scope.try_slice_to_scratch(h_args) else {
            scope.vm().state.status = DISPATCH_OOM;
            return Value::UNDEFINED.raw();
        };
        let nt = scope.get(h_callee);
        let out = crate::proxy::proxy_construct(scope.vm(), ptr, live_args.as_slice(), nt);
        live_args.release(&mut scope.vm().heap);
        return match out {
            Ok(v) => v.raw(),
            Err(exc) => {
                let vm = scope.vm();
                if vm.overdraw_exceeded || vm.timed_out || vm.state.status == DISPATCH_BUDGET {
                    vm.state.status = DISPATCH_BUDGET;
                } else if vm.state.status != DISPATCH_OOM {
                    set_throw(vm, exc);
                }
                Value::UNDEFINED.raw()
            }
        };
    }
    if hdr.kind() == Some(CellKind::NativeFn) {
        let (extra, aux, bound_cap, name_str) = unsafe {
            let nf = &*(scope.vm_ref().heap.ptr_to_raw(ptr) as *const NativeFnCell);
            (nf.header.extra, nf.header.aux(), nf.bound_cap, nf.name_str)
        };
        let bid = BuiltinId::from_u32(extra);
        if !bid.is_constructor(bound_cap) || matches!(bid, BuiltinId::BigIntCtor | BuiltinId::SymbolCtor) {
            let err = scope.vm().make_type_error("value is not a constructor");
            set_throw(scope.vm(), err);
            return Value::UNDEFINED.raw();
        }
        let mut stack_args = [Value::UNDEFINED; 8];
        let mut heap_args: Option<crate::root::VmScratch<Value>> = None;
        let live_args: &[Value] = if n <= 8 {
            for (i, slot) in stack_args.iter_mut().enumerate().take(n) {
                *slot = scope.slice_get(h_args, i);
            }
            &stack_args[..n]
        } else {
            match scope.try_slice_to_scratch(h_args) {
                Ok(s) => {
                    heap_args = Some(s);
                    heap_args.as_ref().unwrap().as_slice()
                }
                Err(_) => {
                    scope.vm().state.status = DISPATCH_OOM;
                    return Value::UNDEFINED.raw();
                }
            }
        };
        if bid == BuiltinId::StringCtor && live_args.first().is_some_and(|v| v.is_symbol()) {
            if let Some(s) = heap_args {
                s.release(&mut scope.vm().heap);
            }
            let err = scope
                .vm()
                .make_type_error("Cannot convert a Symbol value to a string");
            set_throw(scope.vm(), err);
            return Value::UNDEFINED.raw();
        }
        let res = if matches!(bid, BuiltinId::BigIntCtor | BuiltinId::SymbolCtor) {
            Err(scope.vm().make_type_error("BigInt or Symbol is not a constructor"))
        } else if bid == BuiltinId::RegExpCtor {
            let p = live_args.first().copied().unwrap_or(Value::UNDEFINED);
            let f = live_args.get(1).copied().unwrap_or(Value::UNDEFINED);
            scope.vm().construct_regexp_hook(p, f)
        } else if bid == BuiltinId::DateCtor {
            scope.vm().construct_date_hook(live_args)
        } else if bid == BuiltinId::BoundCallback {
            if let Some(crate::vm::BoundCallback::BoundFn {
                target,
                preset_args,
                ..
            }) = scope
                .vm_ref()
                .roots
                .bound_callbacks
                .get(bound_cap as usize)
                .cloned()
            {
                let mut combined = preset_args;
                combined.extend_from_slice(live_args);
                crate::es2024_wave2::construct_value(scope.vm(), target, &combined)
            } else {
                Err(scope.vm().make_type_error("value is not a constructor"))
            }
        } else if bid == BuiltinId::InvokeExternalNative {
            let callee_nt = scope.get(h_callee);
            let nt_root = scope.vm().push_root(callee_nt);
            let saved_ct = scope.vm_ref().construct_targets.len();
            scope.vm().construct_targets.push((0, nt_root));
            let r = scope
                .vm()
                .dispatch_native(bid, aux, name_str, Value::UNDEFINED, live_args, bound_cap);
            scope.vm().construct_targets.truncate(saved_ct);
            scope.vm().pop_roots(nt_root);
            r
        } else {
            scope
                .vm()
                .dispatch_native(bid, aux, name_str, Value::UNDEFINED, live_args, bound_cap)
        };
        let res = match res {
            Ok(v)
                if matches!(
                    bid,
                    BuiltinId::NumberCtor | BuiltinId::BooleanCtor | BuiltinId::StringCtor
                ) && !v.is_object() =>
            {
                crate::es2024_ops::box_primitive(scope.vm(), v)
            }
            other => other,
        };
        if let Some(s) = heap_args {
            s.release(&mut scope.vm().heap);
        }
        return settle_slow_call(scope.vm(), res);
    }
    if hdr.kind() == Some(CellKind::Closure) {
        let callee_v = scope.get(h_callee);
        if !crate::es2024_ops::is_constructor(scope.vm_ref(), callee_v) {
            let err = scope.vm().make_type_error("value is not a constructor");
            set_throw(scope.vm(), err);
            return Value::UNDEFINED.raw();
        }
        let proto_atom = scope.vm_ref().wk.prototype;
        let proto_val = get_prop_by_atom(scope.vm(), callee_v, proto_atom);
        let proto = if proto_val.is_object() {
            proto_val.as_ptr().unwrap()
        } else {
            scope.vm_ref().roots.intrinsics.object_proto
        };
        let proto_is_plain_obj = proto_val.is_object()
            && unsafe {
                (*(scope.vm_ref().heap.ptr_to_raw(proto) as *const CellHeader)).kind()
                    == Some(CellKind::Object)
            };
        let (cl_mod, cl_fn_id) = unsafe {
            let cl_ptr = scope.get(h_callee).as_ptr().unwrap();
            let cl = &*(scope.vm_ref().heap.ptr_to_raw(cl_ptr) as *const ClosureCell);
            (cl.module_id as usize, cl.header.extra as usize)
        };
        let cached_cap = scope
            .vm_ref()
            .modules
            .get(cl_mod)
            .and_then(|m| m.funcs.get(cl_fn_id))
            .map_or(0, |fm| u16::from(fm.ctor_inline_cap));
        let static_est = if cached_cap != 0 {
            0
        } else {
            scope
                .vm_ref()
                .modules
                .get(cl_mod)
                .and_then(|m| {
                    let view = m.view();
                    m.func_metas
                        .get(cl_fn_id)
                        .and_then(|meta| view.function_code(meta))
                        .map(estimate_ctor_inline_cap)
                })
                .unwrap_or(0)
        };
        let init_cap = if cached_cap != 0 {
            cached_cap
        } else {
            static_est.max(12)
        };
        let Ok(inst) = alloc_object_with_proto(scope.vm(), proto, init_cap) else {
            scope.vm().state.status = DISPATCH_OOM;
            return Value::UNDEFINED.raw();
        };
        if proto_is_plain_obj {
            let root_sh =
                unsafe { (*(scope.vm_ref().heap.ptr_to_raw(inst) as *const CellHeader)).extra };
            let cl_live = scope.get(h_callee).as_ptr().unwrap();
            scope
                .vm()
                .cache_ctor_proto_shape(cl_live, proto_atom, root_sh);
        }
        let inst_v = Value::from_object(inst);
        let h_inst = scope.root(inst_v);
        // @ref LLP 0001#8 — the fast paths charge when entering the prepared frame.
        // Rust re-entry starts a new slice without charging the constructor call.
        if scope.vm().charge_runtime_fuel(1).is_err() {
            return Value::UNDEFINED.raw();
        }
        let callee_live = scope.get(h_callee);
        let mut stack_args = [Value::UNDEFINED; 8];
        let mut heap_args: Option<crate::root::VmScratch<Value>> = None;
        let live_args: &[Value] = if n <= 8 {
            for (i, slot) in stack_args.iter_mut().enumerate().take(n) {
                *slot = scope.slice_get(h_args, i);
            }
            &stack_args[..n]
        } else {
            match scope.try_slice_to_scratch(h_args) {
                Ok(s) => {
                    heap_args = Some(s);
                    heap_args.as_ref().unwrap().as_slice()
                }
                Err(_) => {
                    scope.vm().state.status = DISPATCH_OOM;
                    return Value::UNDEFINED.raw();
                }
            }
        };
        let expected_fp = unsafe { scope.vm_ref().state.fp.add(1) as usize };
        let nt_root = scope.vm().push_root(callee_live);
        scope.vm().construct_targets.push((expected_fp, nt_root));
        let res = scope.vm().construct_closure(callee_live, inst_v, live_args);
        if let Some(s) = heap_args {
            s.release(&mut scope.vm().heap);
        }
        scope.vm().construct_targets.pop();
        scope.vm().pop_roots(nt_root);
        let inst_live = scope.get(h_inst);
        if let Ok(ret_v) = res {
            let used_inst = !ret_v.is_object() || ret_v == inst_live;
            // Monotonic high-water cap in `4..=32` (even); empty constructors keep 12 inline slots
            // because prototype-carrier constructors often receive properties afterward.
            let best_cap = if used_inst {
                let final_sh = unsafe {
                    (*(scope.vm_ref().heap.ptr_to_raw(inst_live.as_ptr().unwrap())
                        as *const ibex_heap::ObjectCell))
                        .header
                        .extra
                };
                let observed = scope.vm_ref().shapes.get(final_sh).prop_count;
                let raw_cap = observed.max(u32::from(static_est));
                if raw_cap == 0 {
                    Some(12u16)
                } else {
                    let cap = raw_cap.clamp(4, 32);
                    Some(((cap + 1) & !1).min(32) as u16)
                }
            } else if static_est != 0 {
                Some(static_est.clamp(4, 32))
            } else {
                None
            };
            // @ref LLP 0032.002#2.1 — keep the overflow offsets learned on the first instance.
            // Growing the inline prefix moves fields without changing the shape.
            #[cfg(feature = "jit")]
            let best_cap = if scope.vm_ref().jit_compile_hook.is_none() {
                best_cap
            } else {
                best_cap.map(|cap| cap.min(init_cap))
            };
            if let Some(best_cap) = best_cap
                && let Some(m) = scope.vm().modules.get_mut(cl_mod)
                && let Some(fm) = m.funcs.get_mut(cl_fn_id)
                && (fm.ctor_inline_cap == 0 || best_cap > u16::from(fm.ctor_inline_cap))
            {
                fm.ctor_inline_cap = best_cap as u8;
            }
        }
        let mapped = res.map(|v| if v.is_object() { v } else { inst_live });
        return settle_slow_call(scope.vm(), mapped);
    }
    let err = scope.vm().make_type_error("constructor is not a function");
    set_throw(scope.vm(), err);
    Value::UNDEFINED.raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_call_builtin(
    state: *mut VmState,
    builtin_id: u32,
    args_ptr: *const u64,
    argc: u32,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.record_builtin_call(builtin_id);
    let mut scope = vm.root_scope();
    let n = argc as usize;
    let h_args = if n > 0 && !args_ptr.is_null() {
        let slice = unsafe { core::slice::from_raw_parts(args_ptr as *const Value, n) };
        scope.root_slice(slice)
    } else {
        scope.root_slice(&[])
    };
    let mut stack_args = [Value::UNDEFINED; 8];
    let mut heap_args: Option<crate::root::VmScratch<Value>> = None;
    let live_args: &[Value] = if n <= 8 {
        for (i, slot) in stack_args.iter_mut().enumerate().take(n) {
            *slot = scope.slice_get(h_args, i);
        }
        &stack_args[..n]
    } else {
        match scope.try_slice_to_scratch(h_args) {
            Ok(s) => {
                heap_args = Some(s);
                heap_args.as_ref().unwrap().as_slice()
            }
            Err(_) => {
                scope.vm().state.status = DISPATCH_OOM;
                return Value::UNDEFINED.raw();
            }
        }
    };
    let bid = BuiltinId::from_u32(builtin_id);
    if !u16::try_from(builtin_id)
        .ok()
        .zip(u8::try_from(argc).ok())
        .is_some_and(|(b, a)| ibex_bc::is_allowed_call_builtin(b, a))
    {
        if let Some(s) = heap_args {
            s.release(&mut scope.vm().heap);
        }
        let err = scope.vm().make_type_error("forbidden internal builtin");
        set_throw(scope.vm(), err);
        return Value::UNDEFINED.raw();
    }
    let res = if matches!(bid, BuiltinId::ReflectApply | BuiltinId::ReflectConstruct)
        && spread_stack_exhausted(scope.vm_ref())
    {
        Err(scope.vm().make_range_error("Maximum call stack size exceeded"))
    } else {
        scope
            .vm()
            .dispatch_native(bid, 0, HeapPtr32::NULL, Value::UNDEFINED, live_args, 0)
    };
    if let Some(s) = heap_args {
        s.release(&mut scope.vm().heap);
    }
    settle_slow_call(scope.vm(), res)
}

impl Vm {
    // @ref LLP 0032.003#2.3 — return to the builtin before it must
    // consult the host for remaining native stack space.
    #[doc(hidden)]
    pub const SPREAD_STACK_GUARD: (usize, u32) = (
        core::mem::offset_of!(Vm, nested_rust_depth),
        if cfg!(debug_assertions) { 32 } else { 64 },
    );
}

// @ref LLP 0019.003#35-large-argument-lists — generated hooks cross module
// boundaries. The depth includes unrelated Rust callbacks too. Only hosts
// that can verify native headroom may go beyond the conservative fallback.
fn spread_stack_exhausted(vm: &Vm) -> bool {
    if vm.nested_rust_depth < Vm::SPREAD_STACK_GUARD.1 {
        return false;
    }
    #[cfg(feature = "host-source-text")]
    if let Some(available) = vm.spread_stack_available {
        return !available();
    }
    true
}

/// Unwind call frames looking for a matching `ExceptionHandler` in `[entry_fp ..= fp]`.
/// If found: updates `state->fp`, stores `exc` into `handler.exc_reg`, sets `state->status = DISPATCH_OK`,
/// and returns the handler's bytecode IP. If uncaught: sets `state->exception = exc`, `state->status = DISPATCH_THROW`,
/// and returns NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_throw(state: *mut VmState, exc_raw: u64) -> *const u8 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let exc = Value(exc_raw);
    let mut fp = vm.state.fp;
    let entry_fp = vm.state.entry_fp;
    let mut throw_ip = vm.state.cur_ip;

    loop {
        let frame = unsafe { &*fp };
        let fn_id = frame.fn_id;
        let code_base = unsafe { (*vm.state.funcs.add(fn_id as usize)).code };
        if !code_base.is_null() && !throw_ip.is_null() && throw_ip >= code_base {
            let pc = (throw_ip as usize - code_base as usize) as u32;
            if let Some(h) = vm.lookup_exception_handler(fn_id, pc) {
                // Capture immutable throw-site VM frames BEFORE unwinding to catch handlers
                // for object exceptions (preserving real frames across async catch -> Promise
                // rejection, while avoiding primitive throw-loop amplification or stale matches).
                if exc.is_object()
                    && (vm.last_throw_frames.is_empty()
                        || vm.roots.last_throw_exc.raw() != exc.raw())
                {
                    vm.capture_throw_frames(exc);
                }
                vm.state.fp = fp;
                vm.state.status = DISPATCH_OK;
                unsafe {
                    *frame.regs.add(h.exc_reg as usize) = exc.raw();
                    return code_base.add(h.handler_pc as usize);
                }
            }
        }
        if fp == entry_fp {
            vm.sync_heap_from_state();
            // @ref LLP 0014.000#2.2 — a throwing callee may already have
            // crossed a nested interpreter entry inside compiled code. Keep
            // its immutable frames while propagating that same exception.
            if vm.state.status != DISPATCH_THROW
                || vm.last_throw_frames.is_empty()
                || vm.roots.last_throw_exc.raw() != exc.raw()
            {
                vm.capture_throw_frames(exc);
            }
            vm.state.exception = exc;
            vm.state.status = DISPATCH_THROW;
            return core::ptr::null();
        }
        // Unwind to caller frame: use exact calling instruction byte length (`call_len`),
        // falling back to 1 byte inside the calling instruction for AOT/OSR frames (`call_len == 0`).
        let back = if frame.call_len > 0 {
            frame.call_len as usize
        } else {
            1
        };
        throw_ip = if !frame.saved_ip.is_null() && (frame.saved_ip as usize) >= back {
            unsafe { frame.saved_ip.sub(back) }
        } else {
            core::ptr::null()
        };
        fp = unsafe { fp.sub(1) };
    }
}

/// Materialize a JS Array from incoming frame arguments `[start..argc]`.
/// Reads each argument directly from the GC-rooted `reg_stack` after allocating so GC stress is safe.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_rest_array(state: *mut VmState, start: u32) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.sync_heap_from_state();
    let (reg_base_idx, argc) = unsafe {
        let fp = &*vm.state.fp;
        let base_addr = vm.roots.reg_stack.as_ptr() as usize;
        let idx = (fp.regs as usize - base_addr) / core::mem::size_of::<Value>();
        (idx, fp.argc as usize)
    };
    let start = start as usize;
    let count = argc.saturating_sub(start);
    let arr = match alloc_array(vm, count, ibex_heap::ElementsKind::PackedValues) {
        Ok(p) => p,
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            vm.sync_state_from_heap();
            return Value::UNDEFINED.raw();
        }
    };
    let root = vm.push_root(Value::from_object(arr));
    for i in 0..count {
        let val = vm.roots.reg_stack[reg_base_idx + start + i];
        if val.is_cell() {
            vm.pop_roots(root);
            vm.state.status = DISPATCH_VERIFY_ERR;
            vm.sync_state_from_heap();
            return Value::UNDEFINED.raw();
        }
        let arr_ptr = vm.root_at(root).as_ptr().unwrap();
        if crate::object::array_push(vm, arr_ptr, val).is_err() {
            vm.pop_roots(root);
            vm.state.status = DISPATCH_OOM;
            vm.sync_state_from_heap();
            return Value::UNDEFINED.raw();
        }
    }
    let out = vm.root_at(root);
    vm.pop_roots(root);
    vm.sync_state_from_heap();
    out.raw()
}

/// Allocate `(PromiseCell, resolveFn, rejectFn)` for the pure-C `new Promise(executor)` trampoline.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_alloc_promise_pair(
    state: *mut VmState,
    out_p: *mut u64,
    out_r1: *mut u64,
    out_r2: *mut u64,
) -> i32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::fast_paths_w18::alloc_promise_with_resolvers(vm) {
        Ok((p, r1, r2)) => {
            unsafe {
                *out_p = Value::from_object(p).raw();
                *out_r1 = r1.raw();
                *out_r2 = r2.raw();
            }
            1
        }
        Err(_) => {
            if vm.state.status != DISPATCH_OOM {
                vm.state.status = DISPATCH_OOM;
            }
            0
        }
    }
}

/// Forward a synchronous executor throw to `reject(exc)` for the pure-C `new Promise(executor)` trampoline.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_reject_promise_exc(
    state: *mut VmState,
    rej_fn_raw: u64,
    exc_raw: u64,
) {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    if vm.state.status == DISPATCH_THROW {
        vm.state.status = DISPATCH_OK;
        vm.state.exception = Value::UNDEFINED;
        vm.roots.pending_exception = Value::UNDEFINED;
    }
    let _ = vm.call_value(Value(rej_fn_raw), Value::UNDEFINED, &[Value(exc_raw)]);
    if vm.state.status == DISPATCH_THROW {
        vm.state.status = DISPATCH_OK;
        vm.state.exception = Value::UNDEFINED;
        vm.roots.pending_exception = Value::UNDEFINED;
    }
}
