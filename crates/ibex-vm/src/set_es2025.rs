//! ES2025 `Set.prototype` set-algebra methods (`union`, `intersection`, `difference`,
//! `symmetricDifference`, `isSubsetOf`, `isSupersetOf`, `isDisjointFrom`) with full
//! ECMA-262 `GetSetRecord` Set-like protocol and a rooted `(clear_epoch, idx)` entry cursor.
//!
//! @ref LLP 0034#21-link-by-use-placement-subsystemhooks----aot-size-trimming--exact-vm-wiring — Set.prototype ES2025 methods

use crate::coerce::to_number;
use crate::collections::{alloc_collection, collection_size, set_add, set_delete, set_has};
use crate::object::get_prop_result;
use crate::string::value_to_bool;
use crate::proxy::is_callable;
use crate::vm::Vm;
use ibex_heap::{CellHeader, CellKind, SmallValueArrayCell};
use ibex_value::{HeapPtr32, SmallValue, Value};

pub const SET_OP_UNION: u32 = 0;
pub const SET_OP_INTERSECTION: u32 = 1;
pub const SET_OP_DIFFERENCE: u32 = 2;
pub const SET_OP_SYMMETRIC_DIFFERENCE: u32 = 3;
pub const SET_OP_IS_SUBSET_OF: u32 = 4;
pub const SET_OP_IS_SUPERSET_OF: u32 = 5;
pub const SET_OP_IS_DISJOINT_FROM: u32 = 6;

fn require_set_ptr(vm: &mut Vm, this: Value) -> Result<HeapPtr32, Value> {
    if let Some(p) = this.as_ptr()
        && this.is_object()
    {
        let hdr = unsafe { *(vm.heap.ptr_to_raw(p) as *const CellHeader) };
        if hdr.kind() == Some(CellKind::Set) {
            return Ok(p);
        }
    }
    Err(vm.make_type_error("Set method called on incompatible receiver"))
}

/// ES2025 `GetSetRecord(obj)`: returns `(size: f64, has_fn: Value, keys_fn: Value)`.
/// Size is either a non-negative integer `f64` or `+Infinity`.
#[inline(never)]
fn get_set_record(vm: &mut Vm, obj: Value) -> Result<(f64, Value, Value), Value> {
    if !obj.is_object() {
        return Err(vm.make_type_error("Set operation argument must be an object"));
    }
    let saved = vm.push_root(obj);
    let a_size = vm.roots.atoms.intern("size");
    let raw_size = get_prop_result(vm, vm.root_at(saved), a_size, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    let num_size = to_number(vm, raw_size).inspect_err(|_| vm.pop_roots(saved))?;
    if num_size.is_nan() {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Set-like size must not be NaN"));
    }
    let int_size = if num_size.is_infinite() {
        num_size
    } else if num_size == 0.0 {
        0.0
    } else {
        num_size.trunc()
    };
    if int_size < 0.0 {
        vm.pop_roots(saved);
        return Err(vm.make_range_error("Set-like size must be non-negative"));
    }
    let a_has = vm.roots.atoms.intern("has");
    let has_fn = get_prop_result(vm, vm.root_at(saved), a_has, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, has_fn) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Set-like 'has' property is not callable"));
    }
    let r_has = vm.push_root(has_fn);
    let a_keys = vm.roots.atoms.intern("keys");
    let keys_fn = get_prop_result(vm, vm.root_at(saved), a_keys, None)
        .inspect_err(|_| vm.pop_roots(saved))?;
    if !is_callable(vm, keys_fn) {
        vm.pop_roots(saved);
        return Err(vm.make_type_error("Set-like 'keys' property is not callable"));
    }
    let has_live = vm.root_at(r_has);
    vm.pop_roots(saved);
    Ok((int_size, has_live, keys_fn))
}

/// Open `GetKeysIterator(other, keys_fn)` returning `(iter_obj, next_fn)`.
#[inline(never)]
fn get_keys_iterator(vm: &mut Vm, other: Value, keys_fn: Value) -> Result<(Value, Value), Value> {
    let iter = vm.call_value(keys_fn, other, &[])?;
    if !iter.is_object() {
        return Err(vm.make_type_error("Set-like keys() did not return an object"));
    }
    let r_it = vm.push_root(iter);
    let next_fn = get_prop_result(vm, vm.root_at(r_it), vm.wk.next, None)
        .inspect_err(|_| vm.pop_roots(r_it))?;
    if !is_callable(vm, next_fn) {
        vm.pop_roots(r_it);
        return Err(vm.make_type_error("Iterator next is not callable"));
    }
    let it_live = vm.root_at(r_it);
    vm.pop_roots(r_it);
    Ok((it_live, next_fn))
}

/// Step `(iter, next_fn)` -> `Ok(Some(val))` or `Ok(None)` when done.
#[inline(never)]
fn iter_step_value(vm: &mut Vm, iter: Value, next_fn: Value) -> Result<Option<Value>, Value> {
    let res = vm.call_value(next_fn, iter, &[])?;
    if !res.is_object() {
        return Err(vm.make_type_error("Iterator result is not an object"));
    }
    let r_res = vm.push_root(res);
    let done_v = get_prop_result(vm, vm.root_at(r_res), vm.wk.done, None)
        .inspect_err(|_| vm.pop_roots(r_res))?;
    if unsafe { value_to_bool(vm.heap.cage_base(), done_v) } {
        vm.pop_roots(r_res);
        return Ok(None);
    }
    let val = get_prop_result(vm, vm.root_at(r_res), vm.wk.value, None)
        .inspect_err(|_| vm.pop_roots(r_res))?;
    vm.pop_roots(r_res);
    Ok(Some(val))
}

/// Close an iterator on normal early return (propagates close error if `return()` throws).
#[inline(never)]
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

/// Close an iterator on abrupt throw (preserves original `err` even if `return()` throws).
#[inline(never)]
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

/// Clone all live elements of `src_set` into a fresh `Set` object.
fn clone_set(vm: &mut Vm, src_set_root: usize) -> Result<HeapPtr32, Value> {
    let proto = vm.roots.intrinsics.set_proto;
    let dst = alloc_collection(vm, CellKind::Set, proto)
        .map_err(|_| vm.make_range_error("Out of memory"))?;
    let r_dst = vm.push_root(Value::from_object(dst));
    let mut i = 0usize;
    loop {
        let src_ptr = vm.root_at(src_set_root).as_ptr().unwrap();
        let entries = unsafe {
            (*(vm.heap.ptr_to_raw(src_ptr) as *const ibex_heap::CollectionCell)).entries
        };
        if entries.is_null() {
            break;
        }
        let raw = vm.heap.ptr_to_raw(entries);
        let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
        if i >= len {
            break;
        }
        let sv = unsafe {
            *(raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue).add(i)
        };
        i += 1;
        if sv != SmallValue::EMPTY {
            let v = vm.unpack_small_value(sv);
            let dst_live = vm.root_at(r_dst).as_ptr().unwrap();
            set_add(vm, dst_live, v, false).map_err(|_| {
                vm.pop_roots(r_dst);
                vm.make_range_error("Out of memory")
            })?;
        }
        if (i & 127) == 0 && vm.charge_runtime_fuel(4).is_err() {
            vm.pop_roots(r_dst);
            return Err(Value::UNDEFINED);
        }
    }
    let out = vm.root_at(r_dst).as_ptr().unwrap();
    vm.pop_roots(r_dst);
    Ok(out)
}

/// Entry cursor over a rooted `Set`, matching `Set.prototype.forEach`: the collection is re-read
/// from its root on every step (user callbacks may move it), and `clear()` restarts the walk.
struct SetCursor {
    root: usize,
    idx: usize,
    epoch: u32,
}

impl SetCursor {
    fn new(vm: &Vm, root: usize) -> Self {
        let col = vm.root_at(root).as_ptr().unwrap();
        let epoch =
            unsafe { (*(vm.heap.ptr_to_raw(col) as *const ibex_heap::CollectionCell)).clear_epoch };
        Self { root, idx: 0, epoch }
    }
}

#[inline]
fn next_set_cursor_elem(vm: &mut Vm, cursor: &mut SetCursor) -> Result<Option<Value>, Value> {
    let mut skips = 0u32;
    loop {
        let col = vm.root_at(cursor.root).as_ptr().unwrap();
        let (entries, cur_epoch) = unsafe {
            let c = &*(vm.heap.ptr_to_raw(col) as *const ibex_heap::CollectionCell);
            (c.entries, c.clear_epoch)
        };
        if cur_epoch != cursor.epoch {
            cursor.idx = 0;
            cursor.epoch = cur_epoch;
        }
        if entries.is_null() {
            return Ok(None);
        }
        let raw = vm.heap.ptr_to_raw(entries);
        let len = unsafe { (*(raw as *const SmallValueArrayCell)).len as usize };
        if cursor.idx >= len {
            return Ok(None);
        }
        let sv = unsafe {
            *(raw.add(core::mem::size_of::<SmallValueArrayCell>()) as *const SmallValue)
                .add(cursor.idx)
        };
        cursor.idx += 1;
        if sv != SmallValue::EMPTY {
            return Ok(Some(vm.unpack_small_value(sv)));
        }
        skips += 1;
        if (skips & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
            return Err(Value::UNDEFINED);
        }
    }
}

/// Dispatch all 7 ES2025 `Set.prototype` methods (`SET_OP_*`).
#[inline(never)]
pub fn builtin_set_es2025(
    vm: &mut Vm,
    op: u32,
    this: Value,
    args: &[Value],
) -> Result<Value, Value> {
    let _ = require_set_ptr(vm, this)?;
    let other = args.first().copied().unwrap_or(Value::UNDEFINED);
    let saved = vm.push_root(this);
    let r_other = vm.push_root(other);
    let (other_size, has_fn, keys_fn) = match get_set_record(vm, vm.root_at(r_other)) {
        Ok(r) => r,
        Err(e) => {
            vm.pop_roots(saved);
            return Err(e);
        }
    };
    let r_has = vm.push_root(has_fn);
    let r_keys = vm.push_root(keys_fn);

    let out = match op {
        SET_OP_UNION => {
            let (it, nxt) = match get_keys_iterator(vm, vm.root_at(r_other), vm.root_at(r_keys)) {
                Ok(v) => v,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let r_it = vm.push_root(it);
            let r_nxt = vm.push_root(nxt);
            let res_set = match clone_set(vm, saved) {
                Ok(p) => p,
                Err(e) => {
                    let e2 = iter_close_abrupt(vm, vm.root_at(r_it), e);
                    vm.pop_roots(saved);
                    return Err(e2);
                }
            };
            let r_res = vm.push_root(Value::from_object(res_set));
            let mut steps = 0u32;
            loop {
                let next_val = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                    Ok(Some(v)) => v,
                    Ok(None) => break,
                    Err(e) => {
                        vm.pop_roots(saved);
                        return Err(e);
                    }
                };
                let dst = vm.root_at(r_res).as_ptr().unwrap();
                if set_add(vm, dst, next_val, false).is_err() {
                    let oom = vm.make_range_error("Out of memory");
                    let e2 = iter_close_abrupt(vm, vm.root_at(r_it), oom);
                    vm.pop_roots(saved);
                    return Err(e2);
                }
                steps += 1;
                if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    vm.pop_roots(saved);
                    return Err(Value::UNDEFINED);
                }
            }
            Ok(vm.root_at(r_res))
        }
        SET_OP_INTERSECTION => {
            let proto = vm.roots.intrinsics.set_proto;
            let res_set = alloc_collection(vm, CellKind::Set, proto).map_err(|_| {
                vm.pop_roots(saved);
                vm.make_range_error("Out of memory")
            })?;
            let r_res = vm.push_root(Value::from_object(res_set));
            let this_size = collection_size(vm, vm.root_at(saved).as_ptr().unwrap()) as f64;
            if this_size <= other_size {
                let mut cursor = SetCursor::new(vm, saved);
                let r: Result<Value, Value> = loop {
                    let elem = match next_set_cursor_elem(vm, &mut cursor) {
                        Ok(Some(v)) => v,
                        Ok(None) => break Ok(vm.root_at(r_res)),
                        Err(e) => break Err(e),
                    };
                    let r_el = vm.push_root(elem);
                    let in_other = match vm.call_value(
                        vm.root_at(r_has),
                        vm.root_at(r_other),
                        &[vm.root_at(r_el)],
                    ) {
                        Ok(v) => unsafe { value_to_bool(vm.heap.cage_base(), v) },
                        Err(e) => {
                            vm.pop_roots(r_el);
                            break Err(e);
                        }
                    };
                    if in_other {
                        let dst = vm.root_at(r_res).as_ptr().unwrap();
                        if set_add(vm, dst, vm.root_at(r_el), false).is_err() {
                            vm.pop_roots(r_el);
                            break Err(vm.make_range_error("Out of memory"));
                        }
                    }
                    vm.pop_roots(r_el);
                };
                r
            } else {
                let (it, nxt) =
                    match get_keys_iterator(vm, vm.root_at(r_other), vm.root_at(r_keys)) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                let r_it = vm.push_root(it);
                let r_nxt = vm.push_root(nxt);
                let mut steps = 0u32;
                loop {
                    let elem = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                        Ok(Some(v)) => v,
                        Ok(None) => break,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                    let this_ptr = vm.root_at(saved).as_ptr().unwrap();
                    if set_has(vm, this_ptr, elem) {
                        let dst = vm.root_at(r_res).as_ptr().unwrap();
                        if set_add(vm, dst, elem, false).is_err() {
                            let oom = vm.make_range_error("Out of memory");
                            let e2 = iter_close_abrupt(vm, vm.root_at(r_it), oom);
                            vm.pop_roots(saved);
                            return Err(e2);
                        }
                    }
                    steps += 1;
                    if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                        vm.pop_roots(saved);
                        return Err(Value::UNDEFINED);
                    }
                }
                Ok(vm.root_at(r_res))
            }
        }
        SET_OP_DIFFERENCE => {
            let res_set = match clone_set(vm, saved) {
                Ok(p) => p,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let r_res = vm.push_root(Value::from_object(res_set));
            let this_size = collection_size(vm, vm.root_at(saved).as_ptr().unwrap()) as f64;
            if this_size <= other_size {
                let mut cursor = SetCursor::new(vm, r_res);
                let r: Result<Value, Value> = loop {
                    let elem = match next_set_cursor_elem(vm, &mut cursor) {
                        Ok(Some(v)) => v,
                        Ok(None) => break Ok(vm.root_at(r_res)),
                        Err(e) => break Err(e),
                    };
                    let r_el = vm.push_root(elem);
                    let in_other = match vm.call_value(
                        vm.root_at(r_has),
                        vm.root_at(r_other),
                        &[vm.root_at(r_el)],
                    ) {
                        Ok(v) => unsafe { value_to_bool(vm.heap.cage_base(), v) },
                        Err(e) => {
                            vm.pop_roots(r_el);
                            break Err(e);
                        }
                    };
                    if in_other {
                        let dst = vm.root_at(r_res).as_ptr().unwrap();
                        let _ = set_delete(vm, dst, vm.root_at(r_el));
                    }
                    vm.pop_roots(r_el);
                };
                r
            } else {
                let (it, nxt) =
                    match get_keys_iterator(vm, vm.root_at(r_other), vm.root_at(r_keys)) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                let r_it = vm.push_root(it);
                let r_nxt = vm.push_root(nxt);
                let mut steps = 0u32;
                loop {
                    let elem = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                        Ok(Some(v)) => v,
                        Ok(None) => break,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                    let dst = vm.root_at(r_res).as_ptr().unwrap();
                    let _ = set_delete(vm, dst, elem);
                    steps += 1;
                    if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                        vm.pop_roots(saved);
                        return Err(Value::UNDEFINED);
                    }
                }
                Ok(vm.root_at(r_res))
            }
        }
        SET_OP_SYMMETRIC_DIFFERENCE => {
            let (it, nxt) = match get_keys_iterator(vm, vm.root_at(r_other), vm.root_at(r_keys)) {
                Ok(v) => v,
                Err(e) => {
                    vm.pop_roots(saved);
                    return Err(e);
                }
            };
            let r_it = vm.push_root(it);
            let r_nxt = vm.push_root(nxt);
            let res_set = match clone_set(vm, saved) {
                Ok(p) => p,
                Err(e) => {
                    let e2 = iter_close_abrupt(vm, vm.root_at(r_it), e);
                    vm.pop_roots(saved);
                    return Err(e2);
                }
            };
            let r_res = vm.push_root(Value::from_object(res_set));
            let mut steps = 0u32;
            loop {
                let elem = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                    Ok(Some(v)) => v,
                    Ok(None) => break,
                    Err(e) => {
                        vm.pop_roots(saved);
                        return Err(e);
                    }
                };
                let this_ptr = vm.root_at(saved).as_ptr().unwrap();
                let dst = vm.root_at(r_res).as_ptr().unwrap();
                let in_res = set_has(vm, dst, elem);
                if set_has(vm, this_ptr, elem) {
                    if in_res {
                        let _ = set_delete(vm, dst, elem);
                    }
                } else if !in_res && set_add(vm, dst, elem, false).is_err() {
                    let oom = vm.make_range_error("Out of memory");
                    let e2 = iter_close_abrupt(vm, vm.root_at(r_it), oom);
                    vm.pop_roots(saved);
                    return Err(e2);
                }
                steps += 1;
                if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                    vm.pop_roots(saved);
                    return Err(Value::UNDEFINED);
                }
            }
            Ok(vm.root_at(r_res))
        }
        SET_OP_IS_SUBSET_OF => {
            let this_size = collection_size(vm, vm.root_at(saved).as_ptr().unwrap()) as f64;
            if this_size > other_size {
                Ok(Value::FALSE)
            } else {
                let mut cursor = SetCursor::new(vm, saved);
                let r: Result<Value, Value> = loop {
                    let elem = match next_set_cursor_elem(vm, &mut cursor) {
                        Ok(Some(v)) => v,
                        Ok(None) => break Ok(Value::TRUE),
                        Err(e) => break Err(e),
                    };
                    let in_other =
                        match vm.call_value(vm.root_at(r_has), vm.root_at(r_other), &[elem]) {
                            Ok(v) => unsafe { value_to_bool(vm.heap.cage_base(), v) },
                            Err(e) => break Err(e),
                        };
                    if !in_other {
                        break Ok(Value::FALSE);
                    }
                };
                r
            }
        }
        SET_OP_IS_SUPERSET_OF => {
            let this_size = collection_size(vm, vm.root_at(saved).as_ptr().unwrap()) as f64;
            if this_size < other_size {
                Ok(Value::FALSE)
            } else {
                let (it, nxt) =
                    match get_keys_iterator(vm, vm.root_at(r_other), vm.root_at(r_keys)) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                let r_it = vm.push_root(it);
                let r_nxt = vm.push_root(nxt);
                let mut steps = 0u32;
                let mut answer = Value::TRUE;
                loop {
                    let elem = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                        Ok(Some(v)) => v,
                        Ok(None) => break,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                    let this_ptr = vm.root_at(saved).as_ptr().unwrap();
                    if !set_has(vm, this_ptr, elem) {
                        if let Err(e) = iter_close_normal(vm, vm.root_at(r_it)) {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                        answer = Value::FALSE;
                        break;
                    }
                    steps += 1;
                    if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                        vm.pop_roots(saved);
                        return Err(Value::UNDEFINED);
                    }
                }
                Ok(answer)
            }
        }
        SET_OP_IS_DISJOINT_FROM => {
            let this_size = collection_size(vm, vm.root_at(saved).as_ptr().unwrap()) as f64;
            if this_size <= other_size {
                let mut cursor = SetCursor::new(vm, saved);
                let r: Result<Value, Value> = loop {
                    let elem = match next_set_cursor_elem(vm, &mut cursor) {
                        Ok(Some(v)) => v,
                        Ok(None) => break Ok(Value::TRUE),
                        Err(e) => break Err(e),
                    };
                    let in_other =
                        match vm.call_value(vm.root_at(r_has), vm.root_at(r_other), &[elem]) {
                            Ok(v) => unsafe { value_to_bool(vm.heap.cage_base(), v) },
                            Err(e) => break Err(e),
                        };
                    if in_other {
                        break Ok(Value::FALSE);
                    }
                };
                r
            } else {
                let (it, nxt) =
                    match get_keys_iterator(vm, vm.root_at(r_other), vm.root_at(r_keys)) {
                        Ok(v) => v,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                let r_it = vm.push_root(it);
                let r_nxt = vm.push_root(nxt);
                let mut steps = 0u32;
                let mut answer = Value::TRUE;
                loop {
                    let elem = match iter_step_value(vm, vm.root_at(r_it), vm.root_at(r_nxt)) {
                        Ok(Some(v)) => v,
                        Ok(None) => break,
                        Err(e) => {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                    };
                    let this_ptr = vm.root_at(saved).as_ptr().unwrap();
                    if set_has(vm, this_ptr, elem) {
                        if let Err(e) = iter_close_normal(vm, vm.root_at(r_it)) {
                            vm.pop_roots(saved);
                            return Err(e);
                        }
                        answer = Value::FALSE;
                        break;
                    }
                    steps += 1;
                    if (steps & 63) == 0 && vm.charge_runtime_fuel(4).is_err() {
                        vm.pop_roots(saved);
                        return Err(Value::UNDEFINED);
                    }
                }
                Ok(answer)
            }
        }
        _ => Err(vm.make_type_error("Unknown Set ES2025 method")),
    };
    vm.pop_roots(saved);
    out
}
