//! Runtime slow paths & builtins for IBC v2 compact opcodes:
//! `ThrowError`, `RequireObject`, `IterOpen`, `IterNext`, `IterClose`, `IterRest` (575),
//! and `DefineOwn`.
//!
//! @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — compact fused opcodes

use crate::abi::{DISPATCH_BUDGET, DISPATCH_OK, DISPATCH_OOM, VmState};
use crate::builtins::BuiltinId;
use crate::collections::collections_builtins::is_intrinsic_native;
use crate::object::{alloc_array, array_push, get_prop_result};
use crate::slow::{set_throw, settle_slow_call, vm_from_state};
use crate::string::value_to_bool;
use crate::symbol::SYM_ITERATOR;
use crate::vm::Vm;
use ibex_heap::ElementsKind;
use ibex_value::Value;

/// `GetIterator(src, sync)`: call `src[Symbol.iterator]` and require an object result.
pub fn iter_open(vm: &mut Vm, src: Value) -> Result<Value, Value> {
    if src.is_null() || src.is_undefined() {
        return Err(vm.make_type_error("Cannot read properties of null or undefined"));
    }
    let saved = vm.push_root(src);
    let a_iter = vm.roots.atoms.intern_symbol(SYM_ITERATOR);
    let res = match get_prop_result(vm, src, a_iter, None) {
        Ok(method) => vm.call_value(method, vm.root_at(saved), &[]),
        Err(e) => Err(e),
    };
    vm.pop_roots(saved);
    let iterator = res?;
    if !iterator.is_object() {
        return Err(vm.make_type_error("Result of the Symbol.iterator method is not an object"));
    }
    Ok(iterator)
}

/// `IteratorStep` + `IteratorValue`: `Ok(None)` once `result.done` is truthy.
pub fn iter_next(vm: &mut Vm, iter: Value, next: Value) -> Result<Option<Value>, Value> {
    if is_intrinsic_native(vm, next, BuiltinId::IteratorNext) {
        return crate::iter_ops::step_iterator_raw(vm, iter);
    }
    let result = vm.call_value(next, iter, &[])?;
    if !result.is_object() {
        return Err(vm.make_type_error("Iterator result is not an object"));
    }
    let saved = vm.push_root(result);
    let a_done = vm.wk.done;
    let out = match get_prop_result(vm, result, a_done, None) {
        Ok(done) if unsafe { value_to_bool(vm.heap.cage_base(), done) } => Ok(None),
        Ok(_) => {
            let a_value = vm.wk.value;
            get_prop_result(vm, vm.root_at(saved), a_value, None).map(Some)
        }
        Err(e) => Err(e),
    };
    vm.pop_roots(saved);
    out
}

/// `IteratorClose` for normal (`suppress == false`) or abrupt (`suppress == true`) completions.
pub fn iter_close(vm: &mut Vm, iter: Value, suppress: bool) -> Result<(), Value> {
    let saved = vm.push_root(iter);
    let a_return = vm.wk.return_;
    let method = match get_prop_result(vm, iter, a_return, None) {
        Ok(m) => m,
        Err(e) => {
            vm.pop_roots(saved);
            if suppress && vm.state.status != DISPATCH_OOM && vm.state.status != DISPATCH_BUDGET {
                vm.state.status = DISPATCH_OK;
                vm.state.exception = Value::UNDEFINED;
                vm.roots.pending_exception = Value::UNDEFINED;
                return Ok(());
            }
            return Err(e);
        }
    };
    if method.is_null() || method.is_undefined() {
        vm.pop_roots(saved);
        return Ok(());
    }
    if !crate::proxy::is_callable(vm, method) {
        vm.pop_roots(saved);
        if suppress {
            return Ok(());
        }
        return Err(vm.make_type_error("Iterator return is not callable"));
    }
    let res = vm.call_value(method, vm.root_at(saved), &[]);
    vm.pop_roots(saved);
    match res {
        Ok(v) => {
            if !suppress && !v.is_object() {
                return Err(vm.make_type_error("Iterator return result is not an object"));
            }
            Ok(())
        }
        Err(e) => {
            if suppress && vm.state.status != DISPATCH_OOM && vm.state.status != DISPATCH_BUDGET {
                vm.state.status = DISPATCH_OK;
                vm.state.exception = Value::UNDEFINED;
                vm.roots.pending_exception = Value::UNDEFINED;
                return Ok(());
            }
            Err(e)
        }
    }
}

/// Builtin 575 (`IterRest(iter, next)`): drain remaining items from an already-open iterator
/// into a fresh JS array (`const [a, ...rest] = xs`).
pub fn builtin_iter_rest(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let iter = args.first().copied().unwrap_or(Value::UNDEFINED);
    let next = args.get(1).copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(iter);
    vm.push_root(next);
    let arr = alloc_array(vm, 0, ElementsKind::PackedDouble).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let arr_r = vm.push_root(Value::from_object(arr));
    let mut steps = 0u64;
    loop {
        let cur_iter = vm.root_at(saved);
        let cur_next = vm.root_at(saved + 1);
        match iter_next(vm, cur_iter, cur_next) {
            Ok(Some(v)) => {
                let vr = vm.push_root(v);
                let arr_ptr = vm.root_at(arr_r).as_ptr().unwrap();
                let res = array_push(vm, arr_ptr, vm.root_at(vr));
                vm.pop_roots(vr);
                if res.is_err() {
                    vm.pop_roots(saved);
                    return Err(vm.make_range_error("Out of memory"));
                }
                steps += 1;
                if steps.is_multiple_of(32) && vm.charge_runtime_fuel(4).is_err() {
                    vm.pop_roots(saved);
                    return Err(Value::UNDEFINED);
                }
            }
            Ok(None) => {
                let out = vm.root_at(arr_r);
                vm.pop_roots(saved);
                return Ok(out);
            }
            Err(e) => {
                vm.pop_roots(saved);
                return Err(e);
            }
        }
    }
}

/// `DefineOwn obj, key, val, flags`: define an own property descriptor immune to `globalThis.Object`
/// and `Object.prototype` setter tampering.
///
/// @ref LLP 0007.026#3-settled-design — zero-descriptor DefineOwn & CreateDataProperty fast path
pub fn define_own(vm: &mut Vm, obj: Value, key: Value, val: Value, flags: u8) -> Result<(), Value> {
    use ibex_bc::spec::{
        DEFINE_ENUMERABLE, DEFINE_HAS_WRITABLE, DEFINE_KIND_GET, DEFINE_KIND_MASK,
        DEFINE_KIND_SET, DEFINE_KIND_VALUE, DEFINE_NON_CONFIGURABLE, DEFINE_WRITABLE,
    };
    const FLAGS_CREATE_DATA_PROP: u8 =
        DEFINE_KIND_VALUE | DEFINE_ENUMERABLE | DEFINE_HAS_WRITABLE | DEFINE_WRITABLE;
    if !obj.is_object() {
        return Err(vm.make_type_error("Object.defineProperty called on non-object"));
    }
    let mut scope = vm.root_scope();
    let h_obj = scope.root(obj);
    let h_key = scope.root(key);
    let h_val = scope.root(val);
    let key_live = scope.get(h_key);
    let atom = crate::es2024_wave2::to_property_key_atom(scope.vm(), key_live)?;
    let o_live = scope.get(h_obj);
    let k_live = scope.get(h_key);
    let v_live = scope.get(h_val);
    if flags == FLAGS_CREATE_DATA_PROP {
        return crate::builtins::create_data_property_by_atom(
            scope.vm(),
            o_live,
            Some(k_live),
            atom,
            v_live,
        )
        .map(|_| ());
    }
    let kind = flags & DEFINE_KIND_MASK;
    let has_writable = (flags & DEFINE_HAS_WRITABLE) != 0;
    let is_val = kind != DEFINE_KIND_GET && kind != DEFINE_KIND_SET;
    let pd = crate::descriptor::ParsedDesc {
        has_value: is_val,
        value: if is_val { v_live } else { Value::UNDEFINED },
        has_writable,
        writable: has_writable && (flags & DEFINE_WRITABLE) != 0,
        has_enumerable: true,
        enumerable: (flags & DEFINE_ENUMERABLE) != 0,
        has_configurable: true,
        configurable: (flags & DEFINE_NON_CONFIGURABLE) == 0,
        has_get: kind == DEFINE_KIND_GET,
        get: if kind == DEFINE_KIND_GET { v_live } else { Value::UNDEFINED },
        has_set: kind == DEFINE_KIND_SET,
        set: if kind == DEFINE_KIND_SET { v_live } else { Value::UNDEFINED },
    };
    crate::descriptor::define_property_parsed(scope.vm(), o_live, k_live, atom, pd, None)
        .map(|_| ())
}

/// `ThrowError kind, sid`: construct the intrinsic error and leave it as pending exception.
#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_throw_error(state: *mut VmState, kind: u32, str_id: u32) {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let id = match kind as u8 {
        ibex_bc::spec::ERROR_KIND_TYPE => BuiltinId::TypeErrorCtor,
        ibex_bc::spec::ERROR_KIND_RANGE => BuiltinId::RangeErrorCtor,
        ibex_bc::spec::ERROR_KIND_REFERENCE => BuiltinId::ReferenceErrorCtor,
        ibex_bc::spec::ERROR_KIND_SYNTAX => BuiltinId::SyntaxErrorCtor,
        _ => BuiltinId::ErrorCtor,
    };
    let msg = match vm.get_mod_string(str_id) {
        Ok(ptr) => Value::from_string(ptr),
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            return;
        }
    };
    let exc = match crate::es2024_wave::builtin_error_ctor(vm, id, &[msg]) {
        Ok(e) | Err(e) => e,
    };
    set_throw(vm, exc);
}

/// `RequireObject src` slow path when `src` is `null` or `undefined`.
#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_require_object(state: *mut VmState) {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let exc = vm.make_type_error("Cannot destructure property of undefined or null");
    set_throw(vm, exc);
}

#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_iter_open(state: *mut VmState, src_raw: u64) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let mut scope = vm.root_scope();
    let h_src = scope.root(Value(src_raw));
    let res = iter_open(scope.vm(), Value(src_raw));
    let sv = scope.get(h_src);
    drop(scope);
    let out = settle_slow_call(vm, res);
    if vm.state.status == DISPATCH_OK {
        vm.sync_epoch_and_caches();
        if vm.state.iter_proto_clean_epoch != vm.state.proto_epoch {
            crate::iter_ops::refresh_iter_proto_clean_epoch(vm);
        }
        // Cache absence of own `[Symbol.iterator]` on 1-level `Map` subclass prototypes
        // (e.g. GraphQL `AccumulatorMap`) under sentinel `0xFFFF_FFFC` so C `OP_ITER_OPEN`
        // skips Rust FFI on subsequent `for (const [k, v] of accMap)` loops.
        if vm.state.iter_proto_clean_epoch == vm.state.proto_epoch
            && sv.is_object()
            && let Some(sp) = sv.as_ptr()
        {
            let (is_map, proto, props) = unsafe {
                let hdr = *(vm.heap.ptr_to_raw(sp) as *const ibex_heap::CellHeader);
                if hdr.kind() == Some(ibex_heap::CellKind::Map) {
                    let cc = &*(vm.heap.ptr_to_raw(sp) as *const ibex_heap::CollectionCell);
                    (true, cc.proto, cc.props)
                } else {
                    (false, ibex_value::HeapPtr32::NULL, ibex_value::HeapPtr32::NULL)
                }
            };
            if is_map
                && props.is_null()
                && !proto.is_null()
                && proto != vm.roots.intrinsics.map_proto
            {
                let (p_ok, p_sh) = unsafe {
                    let po = &*(vm.heap.ptr_to_raw(proto) as *const ibex_heap::ObjectCell);
                    (
                        po.header.kind() == Some(ibex_heap::CellKind::Object)
                            && po.proto == vm.roots.intrinsics.map_proto,
                        po.header.extra,
                    )
                };
                if p_ok && p_sh != 0 && !vm.shapes.is_dict(p_sh) {
                    let a_iter = vm.roots.atoms.intern_symbol(SYM_ITERATOR);
                    if vm.shapes.lookup(p_sh, a_iter).is_none() {
                        crate::pic_cache::record_by_val_get_raw(
                            vm,
                            p_sh,
                            0xFFFF_FFFC,
                            crate::abi::PIC_ABSENT << 24,
                            0,
                        );
                    }
                }
            } else if !is_map && out == sv.raw() {
                // Cache generator / self-iterator shapes whose own `[Symbol.iterator]` is `LoadThis r0; Ret r0`.
                cache_self_iterator_shape(vm, sp);
            }
        }
    }
    out
}

/// If `obj_ptr` is a non-dict `ObjectCell` with an own data `[Symbol.iterator]` holding a verified
/// `[LoadThis r0; Ret r0]` closure (`iter_self`), cache its slot under sentinel `0xFFFF_FFF8` (and
/// its own data `"next"` slot under `0xFFFF_FFF6`) in `by_val_get` for zero-FFI C `OP_ITER_OPEN`
/// and `ArrayAppendIterable(411)`!
pub(crate) fn cache_self_iterator_shape(vm: &mut Vm, sp: ibex_value::HeapPtr32) {
    let hdr = unsafe { *(vm.heap.ptr_to_raw(sp) as *const ibex_heap::CellHeader) };
    if hdr.kind() != Some(ibex_heap::CellKind::Object) {
        return;
    }
    let sh = hdr.extra;
    if sh == 0 || vm.shapes.is_dict(sh) {
        return;
    }
    let a_iter = vm.roots.atoms.intern_symbol(SYM_ITERATOR);
    if let Some(desc) = vm.shapes.lookup(sh, a_iter) {
        if (desc.attrs & crate::shape::PROP_ACCESSOR) != 0 || desc.slot > 0x00ff_ffff {
            return;
        }
        let fn_v = crate::object::read_own_slot(vm, sp, desc.slot);
        if !fn_v.is_object() {
            return;
        }
        let cl_p = fn_v.as_ptr().unwrap();
        let (is_cl, cl_fn_id, cl_mod) = unsafe {
            let cl = &*(vm.heap.ptr_to_raw(cl_p) as *const ibex_heap::ClosureCell);
            (cl.header.kind() == Some(ibex_heap::CellKind::Closure), cl.header.extra, cl.module_id)
        };
        if !is_cl || cl_fn_id > 0xffff || cl_mod > 0xffff {
            return;
        }
        let is_load_this_ret = vm
            .modules
            .get(cl_mod as usize)
            .and_then(|m| {
                let fm = m.func_metas.get(cl_fn_id as usize)?;
                m.view().function_code(fm)
            })
            .is_some_and(|code| {
                code.len() == 4
                    && code[0] == ibex_bc::Opcode::LoadThis as u8
                    && code[2] == ibex_bc::Opcode::Ret as u8
                    && code[1] == code[3]
            });
        if !is_load_this_ret {
            return;
        }
        let tag = (cl_mod << 16) | cl_fn_id;
        crate::pic_cache::record_by_val_get_raw(vm, sh, 0xFFFF_FFF8, desc.slot, tag);
    } else {
        // Inherited `[Symbol.iterator]` (ES2024 `%GeneratorPrototype% -> %IteratorPrototype%`):
        // verify clean prototype chain resolving to intrinsic `BuiltinId::ReturnThis`!
        let mut cur = unsafe { (*(vm.heap.ptr_to_raw(sp) as *const ibex_heap::ObjectCell)).proto };
        let mut found_return_this = false;
        for _ in 0..8 {
            if cur.is_null() {
                break;
            }
            let chdr = unsafe { *(vm.heap.ptr_to_raw(cur) as *const ibex_heap::CellHeader) };
            if chdr.kind() != Some(ibex_heap::CellKind::Object) {
                break;
            }
            if let Some(d) = vm.shapes.lookup(chdr.extra, a_iter) {
                if (d.attrs & crate::shape::PROP_ACCESSOR) == 0 {
                    let mv = crate::object::read_own_slot(vm, cur, d.slot);
                    found_return_this = is_intrinsic_native(vm, mv, BuiltinId::ReturnThis);
                }
                break;
            }
            cur = unsafe { (*(vm.heap.ptr_to_raw(cur) as *const ibex_heap::ObjectCell)).proto };
        }
        if !found_return_this {
            return;
        }
        // Key on the exact instance prototype pointer in `new_shape_id` so a different
        // prototype sharing the same shape (`{next, return, throw}`) never hits the fast path!
        let proto_off = unsafe { (*(vm.heap.ptr_to_raw(sp) as *const ibex_heap::ObjectCell)).proto };
        if proto_off.is_null() {
            return;
        }
        crate::pic_cache::record_by_val_get_raw(vm, sh, 0xFFFF_FFF8, u32::MAX, proto_off.raw());
    }
    let a_next = vm.wk.next;
    if let Some(nd) = vm.shapes.lookup(sh, a_next)
        && (nd.attrs & crate::shape::PROP_ACCESSOR) == 0
        && nd.slot <= 0x00ff_ffff
    {
        crate::pic_cache::record_by_val_get_raw(vm, sh, 0xFFFF_FFF6, nd.slot, 0);
    }
}

/// Writes the step value (or `undefined`) to `*out` and returns 1 when the iterator is done.
#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_iter_next(
    state: *mut VmState,
    iter_raw: u64,
    next_raw: u64,
    out: *mut u64,
) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let (value, done) = match iter_next(vm, Value(iter_raw), Value(next_raw)) {
        Ok(step) => {
            let _ = vm.end_turn_if_spent();
            (step.unwrap_or(Value::UNDEFINED), u32::from(step.is_none()))
        }
        Err(e) => {
            set_throw(vm, e);
            (Value::UNDEFINED, 0)
        }
    };
    unsafe { *out = value.raw() };
    done
}

/// Re-points a built-in Map/Set iterator at its collection's live entries cell. Never allocates.
///
/// @ref LLP 0036#22-native-cursors — the pure-C forEach cursor is a rooted iterator object
#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_coll_cursor_resync(state: *mut VmState, iter_raw: u64) {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let iter = Value(iter_raw);
    if let Some(iter_ptr) = iter.as_ptr().filter(|_| iter.is_object()) {
        crate::collections::resync_iterator_cursor(vm, iter_ptr);
    }
}

/// Extract `{ done, value }` from an already-computed iterator `.next()` result object
/// (used by C `ibex_try_iter_next_closure_fast` when a JS closure iterator returns a non-standard shape).
#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_iter_extract_result(
    state: *mut VmState,
    res_raw: u64,
    out: *mut u64,
) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let res = Value(res_raw);
    if !res.is_object() {
        let err = vm.make_type_error("Iterator result is not an object");
        set_throw(vm, err);
        unsafe { *out = Value::UNDEFINED.raw() };
        return 0;
    }
    let mut scope = vm.root_scope();
    let h_res = scope.root(res);
    let a_done = scope.vm_ref().wk.done;
    let done_v = match crate::object::get_prop_result(scope.vm(), res, a_done, None) {
        Ok(v) => v,
        Err(e) => {
            drop(scope);
            set_throw(vm, e);
            unsafe { *out = Value::UNDEFINED.raw() };
            return 0;
        }
    };
    if unsafe { crate::string::value_to_bool(scope.vm_ref().heap.cage_base(), done_v) } {
        unsafe { *out = Value::UNDEFINED.raw() };
        return 1;
    }
    let a_val = scope.vm_ref().wk.value;
    let live = scope.get(h_res);
    match crate::object::get_prop_result(scope.vm(), live, a_val, None) {
        Ok(v) => {
            unsafe { *out = v.raw() };
            0
        }
        Err(e) => {
            drop(scope);
            set_throw(vm, e);
            unsafe { *out = Value::UNDEFINED.raw() };
            0
        }
    }
}

/// ES2024 `Array.prototype.flatMap` Proxy element helper called from `ibex_try_array_flat_map_fast`.
/// Returns 0 on success, 1 on throw/OOM.
#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_flat_map_push_proxy(
    state: *mut VmState,
    out_arr_raw: u64,
    proxy_raw: u64,
) -> i32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let out_arr = Value(out_arr_raw);
    let proxy = Value(proxy_raw);
    let mut scope = vm.root_scope();
    let h_out = scope.root(out_arr);
    let h_px = scope.root(proxy);
    let is_arr = match crate::es2024_wave2::is_array_es2024(scope.vm(), proxy) {
        Ok(b) => b,
        Err(e) => {
            drop(scope);
            set_throw(vm, e);
            return 1;
        }
    };
    let px_live = scope.get(h_px);
    if !is_arr {
        let out_ptr = scope.get_ptr(h_out);
        if crate::array::array_push(scope.vm(), out_ptr, px_live).is_err() {
            scope.vm().state.status = crate::abi::DISPATCH_OOM;
            return 1;
        }
        return 0;
    }
    let len = match crate::array_generic::to_length(scope.vm(), px_live) {
        Ok(n) => n,
        Err(e) => {
            drop(scope);
            set_throw(vm, e);
            return 1;
        }
    };
    for j in 0..len {
        let px_c = scope.get(h_px);
        let has = match crate::array_generic::elem_has(scope.vm(), px_c, j) {
            Ok(b) => b,
            Err(e) => {
                drop(scope);
                set_throw(vm, e);
                return 1;
            }
        };
        if !has {
            continue;
        }
        let px_c = scope.get(h_px);
        let elem = match crate::array_generic::elem_get(scope.vm(), px_c, j) {
            Ok(v) => v,
            Err(e) => {
                drop(scope);
                set_throw(vm, e);
                return 1;
            }
        };
        let out_ptr = scope.get_ptr(h_out);
        if crate::array::array_push(scope.vm(), out_ptr, elem).is_err() {
            scope.vm().state.status = crate::abi::DISPATCH_OOM;
            return 1;
        }
    }
    0
}

#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_iter_close(state: *mut VmState, iter_raw: u64, flags: u32) {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let mut scope = vm.root_scope();
    let h_iter = scope.root(Value(iter_raw));
    let res = iter_close(scope.vm(), Value(iter_raw), flags != 0).map(|()| Value::UNDEFINED);
    let live_iter = scope.get(h_iter);
    drop(scope);
    settle_slow_call(vm, res);
    if vm.state.status == DISPATCH_OK {
        vm.sync_epoch_and_caches();
        if vm.state.iter_proto_clean_epoch != vm.state.proto_epoch {
            crate::iter_ops::refresh_iter_proto_clean_epoch(vm);
        }
        // Cache own data `"return"` slot on generator / custom iterator shapes under `0xFFFF_FFF7`
        // for zero-FFI C `OP_ITER_CLOSE` trampoline.
        if live_iter.is_object()
            && let Some(ip) = live_iter.as_ptr()
        {
            let hdr = unsafe { *(vm.heap.ptr_to_raw(ip) as *const ibex_heap::CellHeader) };
            if hdr.kind() == Some(ibex_heap::CellKind::Object)
                && hdr.extra != 0
                && !vm.shapes.is_dict(hdr.extra)
            {
                let a_ret = vm.wk.return_;
                if let Some(rd) = vm.shapes.lookup(hdr.extra, a_ret)
                    && (rd.attrs & crate::shape::PROP_ACCESSOR) == 0
                    && rd.slot <= 0x00ff_ffff
                {
                    crate::pic_cache::record_by_val_get_raw(vm, hdr.extra, 0xFFFF_FFF7, rd.slot, 0);
                }
            }
        }
    }
}

#[unsafe(no_mangle)]
#[allow(clippy::missing_safety_doc)]
pub unsafe extern "C" fn ibex_slow_define_own(
    state: *mut VmState,
    obj_raw: u64,
    key_raw: u64,
    val_raw: u64,
    flags: u32,
) {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.define_own += 1;
    let res = define_own(vm, Value(obj_raw), Value(key_raw), Value(val_raw), flags as u8)
        .map(|()| Value::UNDEFINED);
    settle_slow_call(vm, res);
}
