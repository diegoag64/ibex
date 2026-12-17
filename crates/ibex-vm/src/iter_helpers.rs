//! ES2025 `Iterator` constructor, `Iterator.from`, `%IteratorPrototype%` helper methods
//! (`.map`, `.filter`, `.take`, `.drop`, `.flatMap`, `.reduce`, `.toArray`, `.forEach`,
//! `.some`, `.every`, `.find`), `%IteratorHelperPrototype%`, `%WrapForValidIteratorPrototype%`,
//! and `Iterator.prototype.{constructor, [Symbol.toStringTag]}` accessors.
//!
//! Exposed through optional `ITERATOR_HELPERS_HOOKS` so `--aot-size` builds dead-strip 100%
//! of this module when unused (`LLP 0034` §2.1).
//!
//! @ref LLP 0034#21-link-by-use-placement-subsystemhooks----aot-size-trimming--exact-vm-wiring — ES2025 Iterator & Iterator Helpers

use crate::builtin_ids::BuiltinId;
use crate::coerce::to_number;
use crate::collections::{SYM_ITERATOR, SYM_TO_STRING_TAG, symbol_to_prop_key};
use crate::descriptor::{alloc_accessor_pair, builtin_define_property};
use crate::iter_ops::{ensure_base_iterator_proto, make_iter_result_obj};
use crate::object::{
    alloc_array, alloc_native_fn, alloc_object_with_proto, array_push, get_prop_by_atom,
    get_prop_result, mark_as_prototype_chain, put_own_prop_unchecked, put_own_prop_with_attrs,
};
use crate::string::value_to_bool;
use crate::proxy::is_callable;
use crate::shape::{PROP_ACCESSOR, PROP_CONFIGURABLE};
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind, ElementsKind, OutOfMemory};
use ibex_value::{HeapPtr32, Value};

// Multiplexed `bound_cap` op-codes for `BuiltinId::IteratorHelperOp`:
pub const IH_OP_FROM: u32 = 0;
pub const IH_OP_MAP: u32 = 1;
pub const IH_OP_FILTER: u32 = 2;
pub const IH_OP_TAKE: u32 = 3;
pub const IH_OP_DROP: u32 = 4;
pub const IH_OP_FLAT_MAP: u32 = 5;
pub const IH_OP_REDUCE: u32 = 6;
pub const IH_OP_TO_ARRAY: u32 = 7;
pub const IH_OP_FOR_EACH: u32 = 8;
pub const IH_OP_SOME: u32 = 9;
pub const IH_OP_EVERY: u32 = 10;
pub const IH_OP_FIND: u32 = 11;
pub const IH_OP_HELPER_NEXT: u32 = 12;
pub const IH_OP_HELPER_RETURN: u32 = 13;
pub const IH_OP_WRAP_NEXT: u32 = 14;
pub const IH_OP_WRAP_RETURN: u32 = 15;
pub const IH_OP_GET_CTOR: u32 = 16;
pub const IH_OP_SET_CTOR: u32 = 17;
pub const IH_OP_GET_TAG: u32 = 18;
pub const IH_OP_SET_TAG: u32 = 19;

/// Exact ES2025 `.length` for `BuiltinId::IteratorHelperOp` keyed by `bound_cap`.
#[inline]
pub fn iter_helper_op_length(bound_cap: u32) -> u8 {
    match bound_cap {
        IH_OP_FROM
        | IH_OP_MAP
        | IH_OP_FILTER
        | IH_OP_TAKE
        | IH_OP_DROP
        | IH_OP_FLAT_MAP
        | IH_OP_REDUCE
        | IH_OP_FOR_EACH
        | IH_OP_SOME
        | IH_OP_EVERY
        | IH_OP_FIND
        | IH_OP_SET_CTOR
        | IH_OP_SET_TAG => 1,
        _ => 0,
    }
}

// Hidden internal slot keys (unreachable from guest JS; auto-frozen by lockdown_intrinsics).
const K_ITER_CTOR: &str = "\0@iter_ctor";
const K_HELPER_PROTO: &str = "\0@iter_helper_proto";
const K_WRAP_PROTO: &str = "\0@iter_wrap_proto";
// Helper / wrapper instance internal slots:
const K_IH_STATE: &str = "\0@ih_state"; // 0=suspendedStart, 1=suspendedYield, 2=executing, 3=completed
const K_IH_KIND: &str = "\0@ih_kind"; // 1=map, 2=filter, 3=take, 4=drop, 5=flatMap
const K_IH_ITER: &str = "\0@ih_iter";
const K_IH_NEXT: &str = "\0@ih_next";
const K_IH_ARG: &str = "\0@ih_arg";
const K_IH_COUNTER: &str = "\0@ih_counter";
const K_IH_INNER_ITER: &str = "\0@ih_inner_iter";
const K_IH_INNER_NEXT: &str = "\0@ih_inner_next";
const K_WRAP_ITER: &str = "\0@iw_iter";
const K_WRAP_NEXT: &str = "\0@iw_next";

const STATE_SUSPENDED_START: f64 = 0.0;
const STATE_SUSPENDED_YIELD: f64 = 1.0;
const STATE_EXECUTING: f64 = 2.0;
const STATE_COMPLETED: f64 = 3.0;

fn def_helper_method(
    vm: &mut Vm,
    obj: HeapPtr32,
    name: &str,
    op: u32,
) -> Result<(), OutOfMemory> {
    let r_obj = vm.push_root(Value::from_object(obj));
    let fn_ptr = alloc_native_fn(vm, BuiltinId::IteratorHelperOp as u32, name, op)?;
    let obj_live = vm.root_at(r_obj).as_ptr().unwrap();
    let res = crate::intrinsics::def_non_enum_val(vm, obj_live, name, Value::from_object(fn_ptr));
    vm.pop_roots(r_obj);
    res
}

/// Initialize global `Iterator`, `Iterator.from`, `%IteratorPrototype%` helpers & accessors,
/// `%IteratorHelperPrototype%`, and `%WrapForValidIteratorPrototype%`.
#[inline(never)]
pub fn init_iterator_helpers_subsys(vm: &mut Vm) -> Result<(), OutOfMemory> {
    let base_ip = ensure_base_iterator_proto(vm)?;
    let r_base = vm.push_root(Value::from_object(base_ip));

    // 1. `Iterator` abstract constructor + `Iterator.from` + `Iterator.prototype`
    let ctor = alloc_native_fn(vm, BuiltinId::IteratorCtor as u32, "Iterator", 0)?;
    let r_ctor = vm.push_root(Value::from_object(ctor));
    crate::intrinsics::def_prop_attrs(
        vm,
        vm.root_at(r_ctor).as_ptr().unwrap(),
        "prototype",
        vm.root_at(r_base),
        false,
        false,
        false,
    )?;
    def_helper_method(vm, vm.root_at(r_ctor).as_ptr().unwrap(), "from", IH_OP_FROM)?;
    let ctor_val = vm.root_at(r_ctor);
    let g = vm.roots.intrinsics.global_obj;
    crate::intrinsics::def_non_enum_val(vm, g, "Iterator", ctor_val)?;
    let a_ctor = vm.roots.atoms.intern_internal(K_ITER_CTOR);
    put_own_prop_unchecked(vm, vm.root_at(r_base).as_ptr().unwrap(), a_ctor, vm.root_at(r_ctor))?;
    // Reserve the 2 hidden prototype cache slots on `base_iter_proto` with `undefined` BEFORE
    // lockdown so `ensure_hidden_iter_proto` can populate them lazily once while preserving
    // strict `Object.getPrototypeOf(h1) === Object.getPrototypeOf(h2)` identity even under `--lockdown`!
    let a_hp = vm.roots.atoms.intern_internal(K_HELPER_PROTO);
    put_own_prop_unchecked(vm, vm.root_at(r_base).as_ptr().unwrap(), a_hp, Value::UNDEFINED)?;
    let a_wp = vm.roots.atoms.intern_internal(K_WRAP_PROTO);
    put_own_prop_unchecked(vm, vm.root_at(r_base).as_ptr().unwrap(), a_wp, Value::UNDEFINED)?;

    // 2. `%IteratorPrototype%` helper methods (11 methods) — installed BEFORE `base_iter_proto`
    //    becomes a prototype of `%IteratorHelperPrototype%` / `%WrapForValidIteratorPrototype%` / `%GeneratorPrototype%`
    //    so zero spurious `proto_epoch` bumps occur during cold boot!
    for (name, op) in [
        ("map", IH_OP_MAP),
        ("filter", IH_OP_FILTER),
        ("take", IH_OP_TAKE),
        ("drop", IH_OP_DROP),
        ("flatMap", IH_OP_FLAT_MAP),
        ("reduce", IH_OP_REDUCE),
        ("toArray", IH_OP_TO_ARRAY),
        ("forEach", IH_OP_FOR_EACH),
        ("some", IH_OP_SOME),
        ("every", IH_OP_EVERY),
        ("find", IH_OP_FIND),
    ] {
        def_helper_method(vm, vm.root_at(r_base).as_ptr().unwrap(), name, op)?;
    }

    // 3. `Iterator.prototype.constructor` and `Iterator.prototype[Symbol.toStringTag]` accessors
    let get_c = alloc_native_fn(vm, BuiltinId::IteratorHelperOp as u32, "get constructor", IH_OP_GET_CTOR)?;
    let r_gc = vm.push_root(Value::from_object(get_c));
    let set_c = alloc_native_fn(vm, BuiltinId::IteratorHelperOp as u32, "set constructor", IH_OP_SET_CTOR)?;
    let r_sc = vm.push_root(Value::from_object(set_c));
    let pair_c = alloc_accessor_pair(vm, vm.root_at(r_gc), vm.root_at(r_sc))?;
    let a_constructor = vm.roots.atoms.intern("constructor");
    put_own_prop_with_attrs(
        vm,
        vm.root_at(r_base).as_ptr().unwrap(),
        a_constructor,
        pair_c,
        PROP_ACCESSOR | PROP_CONFIGURABLE,
    )?;
    vm.pop_roots(r_gc);

    let get_t = alloc_native_fn(
        vm,
        BuiltinId::IteratorHelperOp as u32,
        "get [Symbol.toStringTag]",
        IH_OP_GET_TAG,
    )?;
    let r_gt = vm.push_root(Value::from_object(get_t));
    let set_t = alloc_native_fn(
        vm,
        BuiltinId::IteratorHelperOp as u32,
        "set [Symbol.toStringTag]",
        IH_OP_SET_TAG,
    )?;
    let r_st = vm.push_root(Value::from_object(set_t));
    let pair_t = alloc_accessor_pair(vm, vm.root_at(r_gt), vm.root_at(r_st))?;
    let a_tag = vm.roots.atoms.intern_symbol(SYM_TO_STRING_TAG);
    put_own_prop_with_attrs(
        vm,
        vm.root_at(r_base).as_ptr().unwrap(),
        a_tag,
        pair_t,
        PROP_ACCESSOR | PROP_CONFIGURABLE,
    )?;
    vm.pop_roots(r_gt);

    // 4. `%IteratorHelperPrototype%` and `%WrapForValidIteratorPrototype%` are allocated lazily
    //    on first helper / `Iterator.from` call (and frozen immediately if `vm.locked_down`) so
    //    cold boot pays 0 bytes and 0 µs for unreachable hidden iterator prototypes!
    vm.pop_roots(r_base);
    Ok(())
}

/// Lazily allocate (and freeze under `--lockdown`) `%IteratorHelperPrototype%` or
/// `%WrapForValidIteratorPrototype%`, caching it in a hidden internal slot on `%IteratorPrototype%`.
///
/// @ref LLP 0034#3-budgets-test262-unskipping--withdrawal-gate — lazy hidden helper prototype init for cold boot
fn ensure_hidden_iter_proto(vm: &mut Vm, is_wrap: bool) -> Result<HeapPtr32, Value> {
    let base = vm.roots.intrinsics.base_iter_proto;
    if base.is_null() {
        return Err(vm.make_type_error("Iterator helpers not initialized"));
    }
    let key = if is_wrap { K_WRAP_PROTO } else { K_HELPER_PROTO };
    let a = vm.roots.atoms.intern_internal(key);
    let existing = get_prop_by_atom(vm, Value::from_object(base), a);
    if let Some(p) = existing.as_ptr().filter(|_| existing.is_object()) {
        return Ok(p);
    }
    let r_base = vm.push_root(Value::from_object(base));
    let proto = alloc_object_with_proto(vm, base, 4).map_err(|_| {
        vm.pop_roots(r_base);
        vm.make_range_error("Out of memory")
    })?;
    let r_p = vm.push_root(Value::from_object(proto));
    let (op_next, op_ret) = if is_wrap {
        (IH_OP_WRAP_NEXT, IH_OP_WRAP_RETURN)
    } else {
        (IH_OP_HELPER_NEXT, IH_OP_HELPER_RETURN)
    };
    def_helper_method(vm, vm.root_at(r_p).as_ptr().unwrap(), "next", op_next).map_err(|_| {
        vm.pop_roots(r_base);
        vm.make_range_error("Out of memory")
    })?;
    def_helper_method(vm, vm.root_at(r_p).as_ptr().unwrap(), "return", op_ret).map_err(|_| {
        vm.pop_roots(r_base);
        vm.make_range_error("Out of memory")
    })?;
    if !is_wrap {
        let tag_s = vm.alloc_ascii(b"Iterator Helper").map_err(|_| {
            vm.pop_roots(r_base);
            vm.make_range_error("Out of memory")
        })?;
        let tag_k = symbol_to_prop_key(SYM_TO_STRING_TAG);
        crate::intrinsics::def_prop_attrs(
            vm,
            vm.root_at(r_p).as_ptr().unwrap(),
            &tag_k,
            Value::from_string(tag_s),
            false,
            false,
            true,
        )
        .map_err(|_| {
            vm.pop_roots(r_base);
            vm.make_range_error("Out of memory")
        })?;
    }
    let p_live = vm.root_at(r_p).as_ptr().unwrap();
    mark_as_prototype_chain(vm, p_live);
    if vm.locked_down {
        crate::object::freeze_intrinsic(vm, p_live);
    }
    // Write into the pre-allocated hidden internal slot (disjoint from JS keys, invisible to JS/freeze).
    let base_live = vm.root_at(r_base).as_ptr().unwrap();
    let base_sh = unsafe { (*(vm.heap.ptr_to_raw(base_live) as *const CellHeader)).extra };
    if let Some(desc) = vm.shapes.lookup(base_sh, a) {
        let _ = crate::object::write_own_slot(vm, base_live, desc.slot, vm.root_at(r_p));
    } else {
        let _ = put_own_prop_unchecked(vm, base_live, a, vm.root_at(r_p));
    }
    let out = vm.root_at(r_p).as_ptr().unwrap();
    vm.pop_roots(r_base);
    Ok(out)
}

/// Get hidden intrinsic stored on `%IteratorPrototype%`.
fn get_hidden_proto(vm: &mut Vm, key: &str) -> Result<HeapPtr32, Value> {
    if key == K_HELPER_PROTO {
        return ensure_hidden_iter_proto(vm, false);
    }
    if key == K_WRAP_PROTO {
        return ensure_hidden_iter_proto(vm, true);
    }
    let base = vm.roots.intrinsics.base_iter_proto;
    if base.is_null() {
        return Err(vm.make_type_error("Iterator helpers not initialized"));
    }
    let a = vm.roots.atoms.intern_internal(key);
    let v = get_prop_by_atom(vm, Value::from_object(base), a);
    v.as_ptr()
        .filter(|_| v.is_object())
        .ok_or_else(|| vm.make_type_error("Iterator helper prototype missing"))
}

/// `GetIteratorDirect(obj)`: returns `(obj, next_fn)` (validating `obj` is an Object).
fn get_iterator_direct(vm: &mut Vm, obj: Value) -> Result<(Value, Value), Value> {
    if !obj.is_object() {
        return Err(vm.make_type_error("Iterator helper called on non-object"));
    }
    let saved = vm.push_root(obj);
    let next_fn = get_prop_result(vm, vm.root_at(saved), vm.wk.next, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let obj_live = vm.root_at(saved);
    vm.pop_roots(saved);
    Ok((obj_live, next_fn))
}

/// `GetIteratorFlattenable(obj, primitiveHandling)` — if `allow_strings`, strings are allowed.
fn get_iterator_flattenable(
    vm: &mut Vm,
    obj: Value,
    allow_strings: bool,
) -> Result<(Value, Value), Value> {
    if !obj.is_object() && !(allow_strings && obj.is_string()) {
        return Err(vm.make_type_error("Value is not an object or iterable"));
    }
    let saved = vm.push_root(obj);
    let a_iter = vm.roots.atoms.intern_symbol(SYM_ITERATOR);
    let method = get_prop_result(vm, vm.root_at(saved), a_iter, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let iterator = if method.is_undefined() || method.is_null() {
        let cur = vm.root_at(saved);
        if !cur.is_object() {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Iterator method is undefined on non-object"));
        }
        cur
    } else {
        if !is_callable(vm, method) {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Symbol.iterator is not callable"));
        }
        let it = vm
            .call_value(method, vm.root_at(saved), &[])
            .inspect_err(|_| vm.pop_roots(saved))?;
        if !it.is_object() {
            vm.pop_roots(saved);
            return Err(vm.make_type_error("Symbol.iterator did not return an object"));
        }
        it
    };
    let r_it = vm.push_root(iterator);
    let next_fn = get_prop_result(vm, vm.root_at(r_it), vm.wk.next, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let it_live = vm.root_at(r_it);
    vm.pop_roots(saved);
    Ok((it_live, next_fn))
}

/// `IteratorStep`: call `next` and read `done`. Returns the result object, or `None` when done.
fn iter_step(vm: &mut Vm, iter: Value, next_fn: Value) -> Result<Option<Value>, Value> {
    if !is_callable(vm, next_fn) {
        return Err(vm.make_type_error("Iterator next is not callable"));
    }
    let res = vm.call_value(next_fn, iter, &[])?;
    if !res.is_object() {
        return Err(vm.make_type_error("Iterator result is not an object"));
    }
    let r_res = vm.push_root(res);
    let done_v = get_prop_result(vm, vm.root_at(r_res), vm.wk.done, None)
        .inspect_err(|_| vm.pop_roots(r_res))?;
    let res_live = vm.root_at(r_res);
    vm.pop_roots(r_res);
    if unsafe { value_to_bool(vm.heap.cage_base(), done_v) } {
        return Ok(None);
    }
    Ok(Some(res_live))
}

/// `IteratorStep` for results whose `value` must not be read (`drop`). Returns `true` when done.
fn iter_step_done(vm: &mut Vm, iter: Value, next_fn: Value) -> Result<bool, Value> {
    Ok(iter_step(vm, iter, next_fn)?.is_none())
}

/// `IteratorStepValue`.
fn iter_step_value(vm: &mut Vm, iter: Value, next_fn: Value) -> Result<Option<Value>, Value> {
    let Some(res) = iter_step(vm, iter, next_fn)? else {
        return Ok(None);
    };
    Ok(Some(get_prop_result(vm, res, vm.wk.value, None)?))
}

fn iter_close_normal(vm: &mut Vm, iter: Value) -> Result<(), Value> {
    let r_it = vm.push_root(iter);
    let ret_fn = get_prop_result(vm, vm.root_at(r_it), vm.wk.return_, None)
        .inspect_err(|_| vm.pop_roots(r_it))?;
    if ret_fn.is_undefined() || ret_fn.is_null() {
        vm.pop_roots(r_it);
        return Ok(());
    }
    if !is_callable(vm, ret_fn) {
        vm.pop_roots(r_it);
        return Err(vm.make_type_error("Iterator return is not callable"));
    }
    let res = vm
        .call_value(ret_fn, vm.root_at(r_it), &[])
        .inspect_err(|_| vm.pop_roots(r_it))?;
    vm.pop_roots(r_it);
    if !res.is_object() {
        return Err(vm.make_type_error("Iterator return() did not return an object"));
    }
    Ok(())
}

fn iter_close_abrupt(vm: &mut Vm, iter: Value, err: Value) -> Value {
    if vm.state.status != crate::abi::DISPATCH_THROW && vm.state.status != crate::abi::DISPATCH_OK {
        return err;
    }
    vm.state.status = crate::abi::DISPATCH_OK;
    vm.state.exception = Value::UNDEFINED;
    vm.roots.pending_exception = Value::UNDEFINED;
    let r_err = vm.push_root(err);
    let r_it = vm.push_root(iter);
    if let Ok(ret_fn) = get_prop_result(vm, vm.root_at(r_it), vm.wk.return_, None)
        && !ret_fn.is_undefined()
        && !ret_fn.is_null()
        && is_callable(vm, ret_fn)
    {
        let _ = vm.call_value(ret_fn, vm.root_at(r_it), &[]);
    }
    let orig = vm.root_at(r_err);
    vm.pop_roots(r_err);
    orig
}

fn alloc_helper_obj(
    vm: &mut Vm,
    kind: u32,
    iter: Value,
    next_fn: Value,
    arg: Value,
    counter: f64,
) -> Result<Value, Value> {
    let saved = vm.push_root(iter);
    let r_nxt = vm.push_root(next_fn);
    let r_arg = vm.push_root(arg);
    let proto = get_hidden_proto(vm, K_HELPER_PROTO).inspect_err(|_| vm.pop_roots(saved))?;
    let obj = alloc_object_with_proto(vm, proto, 8).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_obj = vm.push_root(Value::from_object(obj));
    for (key, val) in [
        (K_IH_STATE, Value::from_f64(STATE_SUSPENDED_START)),
        (K_IH_KIND, Value::from_f64(kind as f64)),
        (K_IH_ITER, vm.root_at(saved)),
        (K_IH_NEXT, vm.root_at(r_nxt)),
        (K_IH_ARG, vm.root_at(r_arg)),
        (K_IH_COUNTER, Value::from_f64(counter)),
        (K_IH_INNER_ITER, Value::UNDEFINED),
        (K_IH_INNER_NEXT, Value::UNDEFINED),
    ] {
        let a = vm.roots.atoms.intern_internal(key);
        let op = vm.root_at(r_obj).as_ptr().unwrap();
        put_own_prop_unchecked(vm, op, a, val).map_err(|_| {
            vm.pop_roots(saved);
            vm.make_range_error("Out of memory")
        })?;
    }
    let out = vm.root_at(r_obj);
    vm.pop_roots(saved);
    Ok(out)
}

#[inline]
fn get_internal(vm: &mut Vm, obj: Value, key: &str) -> Value {
    let a = vm.roots.atoms.intern_internal(key);
    get_prop_by_atom(vm, obj, a)
}

#[inline]
fn set_internal(vm: &mut Vm, obj: Value, key: &str, val: Value) -> Result<(), Value> {
    let a = vm.roots.atoms.intern_internal(key);
    let p = obj.as_ptr().unwrap();
    put_own_prop_unchecked(vm, p, a, val).map_err(|_| vm.make_range_error("Out of memory"))
}

fn require_helper_brand(vm: &mut Vm, this: Value) -> Result<(), Value> {
    if !this.is_object() {
        return Err(vm.make_type_error("IteratorHelper method called on incompatible receiver"));
    }
    let p = this.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) {
        return Err(vm.make_type_error("IteratorHelper method called on incompatible receiver"));
    }
    let Some(a) = vm.roots.atoms.lookup_internal(K_IH_STATE) else {
        return Err(vm.make_type_error("IteratorHelper method called on incompatible receiver"));
    };
    if vm.shapes.lookup(hdr.extra, a).is_none() {
        return Err(vm.make_type_error("IteratorHelper method called on incompatible receiver"));
    }
    Ok(())
}

fn require_wrap_brand(vm: &mut Vm, this: Value) -> Result<(), Value> {
    if !this.is_object() {
        return Err(vm.make_type_error("Wrapped iterator method called on incompatible receiver"));
    }
    let p = this.as_ptr().unwrap();
    let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) {
        return Err(vm.make_type_error("Wrapped iterator method called on incompatible receiver"));
    }
    let Some(a) = vm.roots.atoms.lookup_internal(K_WRAP_ITER) else {
        return Err(vm.make_type_error("Wrapped iterator method called on incompatible receiver"));
    };
    if vm.shapes.lookup(hdr.extra, a).is_none() {
        return Err(vm.make_type_error("Wrapped iterator method called on incompatible receiver"));
    }
    Ok(())
}

#[inline(never)]
fn step_iterator_helper(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    require_helper_brand(vm, this)?;
    let saved = vm.push_root(this);
    let state = get_internal(vm, vm.root_at(saved), K_IH_STATE)
        .as_f64()
        .unwrap_or(STATE_COMPLETED);
    if state == STATE_EXECUTING {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Iterator helper is already executing"));
    }
    if state == STATE_COMPLETED {
        vm.pop_roots(saved);
        return make_iter_result_obj(vm, Value::UNDEFINED, true);
    }
    set_internal(vm, vm.root_at(saved), K_IH_STATE, Value::from_f64(STATE_EXECUTING))
        .inspect_err(|_| vm.pop_roots(saved))?;

    let kind = get_internal(vm, vm.root_at(saved), K_IH_KIND)
        .as_f64()
        .unwrap_or(0.0) as u32;

    let result: Result<Option<Value>, Value> = match kind {
        IH_OP_MAP => {
            let iter = get_internal(vm, vm.root_at(saved), K_IH_ITER);
            let next_fn = get_internal(vm, vm.root_at(saved), K_IH_NEXT);
            let mapper = get_internal(vm, vm.root_at(saved), K_IH_ARG);
            let cnt = get_internal(vm, vm.root_at(saved), K_IH_COUNTER)
                .as_f64()
                .unwrap_or(0.0);
            match iter_step_value(vm, iter, next_fn) {
                Ok(None) => Ok(None),
                Err(e) => Err(e),
                Ok(Some(v)) => {
                    let _ = set_internal(
                        vm,
                        vm.root_at(saved),
                        K_IH_COUNTER,
                        Value::from_f64(cnt + 1.0),
                    );
                    match vm.call_value(mapper, Value::UNDEFINED, &[v, Value::from_f64(cnt)]) {
                        Ok(mapped) => Ok(Some(mapped)),
                        Err(e) => {
                            let it_live = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                            Err(iter_close_abrupt(vm, it_live, e))
                        }
                    }
                }
            }
        }
        IH_OP_FILTER => {
            let mut skips = 0u32;
            loop {
                let iter = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                let next_fn = get_internal(vm, vm.root_at(saved), K_IH_NEXT);
                let pred = get_internal(vm, vm.root_at(saved), K_IH_ARG);
                let cnt = get_internal(vm, vm.root_at(saved), K_IH_COUNTER)
                    .as_f64()
                    .unwrap_or(0.0);
                let val = match iter_step_value(vm, iter, next_fn) {
                    Ok(None) => break Ok(None),
                    Err(e) => break Err(e),
                    Ok(Some(v)) => v,
                };
                let r_val = vm.push_root(val);
                let _ = set_internal(
                    vm,
                    vm.root_at(saved),
                    K_IH_COUNTER,
                    Value::from_f64(cnt + 1.0),
                );
                let keep = match vm.call_value(
                    pred,
                    Value::UNDEFINED,
                    &[vm.root_at(r_val), Value::from_f64(cnt)],
                ) {
                    Ok(b) => unsafe { value_to_bool(vm.heap.cage_base(), b) },
                    Err(e) => {
                        vm.pop_roots(r_val);
                        let it_live = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                        break Err(iter_close_abrupt(vm, it_live, e));
                    }
                };
                let v_live = vm.root_at(r_val);
                vm.pop_roots(r_val);
                if keep {
                    break Ok(Some(v_live));
                }
                skips += 1;
                if (skips & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    break Err(Value::UNDEFINED);
                }
            }
        }
        IH_OP_TAKE => {
            let rem = get_internal(vm, vm.root_at(saved), K_IH_COUNTER)
                .as_f64()
                .unwrap_or(0.0);
            if rem == 0.0 {
                let iter = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                match iter_close_normal(vm, iter) {
                    Ok(()) => Ok(None),
                    Err(e) => Err(e),
                }
            } else {
                let next_rem = if rem.is_infinite() { rem } else { rem - 1.0 };
                let _ = set_internal(
                    vm,
                    vm.root_at(saved),
                    K_IH_COUNTER,
                    Value::from_f64(next_rem),
                );
                let iter = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                let next_fn = get_internal(vm, vm.root_at(saved), K_IH_NEXT);
                iter_step_value(vm, iter, next_fn)
            }
        }
        IH_OP_DROP => {
            let mut rem = get_internal(vm, vm.root_at(saved), K_IH_COUNTER)
                .as_f64()
                .unwrap_or(0.0);
            let mut err_or_done: Option<Result<Option<Value>, Value>> = None;
            let mut skips = 0u32;
            while rem > 0.0 {
                if !rem.is_infinite() {
                    rem -= 1.0;
                }
                let _ = set_internal(vm, vm.root_at(saved), K_IH_COUNTER, Value::from_f64(rem));
                let iter = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                let next_fn = get_internal(vm, vm.root_at(saved), K_IH_NEXT);
                match iter_step_done(vm, iter, next_fn) {
                    Ok(false) => {}
                    Ok(true) => {
                        err_or_done = Some(Ok(None));
                        break;
                    }
                    Err(e) => {
                        err_or_done = Some(Err(e));
                        break;
                    }
                }
                skips += 1;
                if (skips & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    err_or_done = Some(Err(Value::UNDEFINED));
                    break;
                }
            }
            if let Some(early) = err_or_done {
                early
            } else {
                let iter = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                let next_fn = get_internal(vm, vm.root_at(saved), K_IH_NEXT);
                iter_step_value(vm, iter, next_fn)
            }
        }
        IH_OP_FLAT_MAP => {
            let mut spins = 0u32;
            loop {
                let inner_it = get_internal(vm, vm.root_at(saved), K_IH_INNER_ITER);
                if !inner_it.is_undefined() {
                    let inner_nxt = get_internal(vm, vm.root_at(saved), K_IH_INNER_NEXT);
                    match iter_step_value(vm, inner_it, inner_nxt) {
                        Ok(Some(v)) => break Ok(Some(v)),
                        Ok(None) => {
                            let _ = set_internal(
                                vm,
                                vm.root_at(saved),
                                K_IH_INNER_ITER,
                                Value::UNDEFINED,
                            );
                            let _ = set_internal(
                                vm,
                                vm.root_at(saved),
                                K_IH_INNER_NEXT,
                                Value::UNDEFINED,
                            );
                        }
                        Err(e) => {
                            let _ = set_internal(
                                vm,
                                vm.root_at(saved),
                                K_IH_INNER_ITER,
                                Value::UNDEFINED,
                            );
                            let outer = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                            break Err(iter_close_abrupt(vm, outer, e));
                        }
                    }
                }
                let outer_it = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                let outer_nxt = get_internal(vm, vm.root_at(saved), K_IH_NEXT);
                let mapper = get_internal(vm, vm.root_at(saved), K_IH_ARG);
                let cnt = get_internal(vm, vm.root_at(saved), K_IH_COUNTER)
                    .as_f64()
                    .unwrap_or(0.0);
                let val = match iter_step_value(vm, outer_it, outer_nxt) {
                    Ok(None) => break Ok(None),
                    Err(e) => break Err(e),
                    Ok(Some(v)) => v,
                };
                let _ = set_internal(
                    vm,
                    vm.root_at(saved),
                    K_IH_COUNTER,
                    Value::from_f64(cnt + 1.0),
                );
                let mapped = match vm.call_value(mapper, Value::UNDEFINED, &[val, Value::from_f64(cnt)]) {
                    Ok(v) => v,
                    Err(e) => {
                        let outer = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                        break Err(iter_close_abrupt(vm, outer, e));
                    }
                };
                let (new_in_it, new_in_nxt) = match get_iterator_flattenable(vm, mapped, false) {
                    Ok(pair) => pair,
                    Err(e) => {
                        let outer = get_internal(vm, vm.root_at(saved), K_IH_ITER);
                        break Err(iter_close_abrupt(vm, outer, e));
                    }
                };
                let r_ii = vm.push_root(new_in_it);
                let r_in = vm.push_root(new_in_nxt);
                let _ = set_internal(vm, vm.root_at(saved), K_IH_INNER_ITER, vm.root_at(r_ii));
                let _ = set_internal(vm, vm.root_at(saved), K_IH_INNER_NEXT, vm.root_at(r_in));
                vm.pop_roots(r_ii);
                spins += 1;
                if (spins & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    break Err(Value::UNDEFINED);
                }
            }
        }
        _ => Ok(None),
    };

    match result {
        Ok(Some(v)) => {
            let r_v = vm.push_root(v);
            let _ = set_internal(
                vm,
                vm.root_at(saved),
                K_IH_STATE,
                Value::from_f64(STATE_SUSPENDED_YIELD),
            );
            let v_live = vm.root_at(r_v);
            vm.pop_roots(saved);
            make_iter_result_obj(vm, v_live, false)
        }
        Ok(None) => {
            let _ = set_internal(
                vm,
                vm.root_at(saved),
                K_IH_STATE,
                Value::from_f64(STATE_COMPLETED),
            );
            vm.pop_roots(saved);
            make_iter_result_obj(vm, Value::UNDEFINED, true)
        }
        Err(e) => {
            let _ = set_internal(
                vm,
                vm.root_at(saved),
                K_IH_STATE,
                Value::from_f64(STATE_COMPLETED),
            );
            vm.pop_roots(saved);
            Err(e)
        }
    }
}

#[inline(never)]
fn return_iterator_helper(vm: &mut Vm, this: Value) -> Result<Value, Value> {
    require_helper_brand(vm, this)?;
    let saved = vm.push_root(this);
    let state = get_internal(vm, vm.root_at(saved), K_IH_STATE)
        .as_f64()
        .unwrap_or(STATE_COMPLETED);
    if state == STATE_EXECUTING {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Iterator helper is already executing"));
    }
    if state == STATE_COMPLETED {
        vm.pop_roots(saved);
        return make_iter_result_obj(vm, Value::UNDEFINED, true);
    }
    // suspended-start completes before closing; suspended-yield resumes the helper
    // (GeneratorResumeAbrupt), so a re-entrant next()/return() from an underlying
    // `return` must see "executing" and throw.
    let closing_state = if state == STATE_SUSPENDED_YIELD {
        STATE_EXECUTING
    } else {
        STATE_COMPLETED
    };
    let _ = set_internal(vm, vm.root_at(saved), K_IH_STATE, Value::from_f64(closing_state));
    let inner_it = get_internal(vm, vm.root_at(saved), K_IH_INNER_ITER);
    let _ = set_internal(vm, vm.root_at(saved), K_IH_INNER_ITER, Value::UNDEFINED);
    let _ = set_internal(vm, vm.root_at(saved), K_IH_INNER_NEXT, Value::UNDEFINED);
    let outer_it = get_internal(vm, vm.root_at(saved), K_IH_ITER);
    let r_outer = vm.push_root(outer_it);
    let res = if !inner_it.is_undefined()
        && let Err(e) = iter_close_normal(vm, inner_it)
    {
        Err(iter_close_abrupt(vm, vm.root_at(r_outer), e))
    } else {
        iter_close_normal(vm, vm.root_at(r_outer))
    };
    let r_res = vm.push_root(res.err().unwrap_or(Value::UNDEFINED));
    let _ = set_internal(vm, vm.root_at(saved), K_IH_STATE, Value::from_f64(STATE_COMPLETED));
    let err = vm.root_at(r_res);
    vm.pop_roots(saved);
    if res.is_err() {
        return Err(err);
    }
    make_iter_result_obj(vm, Value::UNDEFINED, true)
}

/// ES2025 `SetterThatIgnoresPrototypeProperties(this, home, p, v)` for
/// `Iterator.prototype.constructor` and `Iterator.prototype[Symbol.toStringTag]`.
#[inline(never)]
fn setter_ignore_proto_props(
    vm: &mut Vm,
    this: Value,
    prop_key: Value,
    val: Value,
) -> Result<Value, Value> {
    if !this.is_object() {
        return Err(vm.make_type_error("Cannot set property on non-object"));
    }
    let base = vm.roots.intrinsics.base_iter_proto;
    if this.as_ptr() == Some(base) {
        return Err(vm.make_type_error("Cannot set property directly on Iterator.prototype"));
    }
    let saved = vm.push_root(this);
    let r_k = vm.push_root(prop_key);
    let r_v = vm.push_root(val);
    let op = vm.roots.intrinsics.object_proto;
    let desc = alloc_object_with_proto(vm, op, 4).map_err(|_| {
        vm.pop_roots(saved);
        vm.make_range_error("Out of memory")
    })?;
    let r_d = vm.push_root(Value::from_object(desc));
    let a_val = vm.roots.atoms.intern("value");
    let a_w = vm.roots.atoms.intern("writable");
    let a_e = vm.roots.atoms.intern("enumerable");
    let a_c = vm.roots.atoms.intern("configurable");
    let dp = vm.root_at(r_d).as_ptr().unwrap();
    let _ = put_own_prop_unchecked(vm, dp, a_val, vm.root_at(r_v));
    let dp = vm.root_at(r_d).as_ptr().unwrap();
    let _ = put_own_prop_unchecked(vm, dp, a_w, Value::TRUE);
    let dp = vm.root_at(r_d).as_ptr().unwrap();
    let _ = put_own_prop_unchecked(vm, dp, a_e, Value::TRUE);
    let dp = vm.root_at(r_d).as_ptr().unwrap();
    let _ = put_own_prop_unchecked(vm, dp, a_c, Value::TRUE);
    let res = builtin_define_property(vm, vm.root_at(saved), vm.root_at(r_k), vm.root_at(r_d));
    vm.pop_roots(saved);
    res.map(|_| Value::UNDEFINED)
}

/// Dispatch all `BuiltinId::IteratorHelperOp` sub-ops (`IH_OP_*`).
#[inline(never)]
pub fn builtin_iterator_helper_op(
    vm: &mut Vm,
    op: u32,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    let arg0 = args.first().copied().unwrap_or(Value::UNDEFINED);
    match op {
        IH_OP_FROM => {
            let (it, nxt) = get_iterator_flattenable(vm, arg0, true)?;
            // If `it` already inherits from `%IteratorPrototype%`, return `it` directly!
            let base = vm.roots.intrinsics.base_iter_proto;
            let mut cur = it.as_ptr().unwrap();
            let mut hops = 0u32;
            while !cur.is_null() && hops < 1024 {
                let p = crate::object::prototype_of(vm, Value::from_object(cur));
                if p == base {
                    return Ok(it);
                }
                cur = p;
                hops += 1;
            }
            let saved = vm.push_root(it);
            let r_nxt = vm.push_root(nxt);
            let wrap_proto = get_hidden_proto(vm, K_WRAP_PROTO).inspect_err(|_| vm.pop_roots(saved))?;
            let w = alloc_object_with_proto(vm, wrap_proto, 2).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_w = vm.push_root(Value::from_object(w));
            set_internal(vm, vm.root_at(r_w), K_WRAP_ITER, vm.root_at(saved))
                .inspect_err(|_| vm.pop_roots(saved))?;
            set_internal(vm, vm.root_at(r_w), K_WRAP_NEXT, vm.root_at(r_nxt))
                .inspect_err(|_| vm.pop_roots(saved))?;
            let out = vm.root_at(r_w);
            vm.pop_roots(saved);
            Ok(out)
        }
        IH_OP_MAP | IH_OP_FILTER | IH_OP_FLAT_MAP => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator helper called on non-object"));
            }
            if !is_callable(vm, arg0) {
                let _ = iter_close_abrupt(vm, this, Value::UNDEFINED);
                return Err(vm.make_type_error("Iterator helper callback is not callable"));
            }
            let saved = vm.push_root(this);
            let r_cb = vm.push_root(arg0);
            let (it, nxt) = get_iterator_direct(vm, vm.root_at(saved))
                .inspect_err(|_| vm.pop_roots(saved))?;
            let out = alloc_helper_obj(vm, op, it, nxt, vm.root_at(r_cb), 0.0);
            vm.pop_roots(saved);
            out
        }
        IH_OP_TAKE | IH_OP_DROP => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator helper called on non-object"));
            }
            let saved = vm.push_root(this);
            let num = match to_number(vm, arg0) {
                Ok(n) => n,
                Err(e) => {
                    let e2 = iter_close_abrupt(vm, vm.root_at(saved), e);
                    vm.pop_roots(saved);
                    return Err(e2);
                }
            };
            if num.is_nan() {
                let e = vm.make_range_error("Iterator limit must not be NaN");
                let e2 = iter_close_abrupt(vm, vm.root_at(saved), e);
                vm.pop_roots(saved);
                return Err(e2);
            }
            if num.is_finite() && num > 9007199254740991.0 {
                let e = vm.make_range_error("Iterator limit must be a safe integer or Infinity");
                let e2 = iter_close_abrupt(vm, vm.root_at(saved), e);
                vm.pop_roots(saved);
                return Err(e2);
            }
            let lim = if num.is_infinite() {
                num
            } else if num == 0.0 {
                0.0
            } else {
                num.trunc()
            };
            if lim < 0.0 {
                let e = vm.make_range_error("Iterator limit must be non-negative");
                let e2 = iter_close_abrupt(vm, vm.root_at(saved), e);
                vm.pop_roots(saved);
                return Err(e2);
            }
            let (it, nxt) = get_iterator_direct(vm, vm.root_at(saved))
                .inspect_err(|_| vm.pop_roots(saved))?;
            let out = alloc_helper_obj(vm, op, it, nxt, Value::UNDEFINED, lim);
            vm.pop_roots(saved);
            out
        }
        IH_OP_TO_ARRAY => {
            let (it, nxt) = get_iterator_direct(vm, this)?;
            let saved = vm.push_root(it);
            let r_nxt = vm.push_root(nxt);
            let arr = alloc_array(vm, 4, ElementsKind::PackedValues).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_arr = vm.push_root(Value::from_object(arr));
            let mut steps = 0u32;
            loop {
                let val = match iter_step_value(vm, vm.root_at(saved), vm.root_at(r_nxt)) {
                    Ok(Some(v)) => v,
                    Ok(None) => break,
                    Err(e) => {
                        vm.pop_roots(saved);
                        return Err(e);
                    }
                };
                if array_push(vm, vm.root_at(r_arr).as_ptr().unwrap(), val).is_err() {
                    let oom = vm.make_range_error("Out of memory");
                    let e2 = iter_close_abrupt(vm, vm.root_at(saved), oom);
                    vm.pop_roots(saved);
                    return Err(e2);
                }
                steps += 1;
                if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    vm.pop_roots(saved);
                    return Err(Value::UNDEFINED);
                }
            }
            let out = vm.root_at(r_arr);
            vm.pop_roots(saved);
            Ok(out)
        }
        IH_OP_FOR_EACH | IH_OP_SOME | IH_OP_EVERY | IH_OP_FIND => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator method called on non-object"));
            }
            if !is_callable(vm, arg0) {
                let _ = iter_close_abrupt(vm, this, Value::UNDEFINED);
                return Err(vm.make_type_error("Iterator callback is not callable"));
            }
            let saved = vm.push_root(this);
            let r_cb = vm.push_root(arg0);
            let (it, nxt) = get_iterator_direct(vm, vm.root_at(saved))
                .inspect_err(|_| vm.pop_roots(saved))?;
            let r_it = vm.push_root(it);
            let r_nxt = vm.push_root(nxt);
            let mut cnt = 0.0f64;
            let mut steps = 0u32;
            let out: Result<Value, Value> = loop {
                let val = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                    Ok(Some(v)) => v,
                    Ok(None) => {
                        break Ok(match op {
                            IH_OP_SOME => Value::FALSE,
                            IH_OP_EVERY => Value::TRUE,
                            _ => Value::UNDEFINED,
                        });
                    }
                    Err(e) => break Err(e),
                };
                let r_val = vm.push_root(val);
                let res = match vm.call_value(
                    vm.root_at(r_cb),
                    Value::UNDEFINED,
                    &[vm.root_at(r_val), Value::from_f64(cnt)],
                ) {
                    Ok(v) => v,
                    Err(e) => {
                        vm.pop_roots(r_val);
                        break Err(iter_close_abrupt(vm, vm.root_at(r_it), e));
                    }
                };
                cnt += 1.0;
                let v_live = vm.root_at(r_val);
                vm.pop_roots(r_val);
                match op {
                    IH_OP_SOME if unsafe { value_to_bool(vm.heap.cage_base(), res) } => {
                        break iter_close_normal(vm, vm.root_at(r_it)).map(|()| Value::TRUE);
                    }
                    IH_OP_EVERY if !unsafe { value_to_bool(vm.heap.cage_base(), res) } => {
                        break iter_close_normal(vm, vm.root_at(r_it)).map(|()| Value::FALSE);
                    }
                    IH_OP_FIND if unsafe { value_to_bool(vm.heap.cage_base(), res) } => {
                        let r_found = vm.push_root(v_live);
                        let closed = iter_close_normal(vm, vm.root_at(r_it));
                        let f_live = vm.root_at(r_found);
                        vm.pop_roots(r_found);
                        break closed.map(|()| f_live);
                    }
                    _ => {}
                }
                steps += 1;
                if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    break Err(Value::UNDEFINED);
                }
            };
            vm.pop_roots(saved);
            out
        }
        IH_OP_REDUCE => {
            if !this.is_object() {
                return Err(vm.make_type_error("Iterator.prototype.reduce called on non-object"));
            }
            if !is_callable(vm, arg0) {
                let _ = iter_close_abrupt(vm, this, Value::UNDEFINED);
                return Err(vm.make_type_error("Iterator.prototype.reduce reducer is not callable"));
            }
            let has_init = args.len() >= 2;
            let init_val = args.get(1).copied().unwrap_or(Value::UNDEFINED);
            let saved = vm.push_root(this);
            let r_cb = vm.push_root(arg0);
            let r_acc = vm.push_root(init_val);
            let (it, nxt) = get_iterator_direct(vm, vm.root_at(saved))
                .inspect_err(|_| vm.pop_roots(saved))?;
            let r_it = vm.push_root(it);
            let r_nxt = vm.push_root(nxt);
            let mut cnt = 0.0f64;
            if !has_init {
                match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                    Ok(Some(first)) => {
                        vm.set_root(r_acc, first);
                        cnt = 1.0;
                    }
                    Ok(None) => {
                        vm.pop_roots(saved);
                        return Err(vm.make_type_error("Reduce of empty iterator with no initial value"));
                    }
                    Err(e) => {
                        vm.pop_roots(saved);
                        return Err(e);
                    }
                }
            }
            let mut steps = 0u32;
            let out: Result<Value, Value> = loop {
                let val = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                    Ok(Some(v)) => v,
                    Ok(None) => break Ok(vm.root_at(r_acc)),
                    Err(e) => break Err(e),
                };
                match vm.call_value(
                    vm.root_at(r_cb),
                    Value::UNDEFINED,
                    &[vm.root_at(r_acc), val, Value::from_f64(cnt)],
                ) {
                    Ok(next_acc) => vm.set_root(r_acc, next_acc),
                    Err(e) => break Err(iter_close_abrupt(vm, vm.root_at(r_it), e)),
                }
                cnt += 1.0;
                steps += 1;
                if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    break Err(Value::UNDEFINED);
                }
            };
            vm.pop_roots(saved);
            out
        }
        IH_OP_HELPER_NEXT => step_iterator_helper(vm, this),
        IH_OP_HELPER_RETURN => return_iterator_helper(vm, this),
        IH_OP_WRAP_NEXT => {
            require_wrap_brand(vm, this)?;
            let it = get_internal(vm, this, K_WRAP_ITER);
            let nxt = get_internal(vm, this, K_WRAP_NEXT);
            if !is_callable(vm, nxt) {
                return Err(vm.make_type_error("Wrapped iterator next is not callable"));
            }
            vm.call_value(nxt, it, &[])
        }
        IH_OP_WRAP_RETURN => {
            require_wrap_brand(vm, this)?;
            let it = get_internal(vm, this, K_WRAP_ITER);
            let r_it = vm.push_root(it);
            let ret_fn = get_prop_result(vm, vm.root_at(r_it), vm.wk.return_, None)
                .inspect_err(|_| vm.pop_roots(r_it))?;
            if ret_fn.is_undefined() || ret_fn.is_null() {
                vm.pop_roots(r_it);
                return make_iter_result_obj(vm, Value::UNDEFINED, true);
            }
            if !is_callable(vm, ret_fn) {
                vm.pop_roots(r_it);
                return Err(vm.make_type_error("Wrapped iterator return is not callable"));
            }
            let res = vm
                .call_value(ret_fn, vm.root_at(r_it), &[])
                .inspect_err(|_| vm.pop_roots(r_it))?;
            vm.pop_roots(r_it);
            Ok(res)
        }
        IH_OP_GET_CTOR => {
            let p = get_hidden_proto(vm, K_ITER_CTOR)?;
            Ok(Value::from_object(p))
        }
        IH_OP_SET_CTOR => {
            let k = vm
                .alloc_ascii(b"constructor")
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            setter_ignore_proto_props(vm, this, Value::from_string(k), arg0)
        }
        IH_OP_GET_TAG => {
            let s = vm
                .alloc_ascii(b"Iterator")
                .map_err(|_| vm.make_range_error("Out of memory"))?;
            Ok(Value::from_string(s))
        }
        IH_OP_SET_TAG => {
            setter_ignore_proto_props(vm, this, Value::from_symbol(SYM_TO_STRING_TAG), arg0)
        }
        _ => Err(vm.make_type_error("Unknown Iterator helper op")),
    }
}
