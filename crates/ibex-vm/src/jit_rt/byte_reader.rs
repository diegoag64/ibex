//! @ref LLP 0032.003#2.3 — commit both numeric stores after the last possible miss.
use super::{CallFrame, Value, Vm, VmState};
use crate::builtin_ids::BuiltinId;
use crate::collections::collections_builtins::is_intrinsic_native;
use ibex_heap::{
    ArrayBufferCell, CellHeader, CellKind, ClosureCell, ObjectCell, SmallValueArrayCell,
};
use ibex_value::{HeapPtr32, SmallValue};

pub(super) unsafe extern "C" fn read(
    state: *mut VmState,
    fp: *mut CallFrame,
    out: *mut u64,
    target: u64,
    layout: u64,
    holders: u64,
) -> i32 {
    let mut reason = crate::jit_exit::JIT_EXIT_REASON_SPEC_GUARD;
    let result = {
        // SAFETY: the installed entry receives the active verified frame.
        let mut vm = unsafe { crate::slow::vm_from_state(state) };
        cached_byte(
            &mut vm,
            unsafe { &*fp },
            target,
            layout,
            holders,
            &mut reason,
        )
    };
    if let Some(value) = result {
        unsafe { out.write(value.raw()) };
        super::DISPATCH_OK
    } else {
        unsafe { super::ibex_jit_deopt_to_interp_with_reason(state, fp, 0, reason, out) }
    }
}

#[inline(always)]
fn object(vm: &Vm, v: Value) -> Option<&ObjectCell> {
    let ptr = v.as_ptr().filter(|p| v.is_object() && !p.is_null())?;
    let raw = vm.heap.ptr_to_raw(ptr);
    // SAFETY: inspect the header of a live tagged object before casting it.
    if unsafe { (*raw.cast::<CellHeader>()).kind() } != Some(CellKind::Object) {
        return None;
    }
    Some(unsafe { &*raw.cast::<ObjectCell>() })
}

#[inline(always)]
fn slot(vm: &Vm, base: HeapPtr32, obj: &ObjectCell, index: u8) -> Option<*mut SmallValue> {
    let cap = obj.header.aux() as usize;
    let i = usize::from(index);
    // SAFETY: the inline and overflow headers both precede their packed slots.
    // These pointers are used only during this non-collecting entry.
    if i < cap {
        return Some(unsafe {
            vm.heap
                .ptr_to_raw(base)
                .cast::<ObjectCell>()
                .add(1)
                .cast::<SmallValue>()
                .add(i)
        });
    }
    if obj.overflow.is_null() {
        return None;
    }
    let raw = vm
        .heap
        .ptr_to_raw(obj.overflow)
        .cast::<SmallValueArrayCell>();
    let ov = unsafe { &*raw };
    if i - cap >= ov.len.min(ov.header.extra) as usize {
        return None;
    }
    Some(unsafe { raw.add(1).cast::<SmallValue>().add(i - cap) })
}

#[inline(always)]
fn method(vm: &Vm, proto: HeapPtr32, shape: u32, index: u8) -> Option<Value> {
    if proto.is_null() {
        return None;
    }
    let holder = object(vm, Value::from_object(proto))?;
    if holder.header.extra != shape {
        return None;
    }
    let p = slot(vm, proto, holder, index)?;
    unsafe { p.read() }.unpack_inline().ok()
}

#[inline(always)]
fn cached_byte(
    vm: &mut Vm,
    frame: &CallFrame,
    target: u64,
    layout: u64,
    holders: u64,
    reason: &mut u8,
) -> Option<Value> {
    let [cache, view, pos, capture, regs, child_slot, native_slot, _] = layout.to_le_bytes();
    let shape = target as u32;
    let obj = object(vm, frame.this_val)?;
    let base = frame.this_val.as_ptr()?;
    if frame.mod_id != vm.state.cur_module_id
        || obj.header.extra != shape
        || obj.header.is_frozen_cell()
        || obj.header.has_immutable_proto()
        || vm.shapes.is_proto(shape)
    {
        return None;
    }
    let cached = slot(vm, base, obj, cache)?;
    let value = unsafe { cached.read() }.as_smi()?;
    if value != super::string_fold::captured_smi(vm, frame, capture, true)? {
        return Some(Value::from_i32(value));
    }
    // A hit above calls no one. A miss skips one guest method frame. Keep
    // its original entry charge and reserve enough guest stack for that frame.
    if vm.state.fuel_budget_left <= 1 {
        *reason = crate::jit_exit::JIT_EXIT_REASON_FUEL;
        return None;
    }
    if vm.state.fp.wrapping_add(1) >= vm.state.frames_end
        || frame
            .regs
            .wrapping_add(usize::from(frame.num_regs) + usize::from(regs))
            > vm.state.reg_stack_end
        || vm.state.jit_depth >= crate::abi::AOT_MAX_DEPTH
    {
        return None;
    }
    let child = method(vm, obj.proto, holders as u32, child_slot)?;
    let ptr = child
        .as_ptr()
        .filter(|p| child.is_object() && !p.is_null())?;
    let raw = vm.heap.ptr_to_raw(ptr);
    // SAFETY: check the live method, including its module, on each entry.
    if unsafe { (*raw.cast::<CellHeader>()).kind() } != Some(CellKind::Closure) {
        return None;
    }
    let closure = unsafe { &*raw.cast::<ClosureCell>() };
    if closure.module_id != frame.module_id() || closure.header.extra != (target >> 32) as u32 {
        return None;
    }
    let cursor = slot(vm, base, obj, pos)?;
    let index = unsafe { cursor.read() }.as_smi()?;
    let next = SmallValue::from_smi(index + 1)?;
    let dv = unsafe { slot(vm, base, obj, view)?.read() }
        .unpack_inline()
        .ok()?;
    let byte = read_view(vm, dv, index, (holders >> 32) as u32, native_slot)?;
    let packed = SmallValue::from_smi(byte)?;
    // SAFETY: all checks precede these two non-pointer overwrites. No
    // safepoint or guest call occurred since we resolved the field addresses.
    unsafe {
        cursor.write(next);
        cached.write(packed);
    }
    vm.state.fuel_budget_left -= 1;
    Some(Value::from_i32(byte))
}

#[inline(always)]
fn read_view(vm: &Vm, dv: Value, index: i32, shape: u32, native_slot: u8) -> Option<i32> {
    let data = object(vm, dv)?;
    if data.header.flags() & ibex_heap::FLAG_DATAVIEW == 0
        || data.header.extra != vm.state.dataview_shape_id
        || !is_intrinsic_native(
            vm,
            method(vm, data.proto, shape, native_slot)?,
            BuiltinId::DataViewGetUint8,
        )
    {
        return None;
    }
    // The canonical DataView has three private fields, in allocation order.
    // A length-tracking view has no integer length and takes the ordinary call.
    if vm.state.dataview_shape_id == 0 || data.header.aux() < 3 {
        return None;
    }
    let base = vm.heap.ptr_to_raw(dv.as_ptr()?).cast::<ObjectCell>();
    // SAFETY: the live view shape and capacity cover all three packed slots.
    let [backing, offset, len] = unsafe { base.add(1).cast::<[SmallValue; 3]>().read() };
    let (offset, len) = (
        usize::try_from(offset.as_smi()?).ok()?,
        usize::try_from(len.as_smi()?).ok()?,
    );
    if index as usize >= len {
        return None;
    }
    let buffer = backing.unpack_inline().ok()?;
    let ptr = buffer
        .as_ptr()
        .filter(|p| buffer.is_object() && !p.is_null())?;
    let raw = vm.heap.ptr_to_raw(ptr);
    if unsafe { (*raw.cast::<CellHeader>()).kind() } != Some(CellKind::ArrayBuffer) {
        return None;
    }
    let ab = unsafe { &*raw.cast::<ArrayBufferCell>() };
    if ab.header.flags() & (ibex_heap::FLAG_AB_SHARED | ibex_heap::FLAG_AB_RESIZABLE) != 0 {
        return None;
    }
    let (bytes, n) = vm.heap.ept.resolve_buffer_ro(ab.ept_handle)?;
    if offset.checked_add(len)? > n.min(ab.header.extra as usize) {
        return None;
    }
    // SAFETY: the checked EPT entry covers the view and index is in range.
    Some(i32::from(unsafe { *bytes.add(offset + index as usize) }))
}
