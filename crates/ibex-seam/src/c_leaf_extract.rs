//! Scalar, POD-struct, prototype-lockdown, and EPT TypedArray extraction helpers
//! (split from `c_leaf.rs`).

use core::ffi::{CStr, c_char};

use ibex_heap::{
    ArrayBufferCell, CellHeader, CellKind, FLAG_IMMUTABLE_PROTO, NativeFnCell, ObjectCell,
    TypedArrayCell, TypedArrayKind,
};
use ibex_value::{HeapPtr32, Value};
use ibex_vm::Vm;
use ibex_vm::bigint::{BigIntVal, alloc_bigint, read_bigint};
use ibex_vm::builtins::BuiltinId;
use ibex_vm::descriptor::{freeze_object, read_accessor_pair};
use ibex_vm::object::{alloc_object_with_proto, put_own_prop_unchecked, read_own_slot};
use ibex_vm::shape::PROP_ACCESSOR;
use ibex_vm::typed_array::is_typed_array_detached;

use crate::c_leaf::{
    AB_READ_ALLOWED_FLAGS, AB_WRITE_ALLOWED_FLAGS, CLeafRegistry, IbxSeamCPodDesc,
    IbxSeamCTypeKind, POD_ALLOWED_FLAGS, TA_ALLOWED_FLAGS,
};

pub(crate) fn extract_pod_into_scratch(
    vm: &mut Vm,
    val: Value,
    pd: &IbxSeamCPodDesc,
    scratch: *mut u8,
) -> Result<bool, Value> {
    let Some((pod_ptr, pod_shape)) = extract_plain_pod_obj(vm, val) else {
        return Ok(false);
    };
    let num_fields = pd.num_fields as usize;
    if num_fields > 0 && pd.fields.is_null() {
        return Ok(false);
    }
    let fields = if num_fields == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(pd.fields, num_fields) }
    };
    let byte_size = pd.byte_size as usize;
    for fld in fields {
        if fld.name.is_null() {
            return Ok(false);
        }
        let Ok(fname) = unsafe { CStr::from_ptr(fld.name) }.to_str() else {
            return Ok(false);
        };
        let Some(fkind) = IbxSeamCTypeKind::from_u8(fld.kind) else {
            return Ok(false);
        };
        let Some((fsize, falign)) = fkind.scalar_size_align() else {
            return Ok(false);
        };
        let off = fld.byte_offset as usize;
        if off.checked_add(fsize).is_none_or(|e| e > byte_size) || !off.is_multiple_of(falign) {
            return Ok(false);
        }
        let atom = vm.try_intern_atom(fname).map_err(|_| Value::UNDEFINED)?;
        let Some(fv) = read_own_data_prop(vm, pod_ptr, pod_shape, atom) else {
            return Ok(false);
        };
        let dst = unsafe { scratch.add(off) };
        match fkind {
            IbxSeamCTypeKind::Bool => {
                let Some(b) = fv.as_bool() else { return Ok(false) };
                unsafe { *dst = u8::from(b) };
            }
            IbxSeamCTypeKind::I32 => {
                let Some(x) = extract_exact_i32(fv) else { return Ok(false) };
                unsafe { *(dst as *mut i32) = x };
            }
            IbxSeamCTypeKind::U32 => {
                let Some(x) = extract_exact_u32(fv) else { return Ok(false) };
                unsafe { *(dst as *mut u32) = x };
            }
            IbxSeamCTypeKind::I53 => {
                let Some(x) = extract_exact_i53(fv) else { return Ok(false) };
                unsafe { *(dst as *mut i64) = x };
            }
            IbxSeamCTypeKind::I64 => {
                let Some(x) = extract_exact_i64(vm, fv) else { return Ok(false) };
                unsafe { *(dst as *mut i64) = x };
            }
            IbxSeamCTypeKind::U64 => {
                let Some(x) = extract_exact_u64(vm, fv) else { return Ok(false) };
                unsafe { *(dst as *mut u64) = x };
            }
            IbxSeamCTypeKind::F64 => {
                let Some(x) = fv.as_f64() else { return Ok(false) };
                unsafe { *(dst as *mut f64) = x };
            }
            _ => return Ok(false),
        }
    }
    Ok(true)
}

pub(crate) fn materialize_pod_from_scratch(
    vm: &mut Vm,
    pd: &IbxSeamCPodDesc,
    scratch: *const u8,
) -> Result<Value, Value> {
    let num_fields = pd.num_fields as usize;
    let fields = if num_fields == 0 {
        &[]
    } else {
        unsafe { core::slice::from_raw_parts(pd.fields, num_fields) }
    };
    let byte_size = pd.byte_size as usize;
    let cap = (num_fields.max(1) as u16).min(64);
    let mut scope = vm.root_scope();
    let obj_proto = scope.vm().roots.intrinsics.object_proto;
    let obj_ptr = alloc_object_with_proto(scope.vm(), obj_proto, cap).map_err(|_| Value::UNDEFINED)?;
    let h_obj = scope.root(Value::from_object(obj_ptr));
    for fld in fields {
        let fname = unsafe { CStr::from_ptr(fld.name) }
            .to_str()
            .map_err(|_| Value::UNDEFINED)?;
        let fkind = IbxSeamCTypeKind::from_u8(fld.kind).ok_or(Value::UNDEFINED)?;
        let (fsize, falign) = fkind.scalar_size_align().ok_or(Value::UNDEFINED)?;
        let off = fld.byte_offset as usize;
        if off.checked_add(fsize).is_none_or(|e| e > byte_size) || !off.is_multiple_of(falign) {
            return Err(Value::UNDEFINED);
        }
        let src = unsafe { scratch.add(off) };
        let fv = match fkind {
            IbxSeamCTypeKind::Bool => Value::from_bool(unsafe { *src } != 0),
            IbxSeamCTypeKind::I32 => Value::from_f64(unsafe { *(src as *const i32) } as f64),
            IbxSeamCTypeKind::U32 => Value::from_f64(unsafe { *(src as *const u32) } as f64),
            IbxSeamCTypeKind::I53 => Value::from_f64(unsafe { *(src as *const i64) } as f64),
            IbxSeamCTypeKind::F64 => Value::from_f64(unsafe { *(src as *const f64) }),
            IbxSeamCTypeKind::I64 => {
                let v = unsafe { *(src as *const i64) };
                alloc_bigint(scope.vm(), &BigIntVal::from_i64(v)).map_err(|_| Value::UNDEFINED)?
            }
            IbxSeamCTypeKind::U64 => {
                let v = unsafe { *(src as *const u64) };
                alloc_bigint(scope.vm(), &BigIntVal::from_u64(v)).map_err(|_| Value::UNDEFINED)?
            }
            _ => return Err(Value::UNDEFINED),
        };
        let h_fv = scope.root(fv);
        let atom = scope.vm().try_intern_atom(fname).map_err(|_| Value::UNDEFINED)?;
        let obj_live = scope.get_ptr(h_obj);
        let fv_live = scope.get(h_fv);
        put_own_prop_unchecked(scope.vm(), obj_live, atom, fv_live)
            .map_err(|_| Value::UNDEFINED)?;
    }
    Ok(scope.get(h_obj))
}

pub(crate) fn raise_trap_error(vm: &mut Vm, status: u32, msg_ptr: *const c_char) -> Value {
    let raw = if msg_ptr.is_null() {
        "trap"
    } else {
        unsafe { CStr::from_ptr(msg_ptr) }.to_str().unwrap_or("trap")
    };
    let msg = format!("ibex-ts trap: {raw}");
    match status {
        1..=7 | 10..=12 => vm.make_range_error(&msg),
        _ => {
            let p = vm.roots.intrinsics.error_proto;
            vm.make_error_with_proto(p, "Error", &msg)
        }
    }
}

#[inline]
pub(crate) fn extract_exact_i32(val: Value) -> Option<i32> {
    let f = val.as_f64()?;
    if f.is_finite() && (-2_147_483_648.0..=2_147_483_647.0).contains(&f) && f.trunc() == f {
        Some(if f == 0.0 { 0 } else { f as i32 })
    } else {
        None
    }
}

#[inline]
pub(crate) fn extract_exact_u32(val: Value) -> Option<u32> {
    let f = val.as_f64()?;
    if f.is_finite() && (0.0..=4_294_967_295.0).contains(&f) && f.trunc() == f {
        Some(if f == 0.0 { 0 } else { f as u32 })
    } else {
        None
    }
}

#[inline]
pub(crate) fn extract_exact_i53(val: Value) -> Option<i64> {
    let f = val.as_f64()?;
    if f.is_finite()
        && (-9_007_199_254_740_991.0..=9_007_199_254_740_991.0).contains(&f)
        && f.trunc() == f
    {
        Some(if f == 0.0 { 0 } else { f as i64 })
    } else {
        None
    }
}

#[inline]
pub(crate) fn extract_exact_i64(vm: &Vm, val: Value) -> Option<i64> {
    if !val.is_bigint() {
        return None;
    }
    let ptr = val.as_ptr()?;
    if ptr.is_null() {
        return None;
    }
    read_bigint(vm, ptr).to_i64_exact()
}

#[inline]
pub(crate) fn extract_exact_u64(vm: &Vm, val: Value) -> Option<u64> {
    if !val.is_bigint() {
        return None;
    }
    let ptr = val.as_ptr()?;
    if ptr.is_null() {
        return None;
    }
    let bi = read_bigint(vm, ptr);
    if bi.neg || bi.limbs.len() > 2 {
        return None;
    }
    let lo = bi.limbs.first().copied().unwrap_or(0) as u64;
    let hi = bi.limbs.get(1).copied().unwrap_or(0) as u64;
    Some(lo | (hi << 32))
}

#[inline]
pub(crate) fn extract_plain_pod_obj(vm: &Vm, val: Value) -> Option<(HeapPtr32, u32)> {
    if !val.is_object() {
        return None;
    }
    let ptr = val.as_ptr()?;
    if ptr.is_null() {
        return None;
    }
    let raw = vm.heap.ptr_to_raw(ptr);
    let hdr = unsafe { *(raw as *const CellHeader) };
    if hdr.kind() != Some(CellKind::Object) || (hdr.flags() & !POD_ALLOWED_FLAGS) != 0 {
        return None;
    }
    let obj = unsafe { &*(raw as *const ObjectCell) };
    if obj.proto != vm.roots.intrinsics.object_proto {
        return None;
    }
    Some((ptr, hdr.extra))
}

#[inline]
pub(crate) fn read_own_data_prop(vm: &Vm, obj: HeapPtr32, shape: u32, atom: u32) -> Option<Value> {
    let desc = vm.shapes.lookup(shape, atom)?;
    if (desc.attrs & PROP_ACCESSOR) != 0 {
        return None;
    }
    Some(read_own_slot(vm, obj, desc.slot))
}

#[inline]
pub(crate) fn seal_leaf_cell(vm: &mut Vm, ptr: HeapPtr32) {
    freeze_object(vm, ptr);
    unsafe {
        (*(vm.heap.ptr_to_raw(ptr) as *mut CellHeader)).meta |= FLAG_IMMUTABLE_PROTO;
    }
}

fn ta_ctor_name(kind: TypedArrayKind) -> &'static str {
    match kind {
        TypedArrayKind::Uint8 => "Uint8Array",
        TypedArrayKind::Int8 => "Int8Array",
        TypedArrayKind::Uint8Clamped => "Uint8ClampedArray",
        TypedArrayKind::Int16 => "Int16Array",
        TypedArrayKind::Uint16 => "Uint16Array",
        TypedArrayKind::Int32 => "Int32Array",
        TypedArrayKind::Uint32 => "Uint32Array",
        TypedArrayKind::Float16 => "Float16Array",
        TypedArrayKind::Float32 => "Float32Array",
        TypedArrayKind::Float64 => "Float64Array",
        TypedArrayKind::BigInt64 => "BigInt64Array",
        TypedArrayKind::BigUint64 => "BigUint64Array",
    }
}

fn lookup_intrinsic_ta_proto(vm: &mut Vm, kind: TypedArrayKind) -> Option<HeapPtr32> {
    match kind {
        TypedArrayKind::Uint8 => Some(vm.roots.intrinsics.uint8_array_proto),
        TypedArrayKind::Int32 => Some(vm.roots.intrinsics.int32_array_proto),
        TypedArrayKind::Float64 => Some(vm.roots.intrinsics.float64_array_proto),
        other => {
            let g = vm.roots.intrinsics.global_obj;
            if g.is_null() {
                return None;
            }
            let a_ctor = vm.try_intern_atom(ta_ctor_name(other)).ok()?;
            let a_proto = vm.try_intern_atom("prototype").ok()?;
            let g_hdr = unsafe { *(vm.heap.ptr_to_raw(g) as *const CellHeader) };
            if g_hdr.kind() != Some(CellKind::Object) {
                return None;
            }
            let desc = vm.shapes.lookup(g_hdr.extra, a_ctor)?;
            if (desc.attrs & PROP_ACCESSOR) != 0 {
                return None;
            }
            let ctor_v = read_own_slot(vm, g, desc.slot);
            if !ctor_v.is_object() {
                return None;
            }
            let ctor_p = ctor_v.as_ptr()?;
            let ctor_hdr = unsafe { *(vm.heap.ptr_to_raw(ctor_p) as *const CellHeader) };
            let props_p = match ctor_hdr.kind() {
                Some(CellKind::NativeFn) => unsafe {
                    (*(vm.heap.ptr_to_raw(ctor_p) as *const NativeFnCell)).props
                },
                Some(CellKind::Object) => ctor_p,
                _ => return None,
            };
            if props_p.is_null() {
                return None;
            }
            let p_hdr = unsafe { *(vm.heap.ptr_to_raw(props_p) as *const CellHeader) };
            let p_desc = vm.shapes.lookup(p_hdr.extra, a_proto)?;
            if (p_desc.attrs & PROP_ACCESSOR) != 0 {
                return None;
            }
            let proto_v = read_own_slot(vm, props_p, p_desc.slot);
            if !proto_v.is_object() {
                return None;
            }
            proto_v.as_ptr()
        }
    }
}

fn check_native_getter(
    vm: &Vm,
    obj: HeapPtr32,
    shape: u32,
    atom: u32,
    expected_id: BuiltinId,
) -> bool {
    let Some(desc) = vm.shapes.lookup(shape, atom) else {
        return false;
    };
    if (desc.attrs & PROP_ACCESSOR) == 0 {
        return false;
    }
    let pair = read_own_slot(vm, obj, desc.slot);
    let (getter, setter) = read_accessor_pair(vm, pair);
    if !setter.is_undefined() || !getter.is_object() {
        return false;
    }
    let Some(gp) = getter.as_ptr() else {
        return false;
    };
    if gp.is_null() {
        return false;
    }
    let raw = vm.heap.ptr_to_raw(gp);
    let hdr = unsafe { *(raw as *const CellHeader) };
    hdr.kind() == Some(CellKind::NativeFn) && hdr.extra == expected_id as u32
}

fn check_subarray_method(vm: &Vm, obj: HeapPtr32, shape: u32, atom: u32) -> bool {
    let Some(desc) = vm.shapes.lookup(shape, atom) else {
        return false;
    };
    if (desc.attrs & PROP_ACCESSOR) != 0 {
        return false;
    }
    let v = read_own_slot(vm, obj, desc.slot);
    if !v.is_object() {
        return false;
    }
    let Some(p) = v.as_ptr() else {
        return false;
    };
    if p.is_null() {
        return false;
    }
    let raw = vm.heap.ptr_to_raw(p);
    let hdr = unsafe { *(raw as *const CellHeader) };
    hdr.kind() == Some(CellKind::NativeFn) && hdr.extra == BuiltinId::TypedArraySubarray as u32
}

pub(crate) fn resolve_pristine_ta_proto_cached(vm: &mut Vm, kind: TypedArrayKind) -> Option<HeapPtr32> {
    let bit = match kind {
        TypedArrayKind::Uint8 => 1u8,
        TypedArrayKind::Int32 => 2u8,
        TypedArrayKind::Float64 => 4u8,
        _ => 0u8,
    };
    if bit != 0
        && vm.locked_down
        && let Some(reg) = vm
            .host_seam_registry
            .as_ref()
            .and_then(|b| b.downcast_ref::<CLeafRegistry>())
        && (reg.pristine_intrinsic_mask & bit) != 0
    {
        return match kind {
            TypedArrayKind::Uint8 => Some(vm.roots.intrinsics.uint8_array_proto),
            TypedArrayKind::Int32 => Some(vm.roots.intrinsics.int32_array_proto),
            TypedArrayKind::Float64 => Some(vm.roots.intrinsics.float64_array_proto),
            _ => None,
        };
    }
    let proto = resolve_pristine_ta_proto(vm, kind)?;
    if bit != 0
        && vm.locked_down
        && let Some(reg) = vm
            .host_seam_registry
            .as_mut()
            .and_then(|b| b.downcast_mut::<CLeafRegistry>())
    {
        reg.pristine_intrinsic_mask |= bit;
    }
    Some(proto)
}

fn resolve_pristine_ta_proto(vm: &mut Vm, kind: TypedArrayKind) -> Option<HeapPtr32> {
    let expected_proto = lookup_intrinsic_ta_proto(vm, kind)?;
    if expected_proto.is_null() {
        return None;
    }
    let a_buffer = vm.try_intern_atom("buffer").ok()?;
    let a_byte_len = vm.try_intern_atom("byteLength").ok()?;
    let a_byte_off = vm.try_intern_atom("byteOffset").ok()?;
    let a_length = vm.try_intern_atom("length").ok()?;
    let a_subarray = vm.try_intern_atom("subarray").ok()?;
    let obj_proto = vm.roots.intrinsics.object_proto;
    if obj_proto.is_null() || expected_proto == obj_proto {
        return None;
    }

    let mut cur = expected_proto;
    let mut hops = 0u32;
    let mut saw_ta_proto = false;
    let mut saw_obj_proto = false;
    while !cur.is_null() && hops < 4 {
        let raw = vm.heap.ptr_to_raw(cur);
        let hdr = unsafe { *(raw as *const CellHeader) };
        if hdr.kind() != Some(CellKind::Object)
            || !hdr.is_frozen_cell()
            || !hdr.has_immutable_proto()
        {
            return None;
        }
        let shape = hdr.extra;
        let next = unsafe { (*(raw as *const ObjectCell)).proto };
        if cur == obj_proto {
            if !next.is_null() {
                return None;
            }
            for a in [a_buffer, a_byte_len, a_byte_off, a_length, a_subarray] {
                if vm.shapes.lookup(shape, a).is_some() {
                    return None;
                }
            }
            saw_obj_proto = true;
            break;
        } else if cur == expected_proto {
            for a in [a_buffer, a_byte_len, a_byte_off, a_length] {
                if vm.shapes.lookup(shape, a).is_some() {
                    return None;
                }
            }
            if vm.shapes.lookup(shape, a_subarray).is_some()
                && !check_subarray_method(vm, cur, shape, a_subarray)
            {
                return None;
            }
        } else {
            if hops != 1 || next != obj_proto {
                return None;
            }
            if !check_native_getter(vm, cur, shape, a_buffer, BuiltinId::TypedArrayBufferGetter)
                || !check_native_getter(vm, cur, shape, a_byte_len, BuiltinId::TypedArrayByteLengthGetter)
                || !check_native_getter(vm, cur, shape, a_byte_off, BuiltinId::TypedArrayByteOffsetGetter)
                || !check_native_getter(vm, cur, shape, a_length, BuiltinId::TypedArrayLengthGetter)
                || !check_subarray_method(vm, cur, shape, a_subarray)
            {
                return None;
            }
            saw_ta_proto = true;
        }
        cur = next;
        hops += 1;
    }
    (saw_ta_proto && saw_obj_proto).then_some(expected_proto)
}

#[inline]
pub(crate) fn extract_ta_raw(
    vm: &Vm,
    val: Value,
    expected_kind: TypedArrayKind,
    expected_proto: HeapPtr32,
    elem_size: usize,
    writable: bool,
    empty_dummy: *mut u64,
) -> Option<(*mut u8, u32, usize, usize)> {
    if !val.is_object() {
        return None;
    }
    let ptr = val.as_ptr()?;
    if ptr.is_null() {
        return None;
    }
    let raw = vm.heap.ptr_to_raw(ptr);
    let hdr = unsafe { *(raw as *const CellHeader) };
    if hdr.kind() != Some(CellKind::TypedArray) || hdr.aux() != (expected_kind as u16) {
        return None;
    }
    if (hdr.flags() & !TA_ALLOWED_FLAGS) != 0 {
        return None;
    }
    let ta = unsafe { &*(raw as *const TypedArrayCell) };
    if !ta.props.is_null() || ta.proto != expected_proto || is_typed_array_detached(vm, ta) {
        return None;
    }
    let start = ta.byte_offset as usize;
    let byte_len = ta.byte_len as usize;
    let end = start.checked_add(byte_len)?;
    let ept_handle = if !ta.buffer.is_null() {
        let ab_raw = vm.heap.ptr_to_raw(ta.buffer);
        let ab_hdr = unsafe { *(ab_raw as *const CellHeader) };
        if ab_hdr.kind() != Some(CellKind::ArrayBuffer) {
            return None;
        }
        let allowed_ab = if writable {
            AB_WRITE_ALLOWED_FLAGS
        } else {
            AB_READ_ALLOWED_FLAGS
        };
        if (ab_hdr.flags() & !allowed_ab) != 0 {
            return None;
        }
        let ab = unsafe { &*(ab_raw as *const ArrayBufferCell) };
        if !ab.props.is_null() || ab.ept_handle != ta.ept_handle {
            return None;
        }
        let ab_len = ab.header.extra as usize;
        if end > ab_len {
            return None;
        }
        ab.ept_handle
    } else {
        ta.ept_handle
    };
    if !byte_len.is_multiple_of(elem_size) {
        return None;
    }
    let elem_len = byte_len / elem_size;
    if elem_len > i32::MAX as usize
        || byte_len > u32::MAX as usize
        || byte_len > isize::MAX as usize
    {
        return None;
    }
    if byte_len == 0 {
        return Some((empty_dummy as *mut u8, 0, 0, 0));
    }
    let (base_ptr, backing_len) = if writable {
        vm.heap.ept.resolve_buffer_rw(ept_handle)?
    } else {
        let (p, l) = vm.heap.ept.resolve_buffer_ro(ept_handle)?;
        (p as *mut u8, l)
    };
    if base_ptr.is_null() || end > backing_len {
        return None;
    }
    let data_ptr = unsafe { base_ptr.add(start) };
    if elem_size > 1 && !(data_ptr as usize).is_multiple_of(elem_size) {
        return None;
    }
    let rng_s = data_ptr as usize;
    let rng_e = rng_s.checked_add(byte_len)?;
    Some((data_ptr, elem_len as u32, rng_s, rng_e))
}
