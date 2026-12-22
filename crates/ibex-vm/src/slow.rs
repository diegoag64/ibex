//! `extern "C"` slow paths invoked by `src/dispatch.c` for allocation/GC, PIC misses,
//! string operations, native calls, constructors, lazy verification, and exception unwinding.
//!
//! @ref LLP 0001#34-bytecode-isa-and-musttail-dispatch — C-ABI slow paths

#![allow(clippy::missing_safety_doc)]

use crate::abi::{
    DISPATCH_BUDGET, DISPATCH_OK, DISPATCH_OOM, DISPATCH_THROW, DISPATCH_VERIFY_ERR, Pic4, VmState,
};
use crate::builtins::BuiltinId;
use crate::object::{
    alloc_array, alloc_object_with_proto, array_get, array_has, array_push,
    array_set, get_prop_by_atom, get_prop_with_ic, js_strict_eq,
    put_prop_with_ic, value_to_array_index, write_own_slot,
};
use crate::string::value_to_bool;
use crate::vm::{DEFAULT_FUEL_SLICE, Vm};
use ibex_bc::LiteralConst;
use ibex_heap::{
    CellHeader, CellKind, ClosureCell, ElementsKind, NativeFnCell, UpvalCell, closure_size,
};
use ibex_value::{HeapPtr32, SmallValue, Value};

#[cfg(feature = "host-source-text")]
mod source_put;
#[cfg(feature = "host-source-text")]
pub(crate) use source_put::sloppy as non_strict_source;

pub use crate::aot_rt::{
    ibex_aot_dispatch_interpreted, ibex_slow_find_handler_in_frame, ibex_slow_stack_overflow,
};

/// RAII boundary guard returned by `vm_from_state` across all C→Rust slow paths (`LLP 0028.002` §2.1).
/// Asserts exact root-stack balance on non-OOM exit in debug/`gc_stress` builds and defensively
/// truncates any leaked roots in release.
///
/// @ref LLP 0028.002#21-unified-raii-boundary-root-balance-guards-slowrs-hostrs-vm_execrs-fuelrs-aot_rtrs-modules_rtrs — SlowEntryGuard root-balance enforcement
pub(crate) struct SlowEntryGuard<'a> {
    vm: &'a mut Vm,
    saved_root_depth: usize,
}

impl core::ops::Deref for SlowEntryGuard<'_> {
    type Target = Vm;
    #[inline(always)]
    fn deref(&self) -> &Vm {
        self.vm
    }
}

impl core::ops::DerefMut for SlowEntryGuard<'_> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Vm {
        self.vm
    }
}

#[cold]
#[inline(never)]
fn handle_slow_root_imbalance(vm: &mut Vm, saved: usize, after: usize) {
    if (cfg!(debug_assertions) || vm.heap.gc_stress) && !vm.memory_exhausted() {
        assert_eq!(
            after, saved,
            "C->Rust slow path leaked GC roots (before={saved}, after={after})"
        );
    }
    if after > saved {
        vm.roots.handles.truncate(saved);
    }
}

impl Drop for SlowEntryGuard<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        // Rust can copy slots, collect, or reenter JS. End the interval
        // even when returning from a nested invocation.
        // @ref LLP 0031.020#revised-ownership-boundary — end the nursery interval
        self.vm.state.record_box_floor = 0;
        let after = self.vm.roots.handles.len();
        if after != self.saved_root_depth {
            handle_slow_root_imbalance(self.vm, self.saved_root_depth, after);
        }
    }
}

#[inline(always)]
pub(crate) unsafe fn vm_from_state<'a>(state: *mut VmState) -> SlowEntryGuard<'a> {
    let vm = unsafe { &mut *((*state).vm_ptr as *mut Vm) };
    vm.heap.nursery_ptr = vm.state.nursery_ptr;
    // @ref LLP 0029#3.5 — sample allocation progress outside the bump path.
    #[cfg(all(feature = "jit", target_os = "linux", target_arch = "x86_64"))]
    vm.heap.prefault_nursery();
    if vm.heap.gc_stress {
        vm.assert_heap_wf();
    }
    let saved_root_depth = vm.roots.handles.len();
    SlowEntryGuard {
        vm,
        saved_root_depth,
    }
}

#[inline(always)]
pub(crate) fn set_throw(vm: &mut Vm, exc: Value) {
    vm.record_throw(exc);
}

pub(crate) fn settle_slow_call(vm: &mut Vm, res: Result<Value, Value>) -> u64 {
    if vm.heap.remembered_overflow {
        vm.state.nursery_end = vm.state.nursery_ptr;
    }
    match res {
        Ok(_) if vm.end_turn_if_spent() => Value::UNDEFINED.raw(),
        Ok(v) => v.raw(),
        Err(exc) => {
            vm.record_throw(exc);
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_write_barrier(state: *mut VmState, container_off: u32) {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.sync_heap_from_state();
    vm.heap.remember_container(HeapPtr32::new(container_off));
    if vm.heap.remembered_overflow {
        vm.state.nursery_end = vm.state.nursery_ptr;
    } else if vm.heap.is_poisoned() {
        vm.state.status = DISPATCH_OOM;
    }
}

// @ref LLP 0004#budget-refill-and-backing-storage — typed loops keep raw views on a positive grant.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_budget(state: *mut VmState) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    refill_budget(&mut vm_guard)
}

#[cfg(all(unix, feature = "jit", target_arch = "aarch64"))]
pub(crate) unsafe extern "C" fn try_inline_charge(state: *mut VmState, count: u32) -> u32 {
    let mut vm = unsafe { vm_from_state(state) };
    inline_charge(&mut vm, count)
}

// @ref LLP 0032.000#2.3 — only cross a slice if the refill cannot pause or
// observe an inlined frame. Otherwise dispatch must see the entire unpaid call.
#[cfg(all(feature = "jit", any(test, all(unix, target_arch = "aarch64"))))]
pub(crate) fn inline_charge(vm: &mut Vm, count: u32) -> u32 {
    let left = vm.state.fuel_budget_left;
    if left == 0
        || left > count
        || count > u32::from(u8::MAX)
        || vm.state.fuel_remaining_u64 != u64::MAX
        || vm.overdraw_slice_active
        || vm.timed_out
        || vm.deadline.is_some()
        || vm.preempt_check.is_some()
        || vm.interrupt_handle.is_some()
        || vm.profiler.is_some()
    {
        return 0;
    }
    // Settling the old grant pays the first `left` ticks of this call.
    const { assert!(DEFAULT_FUEL_SLICE > u8::MAX as u32) }
    refill_budget(vm) - (count - left)
}

#[inline]
fn refill_budget(vm: &mut Vm) -> u32 {
    vm.slow_budget_cnt += 1;
    // The previous slice just reached zero — record exact spent fuel!
    vm.state.fuel_spent = vm
        .state
        .fuel_spent
        .saturating_add(vm.state.fuel_slice_granted as u64);
    vm.overdraw_slice_active = false;
    if vm.profiler.is_some() {
        vm.notify_profiler_slice_refill();
    }
    if vm.check_deadline() {
        vm.state.fuel_slice_granted = 0;
        vm.state.status = DISPATCH_BUDGET;
        return 0;
    }
    if let Some(grant) = vm.handle_budget_interrupt() {
        return grant;
    }
    if vm.state.fuel_remaining_u64 == u64::MAX {
        vm.state.fuel_slice_granted = DEFAULT_FUEL_SLICE;
        return DEFAULT_FUEL_SLICE;
    }
    if vm.state.fuel_remaining_u64 > 0 {
        let grant = vm.state.fuel_remaining_u64.min(DEFAULT_FUEL_SLICE as u64) as u32;
        vm.state.fuel_remaining_u64 -= grant as u64;
        vm.state.fuel_slice_granted = grant;
        return grant;
    }
    if vm.nested_rust_depth > 0 {
        let grant = vm.take_overdraw_slice();
        if grant > 0 {
            return grant;
        }
    }
    vm.state.fuel_slice_granted = 0;
    vm.state.status = DISPATCH_BUDGET;
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_load_str(state: *mut VmState, str_id: u32) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match vm.get_mod_string(str_id) {
        Ok(ptr) => Value::from_string(ptr).raw(),
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_add(state: *mut VmState, a_raw: u64, b_raw: u64) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.record_add(Value(a_raw), Value(b_raw));
    match crate::coerce::js_add(vm, Value(a_raw), Value(b_raw)) {
        Ok(v) => v.raw(),
        Err(exc) => {
            set_throw(vm, exc);
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_num_binop(
    state: *mut VmState,
    op: u32,
    a_raw: u64,
    b_raw: u64,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::js_num_binop(vm, op, Value(a_raw), Value(b_raw)) {
        Ok(v) => v.raw(),
        Err(exc) => {
            set_throw(vm, exc);
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_num_unop(state: *mut VmState, op: u32, a_raw: u64) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::js_num_unop(vm, op, Value(a_raw)) {
        Ok(v) => v.raw(),
        Err(exc) => {
            set_throw(vm, exc);
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_inc_dec(
    state: *mut VmState,
    src_raw: u64,
    delta: i32,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let src_val = Value(src_raw);
    let prim = if src_val.is_object() {
        match crate::coerce::to_primitive(vm, src_val, crate::coerce::PrimHint::Number) {
            Ok(v) => v,
            Err(exc) => {
                if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); }
                return Value::UNDEFINED.raw();
            }
        }
    } else {
        src_val
    };
    if let Some(p) = prim.as_ptr().filter(|_| prim.is_bigint()) {
        if delta == 0 {
            return prim.raw();
        }
        let v = crate::bigint::read_bigint(vm, p).add(&crate::bigint::BigIntVal::from_i64(delta as i64));
        match crate::bigint::alloc_bigint(vm, &v) {
            Ok(out) => out.raw(),
            Err(_) => {
                vm.state.status = DISPATCH_OOM;
                Value::UNDEFINED.raw()
            }
        }
    } else {
        match crate::coerce::to_number(vm, prim) {
            Ok(n) => {
                if delta == 0 {
                    Value::from_f64(n).raw()
                } else {
                    Value::from_f64(n + delta as f64).raw()
                }
            }
            Err(exc) => {
                if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); }
                Value::UNDEFINED.raw()
            }
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_to_number(state: *mut VmState, v_raw: u64) -> f64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::to_number(vm, Value(v_raw)) {
        Ok(n) => n,
        Err(exc) => {
            set_throw(vm, exc);
            f64::NAN
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_to_bool(state: *mut VmState, v_raw: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    unsafe { value_to_bool(vm.heap.cage_base(), Value(v_raw)) as u32 }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_strict_eq(state: *mut VmState, a: u64, b: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.strict_eq += 1;
    js_strict_eq(vm, Value(a), Value(b)) as u32
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_abstract_eq(state: *mut VmState, a: u64, b: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::js_abstract_eq_eval(vm, Value(a), Value(b)) {
        Ok(b) => b as u32,
        Err(exc) => {
            set_throw(vm, exc);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_lt(state: *mut VmState, a_raw: u64, b_raw: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::js_relational_cmp(vm, Value(a_raw), Value(b_raw), crate::coerce::RelOp::Lt)
    {
        Ok(b) => b as u32,
        Err(exc) => {
            set_throw(vm, exc);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_le(state: *mut VmState, a_raw: u64, b_raw: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::js_relational_cmp(vm, Value(a_raw), Value(b_raw), crate::coerce::RelOp::Le)
    {
        Ok(b) => b as u32,
        Err(exc) => {
            set_throw(vm, exc);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_gt(state: *mut VmState, a_raw: u64, b_raw: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::js_relational_cmp(vm, Value(a_raw), Value(b_raw), crate::coerce::RelOp::Gt)
    {
        Ok(b) => b as u32,
        Err(exc) => {
            set_throw(vm, exc);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_ge(state: *mut VmState, a_raw: u64, b_raw: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::coerce::js_relational_cmp(vm, Value(a_raw), Value(b_raw), crate::coerce::RelOp::Ge)
    {
        Ok(b) => b as u32,
        Err(exc) => {
            set_throw(vm, exc);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_typeof(state: *mut VmState, v_raw: u64) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let v = Value(v_raw);
    let tag = if v.is_number() {
        "number"
    } else if v.is_undefined() || v.is_empty() {
        "undefined"
    } else if v.is_null() {
        "object"
    } else if v.is_bool() {
        "boolean"
    } else if v.is_string() {
        "string"
    } else if v.is_symbol() {
        "symbol"
    } else if v.is_bigint() {
        "bigint"
    } else if v.is_host_cap() {
        "object"
    } else if v.is_object() {
        if crate::proxy::is_callable(vm, v) {
            "function"
        } else {
            "object"
        }
    } else {
        "undefined"
    };
    match vm.alloc_str(tag) {
        Ok(p) => Value::from_string(p).raw(),
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_instanceof(state: *mut VmState, lhs: u64, rhs: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::object_es2024::es2024_instanceof(vm, Value(lhs), Value(rhs)) {
        Ok(b) => b as u32,
        Err(exc) => {
            set_throw(vm, exc);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_in(state: *mut VmState, key_raw: u64, obj_raw: u64) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let key = Value(key_raw);
    let obj = Value(obj_raw);
    if !obj.is_object() {
        let err = vm.make_type_error("Cannot use 'in' operator on non-object");
        set_throw(vm, err);
        return 0;
    }
    if key.is_string() {
        let ptr = obj.as_ptr().unwrap();
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Object) {
            let sh = hdr.extra;
            let key_ptr = key.as_ptr().unwrap();
            let atom = crate::collections::prop_key_to_atom(vm, key);
            if vm.roots.atoms.is_oom() || vm.sync_atom_aux_bytes().is_err() {
                vm.state.status = DISPATCH_OOM;
                return 0;
            }
            if atom != vm.wk.proto_key && crate::es2024_ops::boxed_string_atom(vm, obj, atom).is_none() {
                let is_dict = vm.shapes.is_dict(sh);
                let cache_k = crate::pic_cache::tenured_by_val_key(vm, key_ptr, atom);
                if let Some(desc) = vm.shapes.lookup(sh, atom) {
                    if (desc.attrs & crate::shape::PROP_ACCESSOR) == 0 && desc.slot <= 0x00ff_ffff {
                        crate::pic_cache::record_by_val_get(
                            vm,
                            sh,
                            cache_k,
                            (crate::abi::PIC_OWN_INLINE << 24) | desc.slot,
                            0,
                        );
                    } else if !is_dict && desc.slot <= 0x00ff_ffff {
                        crate::pic_cache::record_by_val_get(
                            vm,
                            sh,
                            cache_k,
                            (crate::abi::PIC_OWN_GETTER << 24) | desc.slot,
                            0,
                        );
                    }
                    return 1;
                }
                let mut cur = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::ObjectCell)).proto };
                let mut clean_chain = true;
                for _ in 0..32 {
                    if cur.is_null() {
                        if is_dict {
                            crate::fast_paths_w18::try_record_dict_absent_by_val(vm, ptr, sh, cache_k, atom);
                        } else if sh != vm.state.null_proto_shape_id {
                            crate::pic_cache::record_by_val_get(
                                vm,
                                sh,
                                cache_k,
                                crate::abi::PIC_ABSENT << 24,
                                0,
                            );
                        }
                        return 0;
                    }
                    let chdr = unsafe { *(vm.heap.ptr_to_raw(cur) as *const CellHeader) };
                    if chdr.kind() != Some(CellKind::Object)
                        || crate::es2024_ops::boxed_string_atom(vm, Value::from_object(cur), atom).is_some()
                    {
                        clean_chain = false;
                        break;
                    }
                    let csh = chdr.extra;
                    if let Some(desc) = vm.shapes.lookup(csh, atom) {
                        if !is_dict && vm.shapes.is_proto(csh) {
                            if (desc.attrs & crate::shape::PROP_ACCESSOR) == 0 && desc.slot <= 0x00ff_ffff {
                                let pk = if desc.slot < chdr.aux() as u32 {
                                    crate::abi::PIC_PROTO_INLINE
                                } else {
                                    crate::abi::PIC_PROTO_OVERFLOW
                                };
                                crate::pic_cache::record_by_val_get(vm, sh, cache_k, (pk << 24) | desc.slot, cur.raw());
                            } else {
                                crate::pic_cache::record_by_val_get(
                                    vm,
                                    sh,
                                    cache_k,
                                    crate::abi::PIC_PROTO_GETTER << 24,
                                    0,
                                );
                            }
                        }
                        return 1;
                    }
                    cur = unsafe { (*(vm.heap.ptr_to_raw(cur) as *const ibex_heap::ObjectCell)).proto };
                }
                let _ = clean_chain;
            }
        }
    }
    let saved = vm.push_root(obj);
    let atom = match crate::es2024_wave2::to_property_key_atom(vm, key) {
        Ok(a) => a,
        Err(exc) => {
            vm.pop_roots(saved);
            set_throw(vm, exc);
            return 0;
        }
    };
    let obj_live = vm.root_at(saved);
    vm.pop_roots(saved);
    if key.is_string() {
        // Primitive string key conversion above interns bytes without entering JavaScript or GC.
        let ptr = obj_live.as_ptr().unwrap();
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Object)
            && crate::pic_cache::has_own_shape_property(vm, hdr.extra, key, atom)
        {
            return 1;
        }
    }
    match crate::object_es2024::has_prop_result(vm, obj_live, atom) {
        Ok(b) => b as u32,
        Err(exc) => {
            set_throw(vm, exc);
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_object(state: *mut VmState, inline_cap: u32) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let proto = vm.roots.intrinsics.object_proto;
    match alloc_object_with_proto(vm, proto, (inline_cap as u16).max(4)) {
        Ok(ptr) => Value::from_object(ptr).raw(),
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_object_proto(
    state: *mut VmState,
    proto_raw: u64,
    inline_cap: u32,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let pv = Value(proto_raw);
    let proto = if pv.is_object() {
        pv.as_ptr().unwrap()
    } else {
        HeapPtr32::NULL
    };
    match alloc_object_with_proto(vm, proto, (inline_cap as u16).max(4)) {
        Ok(ptr) => {
            if proto.is_null() && vm.state.null_proto_shape_id == 0 {
                vm.state.null_proto_shape_id =
                    unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::ObjectCell)).header.extra };
            }
            Value::from_object(ptr).raw()
        }
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_object_buf(state: *mut VmState, tmpl_id: u32) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_new_obj_cnt += 1;
    if vm.ensure_obj_template(tmpl_id as u16).is_err() {
        vm.state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    }
    let mid = vm.active_module as usize;
    let entry = vm.modules[mid].obj_tmpls[tmpl_id as usize];
    let proto = vm.roots.intrinsics.object_proto;
    let Ok(ptr) = alloc_object_with_proto(vm, proto, entry.inline_cap) else {
        vm.state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    unsafe {
        let raw = vm.heap.ptr_to_raw(ptr);
        let obj = raw as *mut ibex_heap::ObjectCell;
        (*obj).header.extra = entry.shape_id;
        let dst = core::slice::from_raw_parts_mut(
            raw.add(core::mem::size_of::<ibex_heap::ObjectCell>()) as *mut SmallValue,
            entry.inline_cap as usize,
        );
        let src = &vm.roots.obj_tmpl_slots[mid][tmpl_id as usize];
        dst.copy_from_slice(src);
    }
    if !vm.heap.is_nursery(ptr) {
        vm.heap.remember_container(ptr);
    }
    Value::from_object(ptr).raw()
}

/// @ref LLP 0031.002#loop — retain Rust callback boundaries for host checks and profiling.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_array_hof_allowed(state: *mut VmState, bid: u32, len: u32) -> bool {
    let vm = unsafe { vm_from_state(state) };
    vm.deadline.is_none()
        && vm.preempt_check.is_none()
        && vm.interrupt_handle.is_none()
        && vm.profiler.is_none()
        && (bid != BuiltinId::ArrayMap as u32 || len as usize <= crate::array::MAP_PREFIX)
        && (bid != BuiltinId::ArrayFilter as u32 || len as usize <= crate::array::MAX_DENSE_ARRAY_CAP)
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_array_hof_result(state: *mut VmState, bid: u32, len: u32) -> u64 {
    let mut vm = unsafe { vm_from_state(state) };
    let result = if bid == BuiltinId::ArrayMap as u32 {
        crate::array::alloc_map_result(&mut vm, len as usize)
    } else {
        alloc_array(&mut vm, 8, ElementsKind::PackedValues)
    };
    match result {
        Ok(ptr) => Value::from_object(ptr).raw(),
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_array_hof_charge(state: *mut VmState) {
    let mut vm = unsafe { vm_from_state(state) };
    // charge_runtime_fuel records DISPATCH_BUDGET on failure.
    let _ = vm.charge_runtime_fuel(1024);
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_array(state: *mut VmState, cap: u32) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match alloc_array(vm, cap as usize, ElementsKind::PackedDouble) {
        Ok(ptr) => Value::from_object(ptr).raw(),
        Err(_) => {
            vm.state.status = DISPATCH_OOM;
            Value::UNDEFINED.raw()
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_new_array_buf(state: *mut VmState, tmpl_id: u32) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.ensure_arr_template(tmpl_id as u16);
    let m_entry = vm.current_module().unwrap().arr_tmpls[tmpl_id as usize];
    if m_entry.ready == 1 {
        let count = m_entry.elem_count as usize;
        let Ok(arr) = alloc_array(vm, m_entry.cap as usize, ElementsKind::PackedDouble) else {
            vm.state.status = DISPATCH_OOM;
            return Value::UNDEFINED.raw();
        };
        unsafe {
            let base = vm.heap.cage_base();
            let ac = base.add(arr.raw() as usize) as *mut ibex_heap::ArrayCell;
            (*ac).header.extra = count as u32;
            let da_off = (*ac).storage.raw() as usize;
            let da = base.add(da_off) as *mut ibex_heap::DoubleArrayCell;
            (*da).len = count as u32;
            core::ptr::copy_nonoverlapping(
                m_entry.doubles,
                base.add(da_off + 16) as *mut f64,
                count,
            );
        }
        return Value::from_object(arr).raw();
    }
    let entries = {
        let m = vm.current_module().unwrap();
        m.view().arr_template(tmpl_id as u16).unwrap()
    };
    let all_nums = entries.iter().all(|e| matches!(e, LiteralConst::F64(_)));
    let kind = if all_nums {
        ElementsKind::PackedDouble
    } else {
        ElementsKind::PackedValues
    };
    let Ok(arr) = alloc_array(vm, entries.len(), kind) else {
        vm.state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    let mut scope = vm.root_scope();
    let h_arr = scope.root(Value::from_object(arr));
    for lit in entries {
        let v = match lit {
            LiteralConst::Undefined => Value::UNDEFINED,
            LiteralConst::Null => Value::NULL,
            LiteralConst::Bool(b) => Value::from_bool(b),
            LiteralConst::F64(n) => Value::from_f64(n),
            LiteralConst::Str(sid) => match scope.vm().get_mod_string(sid) {
                Ok(p) => Value::from_string(p),
                Err(_) => {
                    scope.vm().state.status = DISPATCH_OOM;
                    return Value::UNDEFINED.raw();
                }
            },
        };
        let a_live = scope.get_ptr(h_arr);
        if array_push(scope.vm(), a_live, v).is_err() {
            scope.vm().state.status = DISPATCH_OOM;
            return Value::UNDEFINED.raw();
        }
    }
    scope.get(h_arr).raw()
}

#[inline]
fn is_non_extensible_array(vm: &Vm, ptr: HeapPtr32) -> bool {
    let props = unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::ArrayCell)).props };
    !props.is_null() && vm.shapes.is_non_extensible(unsafe { (*(vm.heap.ptr_to_raw(props) as *const ibex_heap::ObjectCell)).header.extra })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_array_push(
    state: *mut VmState,
    arr_raw: u64,
    val_raw: u64,
) -> i32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.array_push += 1;
    let arr = Value(arr_raw);
    if !arr.is_object() {
        return 0;
    }
    let ptr = arr.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.is_frozen_cell()
        || (hdr.kind() == Some(CellKind::Array) && is_non_extensible_array(vm, ptr))
    {
        let err = vm.make_type_error("Cannot mutate frozen or non-extensible array");
        set_throw(vm, err);
        return 1;
    }
    if array_push(vm, ptr, Value(val_raw)).is_err() {
        vm.state.status = DISPATCH_OOM;
        return 1;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_get_length(state: *mut VmState, obj_raw: u64) -> u64 {
    unsafe { ibex_slow_get_length_dispatch(state, obj_raw, core::ptr::null_mut()) }
}

/// @ref LLP 0032.003#2.1 — return the receiver and a separate getter for a cold length read.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_get_length_dispatch(
    state: *mut VmState,
    obj_raw: u64,
    getter: *mut u64,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.get_length += 1;
    let recv = Value(obj_raw);
    if recv.is_null() || recv.is_undefined() {
        let err = vm.make_type_error("Cannot read properties of null or undefined");
        set_throw(vm, err);
        return Value::UNDEFINED.raw();
    }
    crate::pic_cache::slow_get_length_impl(vm, recv, unsafe { getter.as_mut() })
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_get_by_id(
    state: *mut VmState,
    obj_raw: u64,
    mod_str_id: u32,
    pic: *mut Pic4,
) -> u64 {
    unsafe { ibex_slow_get_by_id_dispatch(state, obj_raw, mod_str_id, pic, core::ptr::null_mut()) }
}

/// @ref LLP 0032.003#2.1 — dispatch a cacheable closure getter even on a PIC fill.
/// If getter is non-null, a nonzero output means the result is its receiver.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_get_by_id_dispatch(
    state: *mut VmState,
    obj_raw: u64,
    mod_str_id: u32,
    pic: *mut Pic4,
    getter: *mut u64,
) -> u64 {
    let deferred = unsafe { getter.as_mut() };
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_get_by_id_cnt += 1;
    let recv = Value(obj_raw);
    if recv.is_null() || recv.is_undefined() {
        let err = vm.make_type_error("Cannot read properties of null or undefined");
        set_throw(vm, err);
        return Value::UNDEFINED.raw();
    }
    let Some(atom) = vm.resolve_mod_atom(mod_str_id) else {
        vm.state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    let pic_ref = if pic.is_null() { None } else { Some(unsafe { &mut *pic }) };
    vm.slow_stats.record_get_by_id(Value(obj_raw), atom, pic_ref.as_deref());
    let saved = vm.push_root(Value(obj_raw));
    let was_proxy = Value(obj_raw).is_object()
        && unsafe { (*(vm.heap.ptr_to_raw(Value(obj_raw).as_ptr().unwrap()) as *const CellHeader)).kind() == Some(CellKind::Proxy) };
    let was_full = pic_ref.as_ref().is_some_and(|p| p.entries[3].shape_id != 0 && (p.entries[3].shape_id != crate::fast_paths::PIC_DICT_SENTINEL_SHAPE || p.entries[2].shape_id != 0));
    let res = if was_full {
        let mut tmp_pic = Pic4::default();
        let r = crate::object::get_prop_for_dispatch(vm, recv, atom, Some(&mut tmp_pic), deferred);
        crate::pic_cache::refresh_full_pic_and_mega_get(vm, pic_ref, mod_str_id, tmp_pic.entries[0]);
        r
    } else {
        crate::object::get_prop_for_dispatch(vm, recv, atom, pic_ref, deferred)
    };
    let live_obj = vm.root_at(saved).raw();
    vm.pop_roots(saved);
    if !was_proxy && vm.state.status == DISPATCH_OK { crate::fast_paths::record_dict_get_by_id(vm, live_obj, mod_str_id, atom, pic); }
    if was_proxy { crate::object_fast::sync_proxy_mod_str_cached(vm, mod_str_id, atom); }
    res.raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_get_global_by_id(
    state: *mut VmState, obj_raw: u64, mod_str_id: u32, pic: *mut Pic4,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_get_by_id_cnt += 1;
    let Some(atom) = vm.resolve_mod_atom(mod_str_id) else {
        vm.state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    let global_val = Value(obj_raw);
    if !crate::object::has_prop_by_atom(vm, global_val, atom) {
        // @ref LLP 0019.003#63-script-contexts — a sandbox can supply
        // names through a window's prototype without advertising them
        // through `in`. Read once. Either trap can throw or collect.
        #[cfg(feature = "host-source-text")]
        {
            let parent = crate::object::prototype_of(vm, global_val);
            if !parent.is_null() && crate::proxy::is_proxy(vm, Value::from_object(parent)) {
                let value = get_prop_with_ic(vm, global_val, atom, None);
                if !value.is_undefined() || vm.state.status != DISPATCH_OK {
                    return value.raw();
                }
                let live = Value::from_object(vm.roots.intrinsics.global_obj);
                match crate::object_es2024::has_prop_result(vm, live, atom) {
                    Ok(false) => {}
                    Ok(true) => return value.raw(),
                    Err(err) => {
                        set_throw(vm, err);
                        return Value::UNDEFINED.raw();
                    }
                }
            }
        }
        let name = vm.roots.atoms.names.get(atom as usize).cloned().unwrap_or_default();
        let proto = vm.roots.intrinsics.reference_error_proto;
        let err = vm.make_error_with_proto(proto, "ReferenceError", &format!("{name} is not defined"));
        set_throw(vm, err);
        return Value::UNDEFINED.raw();
    }
    let pic_ref = if pic.is_null() { None } else { Some(unsafe { &mut *pic }) };
    let res = get_prop_with_ic(vm, global_val, atom, pic_ref);
    if vm.state.status == DISPATCH_OK {
        let live_g = Value::from_object(vm.roots.intrinsics.global_obj).raw();
        crate::fast_paths::record_dict_get_by_id(vm, live_g, mod_str_id, atom, pic);
    }
    res.raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_get_prop_for_call(
    state: *mut VmState,
    obj_io: *mut u64,
    mod_str_id: u32,
    pic: *mut Pic4,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_get_by_id_cnt += 1;
    let obj = Value(unsafe { *obj_io });
    // @ref LLP 0031.007#charge — interpreter CallProp has published its
    // arguments. Check before any getter can change the lookup result.
    if vm.state.fuel_remaining_u64 != u64::MAX
        && crate::fast_paths::defer_fill_lookup(vm, obj, None)
    {
        return Value::UNDEFINED.raw();
    }
    if obj.is_null() || obj.is_undefined() {
        let err = vm.make_type_error("Cannot read properties of null or undefined");
        set_throw(vm, err);
        return Value::UNDEFINED.raw();
    }
    let mut scope = vm.root_scope();
    let h_obj = scope.root(obj);
    let Some(atom) = scope.vm().resolve_mod_atom(mod_str_id) else {
        scope.vm().state.status = DISPATCH_OOM;
        return Value::UNDEFINED.raw();
    };
    let pic_ref = if pic.is_null() { None } else { Some(unsafe { &mut *pic }) };
    if pic_ref.as_ref().is_some_and(|p| p.entries[3].shape_id != 0) {
        let mut tmp_pic = Pic4::default();
        let res = get_prop_with_ic(scope.vm(), obj, atom, Some(&mut tmp_pic));
        crate::pic_cache::refresh_full_pic_and_mega_get(scope.vm(), pic_ref, mod_str_id, tmp_pic.entries[0]);
        unsafe { *obj_io = scope.get(h_obj).raw(); }
        return res.raw();
    }
    let res = get_prop_with_ic(scope.vm(), obj, atom, pic_ref);
    unsafe { *obj_io = scope.get(h_obj).raw(); }
    res.raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_put_by_id(
    state: *mut VmState,
    obj_raw: u64,
    val_raw: u64,
    mod_str_id: u32,
    pic: *mut Pic4,
) -> i32 {
    unsafe { ibex_slow_put_by_id_dispatch(state, obj_raw, val_raw, mod_str_id, pic, core::ptr::null_mut()) }
}

// @ref LLP 0001#8 — a non-null output lets the caller enter a selected setter itself.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_put_by_id_dispatch(
    state: *mut VmState,
    obj_raw: u64,
    val_raw: u64,
    mod_str_id: u32,
    pic: *mut Pic4,
    setter: *mut u64,
) -> i32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_put_by_id_cnt += 1;
    let Some(atom) = vm.resolve_mod_atom(mod_str_id) else {
        vm.state.status = DISPATCH_OOM;
        return 1;
    };
    vm.slow_stats.record_put_by_id(atom);
    #[cfg(feature = "host-source-text")]
    if let Some(status) = source_put::by_id(vm, Value(obj_raw), atom, Value(val_raw)) {
        return status;
    }
    let pic_ref = if pic.is_null() { None } else { Some(unsafe { &mut *pic }) };
    let saved = vm.push_root(Value(obj_raw));
    let is_full = pic_ref.as_ref().is_some_and(|p| {
        p.entries[3].shape_id != 0
            && (p.entries[3].shape_id != crate::fast_paths::PIC_DICT_SENTINEL_SHAPE || p.entries[2].shape_id != 0)
    });
    let mut tmp_pic = Pic4::default();
    let was_proxy = Value(obj_raw).as_ptr().filter(|_| Value(obj_raw).is_object()).is_some_and(|p| {
        unsafe { (*(vm.heap.ptr_to_raw(p) as *const CellHeader)).kind() == Some(CellKind::Proxy) }
    });
    let res = crate::object::set_property_for_dispatch(
        vm, Value(obj_raw), atom, Value(val_raw), if is_full { Some(&mut tmp_pic) } else { pic_ref },
        true, unsafe { setter.as_mut() },
    );
    let live_obj = vm.root_at(saved).raw();
    vm.pop_roots(saved);
    match res {
        Ok(()) => {
            if was_proxy { crate::object_fast::sync_proxy_mod_str_cached(vm, mod_str_id, atom); }
            if is_full { crate::pic_cache::refresh_full_pic_and_mega_put(vm, pic, mod_str_id, tmp_pic.entries[0]); }
            if vm.state.status == DISPATCH_OK { crate::fast_paths::record_dict_put_by_id(vm, live_obj, mod_str_id, atom, pic); }
            0
        }
        Err(exc) => { if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); } 1 }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_put_own_slot(
    state: *mut VmState,
    obj_raw: u64,
    slot: u32,
    val_raw: u64,
) -> i32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let obj = Value(obj_raw);
    let Some(ptr) = obj.as_ptr().filter(|_| obj.is_object()) else {
        let err = vm.make_type_error("PutOwnBySlot target is not a mutable ordinary object");
        set_throw(vm, err);
        return 1;
    };
    let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object)
        || hdr.is_frozen_cell()
        || hdr.has_immutable_proto()
        || vm.shapes.is_frozen(hdr.extra)
        || vm.shapes.is_non_extensible(hdr.extra)
        || vm.shapes.is_immutable_proto(hdr.extra)
    {
        let err = vm.make_type_error("PutOwnBySlot target is not a mutable ordinary object");
        set_throw(vm, err);
        return 1;
    }
    if write_own_slot(vm, ptr, slot, Value(val_raw)).is_err() {
        vm.state.status = DISPATCH_OOM;
        return 1;
    }
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_get_by_val(
    state: *mut VmState,
    obj_raw: u64,
    key_raw: u64,
) -> u64 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.get_by_val += 1;
    let obj = Value(obj_raw);
    let key = Value(key_raw);
    if obj.is_null() || obj.is_undefined() {
        let err = vm.make_type_error("Cannot read properties of null or undefined");
        set_throw(vm, err);
        return Value::UNDEFINED.raw();
    }
    if obj.is_bool() && key.is_string() {
        let key_ptr = key.as_ptr().unwrap();
        let atom = crate::collections::prop_key_to_atom(vm, key);
        if vm.roots.atoms.is_oom() || vm.sync_atom_aux_bytes().is_err() {
            vm.state.status = DISPATCH_OOM;
            return Value::UNDEFINED.raw();
        }
        let bp = vm.roots.intrinsics.boolean_proto;
        let epoch_before = vm.shapes.proto_epoch;
        let mut tmp = Pic4::default();
        let res = get_prop_with_ic(vm, Value::from_object(bp), atom, Some(&mut tmp));
        if vm.shapes.proto_epoch == epoch_before && atom != vm.wk.proto_key {
            let e = tmp.entries[0];
            let k = e.kind_epoch & 0xff;
            let cache_k = crate::pic_cache::tenured_by_val_key(vm, key_ptr, atom);
            if k == crate::abi::PIC_ABSENT {
                crate::pic_cache::record_by_val_get(vm, crate::abi::SYNTH_SHAPE_BOOLEAN, cache_k, crate::abi::PIC_ABSENT << 24, 0);
            } else if k == crate::abi::PIC_OWN_INLINE && e.slot <= 0x00ff_ffff {
                crate::pic_cache::record_by_val_get(vm, crate::abi::SYNTH_SHAPE_BOOLEAN, cache_k, (crate::abi::PIC_PROTO_INLINE << 24) | e.slot, bp.raw());
            } else if k == crate::abi::PIC_PROTO_INLINE && e.slot <= 0x00ff_ffff && e.aux_u32 != 0 {
                crate::pic_cache::record_by_val_get(vm, crate::abi::SYNTH_SHAPE_BOOLEAN, cache_k, (crate::abi::PIC_PROTO_INLINE << 24) | e.slot, e.aux_u32);
            }
        }
        return res.raw();
    }
    if obj.is_string()
        && let Some(idx) = value_to_array_index(vm, key)
    {
        match crate::string_ops::string_get_index(vm, obj.as_ptr().unwrap(), idx) {
            Ok(Some(v)) => return v.raw(),
            Ok(None) => {}
            Err(_) => {
                vm.state.status = DISPATCH_OOM;
                return Value::UNDEFINED.raw();
            }
        }
    }
    if obj.is_object() {
        let ptr = obj.as_ptr().unwrap();
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if key.is_symbol() && let Some(r) = crate::object_fast::fast_get_by_val_symbol(vm, obj, ptr, hdr, key) { return r; }
        if key.is_number() && let Some(r) = crate::modules_rt::fast_get_by_val_i16(vm, obj, ptr, hdr, key) { return r; }
        match hdr.kind() {
            Some(CellKind::Object) if key.is_string() => {
                let (sh, key_ptr, epoch_before) = (hdr.extra, key.as_ptr().unwrap(), vm.shapes.proto_epoch);
                let atom = crate::collections::prop_key_to_atom(vm, key);
                if vm.roots.atoms.is_oom() || vm.sync_atom_aux_bytes().is_err() { vm.state.status = DISPATCH_OOM; return Value::UNDEFINED.raw(); }
                let mut tmp = Pic4::default();
                let res = get_prop_with_ic(vm, obj, atom, Some(&mut tmp));
                if vm.shapes.proto_epoch == epoch_before {
                    crate::pic_cache::record_by_val_get_from_pic(vm, ptr, sh, key_ptr, atom, tmp.entries[0]);
                }
                return res.raw();
            }
            Some(CellKind::Object) => {
                if let Some(idx) = crate::fast_paths::value_as_u32_idx(key)
                    && let Some(r) = crate::fast_paths::fast_get_by_val_obj_num(vm, obj, hdr, idx)
                {
                    return r;
                }
            }
            Some(CellKind::Array) => {
                crate::pic_cache::refresh_array_push_clean_epoch(vm);
                if (hdr.meta & ibex_heap::FLAG_ARRAY_HAS_INDEX_PROPS) == 0
                    && let Some(idx) = value_to_array_index(vm, key)
                    && array_has(vm, ptr, idx)
                {
                    return array_get(vm, ptr, idx).raw();
                }
            }
            Some(CellKind::TypedArray) => {
                if let Some(idx) = value_to_array_index(vm, key) {
                    return match vm.ta_get_val(ptr, idx) {
                        Ok(v) => v.raw(),
                        Err(exc) => { if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); } Value::UNDEFINED.raw() }
                    };
                }
            }
            _ => {}
        }
    }
    let mut scope = vm.root_scope();
    let h_obj = scope.root(obj);
    let atom = match crate::es2024_wave2::to_property_key_atom(scope.vm(), key) {
        Ok(a) => a,
        Err(exc) => { if scope.vm_ref().state.status != DISPATCH_OOM { set_throw(scope.vm(), exc); } return Value::UNDEFINED.raw(); }
    };
    let obj_live = scope.get(h_obj);
    get_prop_by_atom(scope.vm(), obj_live, atom).raw()
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_put_by_val(state: *mut VmState, obj_raw: u64, key_raw: u64, val_raw: u64) -> i32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    vm.slow_stats.put_by_val += 1;
    let (obj, key, val) = (Value(obj_raw), Value(key_raw), Value(val_raw));
    #[cfg(feature = "host-source-text")]
    if let Some(status) = source_put::by_value(vm, obj, key, val) {
        return status;
    }
    if obj.is_null() || obj.is_undefined() {
        let err = vm.make_type_error("Cannot set properties of null or undefined");
        set_throw(vm, err);
        return 1;
    }
    if obj.is_object() {
        let ptr = obj.as_ptr().unwrap();
        let hdr = unsafe { *(vm.heap.ptr_to_raw(ptr) as *const CellHeader) };
        if key.is_number() && let Some(err) = crate::modules_rt::fast_put_by_val_i16(vm, obj, hdr, key, val) { return err; }
        match hdr.kind() {
            Some(CellKind::Object) if key.is_string() => {
                let (sh, key_ptr, epoch_before) = (hdr.extra, key.as_ptr().unwrap(), vm.shapes.proto_epoch);
                let atom = crate::collections::prop_key_to_atom(vm, key);
                if vm.roots.atoms.is_oom() || vm.sync_atom_aux_bytes().is_err() { vm.state.status = DISPATCH_OOM; return 1; }
                let mut tmp = Pic4::default();
                return match put_prop_with_ic(vm, obj, atom, val, Some(&mut tmp)) {
                    Ok(()) => {
                        if vm.shapes.proto_epoch == epoch_before {
                            crate::pic_cache::record_by_val_put_from_pic(vm, sh, key_ptr, atom, hdr.aux() as u32, tmp.entries[0]);
                        }
                        0
                    }
                    Err(exc) => { if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); } 1 }
                };
            }
            Some(CellKind::Object) if key.is_symbol() => {
                if let Some(res) = crate::fast_paths::fast_put_by_val_symbol(vm, obj, hdr, key, val) {
                    return match res { Ok(()) => 0, Err(exc) => { if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); } 1 } };
                }
            }
            Some(CellKind::Object) => {
                if let Some(idx) = crate::fast_paths::value_as_u32_idx(key)
                    && let Some(res) = crate::fast_paths::fast_put_by_val_obj_num(vm, obj, hdr, idx, val)
                {
                    return match res { Ok(()) => 0, Err(exc) => { if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); } 1 } };
                }
            }
            Some(CellKind::Array) => {
                crate::pic_cache::refresh_array_push_clean_epoch(vm);
                if hdr.is_frozen_cell() {
                    let err = vm.make_type_error("Cannot mutate frozen array");
                    set_throw(vm, err);
                    return 1;
                }
                let props =
                    unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const ibex_heap::ArrayCell)).props };
                let has_own_prop = if !props.is_null() && !key.is_object() {
                    let atom = crate::collections::prop_key_to_atom(vm, key);
                    let ps = unsafe {
                        (*(vm.heap.ptr_to_raw(props) as *const ibex_heap::ObjectCell))
                            .header
                            .extra
                    };
                    vm.shapes.lookup(ps, atom).is_some()
                } else {
                    false
                };
                if !has_own_prop
                    && !key.is_object()
                    && let Some(idx) = value_to_array_index(vm, key)
                    && array_has(vm, ptr, idx)
                {
                    if array_set(vm, ptr, idx, val).is_err() {
                        vm.state.status = DISPATCH_OOM;
                        return 1;
                    }
                    return 0;
                }
            }
            Some(CellKind::TypedArray) => {
                if let Some(idx) = value_to_array_index(vm, key) {
                    return match vm.ta_set_val(ptr, idx, val) {
                        Ok(()) => 0,
                        Err(exc) => {
                            if vm.state.status != DISPATCH_OOM {
                                set_throw(vm, exc);
                            }
                            1
                        }
                    };
                }
            }
            _ => {}
        }
    }
    let mut scope = vm.root_scope();
    let h_obj = scope.root(obj);
    let h_val = scope.root(val);
    let atom = match crate::es2024_wave2::to_property_key_atom(scope.vm(), key) {
        Ok(a) => a,
        Err(exc) => {
            if scope.vm_ref().state.status != DISPATCH_OOM {
                set_throw(scope.vm(), exc);
            }
            return 1;
        }
    };
    let obj_live = scope.get(h_obj);
    let val_live = scope.get(h_val);
    match put_prop_with_ic(scope.vm(), obj_live, atom, val_live, None) {
        Ok(()) => 0,
        Err(exc) => {
            if scope.vm_ref().state.status != DISPATCH_OOM {
                set_throw(scope.vm(), exc);
            }
            1
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_delete_by_id(
    state: *mut VmState,
    obj_raw: u64,
    mod_str_id: u32,
) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    let obj = Value(obj_raw);
    let Some(atom) = vm.resolve_mod_atom(mod_str_id) else {
        vm.state.status = DISPATCH_OOM;
        return 0;
    };
    match crate::es2024_ops::delete_by_atom(vm, obj, atom) {
        Ok(b) => b as u32,
        Err(exc) => {
            if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); }
            0
        }
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "C" fn ibex_slow_delete_by_val(
    state: *mut VmState,
    obj_raw: u64,
    key_raw: u64,
) -> u32 {
    let mut vm_guard = unsafe { vm_from_state(state) };
    let vm: &mut Vm = &mut vm_guard;
    match crate::es2024_ops::delete_by_val(vm, Value(obj_raw), Value(key_raw)) {
        Ok(b) => b as u32,
        Err(exc) => {
            if vm.state.status != DISPATCH_OOM { set_throw(vm, exc); }
            0
        }
    }

}


#[path = "slow_calls.rs"]
mod slow_calls;
pub use slow_calls::*;
