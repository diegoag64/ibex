//! @ref LLP 0032.003#2.3 — bounded string operations without guest calls or collection.
use super::{CallFrame, Value, Vm, VmState};
use crate::builtin_ids::BuiltinId;
use crate::collections::collections_builtins::is_intrinsic_native;
use crate::object_fast::{FastOwnProp, fast_own_prop_desc};

pub(super) unsafe extern "C" fn run(
    state: *mut VmState,
    fp: *const CallFrame,
    layout: u64,
    factor: i32,
    names: u32,
    outputs: u32,
) -> u32 {
    // SAFETY: the backedge dispatcher supplies the active verified frame.
    let frame = unsafe { *fp };
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    u32::from(fold(&mut vm, frame, layout, factor, names, outputs).is_some())
}

fn own_data(vm: &Vm, frame: &CallFrame, obj: Value, id: u16) -> Option<Value> {
    let atoms = &vm.modules.get(frame.module_id() as usize)?.mod_str_atoms;
    let atom = *atoms.get(usize::from(id))?;
    if atom == u32::MAX {
        return None;
    }
    match fast_own_prop_desc(vm, obj, atom) {
        FastOwnProp::Data { val, .. } => Some(val),
        _ => None,
    }
}

fn native_char_code_at(vm: &Vm, frame: &CallFrame, id: u16) -> Option<()> {
    let proto = vm.roots.intrinsics.string_proto;
    if proto.is_null() {
        return None;
    }
    let method = own_data(vm, frame, Value::from_object(proto), id)?;
    is_intrinsic_native(vm, method, BuiltinId::StringCharCodeAt).then_some(())
}

fn fold(
    vm: &mut Vm,
    frame: CallFrame,
    layout: u64,
    factor: i32,
    names: u32,
    outputs: u32,
) -> Option<()> {
    let [text, index, acc, len, global, constant, product, unit] = layout.to_le_bytes();
    let [lo, hi, sum, stride] = outputs.to_le_bytes();
    // SAFETY: the selector takes register numbers from this verified function.
    // No heap reference survives a call, refill or collection.
    let reg = |r: u8| unsafe { frame.regs.add(usize::from(r)) };
    let read = |r| Value(unsafe { *reg(r) });
    let string = read(text);
    let start = read(index).as_f64()?;
    let seed = read(acc).as_f64()?;
    if !string.is_string() || f64::from(start as u32) != start || f64::from(seed as i32) != seed {
        return None;
    }
    let data = |obj, id| own_data(vm, &frame, obj, id);
    let math = data(
        Value::from_object(vm.roots.intrinsics.global_obj),
        names as u16,
    )?;
    let mul = data(math, (names >> 16) as u16)?;
    if !is_intrinsic_native(vm, mul, BuiltinId::MathImul) {
        return None;
    }
    native_char_code_at(vm, &frame, u16::from_le_bytes([lo, hi]))?;
    // SAFETY: checked string tag above. string_parts resolves external storage
    // through the EPT. The length check also rejects a failed resolution.
    let (bytes, wide, n, _) = unsafe { crate::string::string_parts(&vm.heap, string.as_ptr()?) };
    let stride = u32::from(stride);
    let first = start as u32;
    if wide || bytes.len() != n as usize || first >= n || n > u32::MAX - stride {
        return None;
    }
    let ticks = (n - first)
        .div_ceil(stride)
        .min(vm.state.fuel_budget_left.saturating_sub(1));
    if ticks == 0 {
        return None;
    }
    let mut hash = seed as i32;
    let mut pos = first;
    for _ in 1..ticks {
        hash = hash
            .wrapping_mul(factor)
            .wrapping_add(i32::from(bytes[pos as usize]));
        pos += stride;
    }
    // Materialize the last iteration, including the full unshifted sum
    // when it crossed the signed 32-bit boundary. Resume at the next test.
    let last = hash.wrapping_mul(factor);
    let c = i32::from(bytes[pos as usize]);
    let write = |r, v: Value| unsafe { *reg(r) = v.raw() };
    write(global, math);
    write(constant, Value::from_i32(factor));
    write(product, Value::from_i32(last));
    write(unit, Value::from_i32(c));
    write(sum, Value::from_f64(f64::from(last) + f64::from(c)));
    write(acc, Value::from_i32(last.wrapping_add(c)));
    write(index, Value::from_f64(f64::from(pos + stride)));
    write(len, Value::from_f64(f64::from(n)));
    vm.state.fuel_budget_left -= ticks;
    Some(())
}

// @ref LLP 0032.003#2.3 — the whole run must fit before the next fuel poll.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) unsafe extern "C" fn ascii_scan(
    state: *mut VmState,
    fp: *mut CallFrame,
    out: *mut u64,
    layout: u64,
) -> i32 {
    // @ref LLP 0032.000#2.3 — repeated misses can retire the entry and
    // recompile the general loop. Running out of fuel never counts as a miss.
    let mut reason = crate::jit_exit::JIT_EXIT_REASON_SPEC_GUARD;
    let result = {
        // SAFETY: ordinary JIT entry on the active verified frame. Release
        // the VM guard and all borrowed storage before any interpreter retry.
        let mut vm = unsafe { crate::slow::vm_from_state(state) };
        scan(&mut vm, unsafe { &*fp }, layout, &mut reason)
    };
    if let Some(value) = result {
        unsafe { out.write(value.raw()) };
        super::DISPATCH_OK
    } else {
        unsafe { super::ibex_jit_deopt_to_interp_with_reason(state, fp, 0, reason, out) }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn scan(vm: &mut Vm, frame: &CallFrame, layout: u64, reason: &mut u8) -> Option<Value> {
    use ibex_heap::{CellHeader, CellKind};

    let [text, array, start, copy, lo, hi, ..] = layout.to_le_bytes();
    // SAFETY: the emitter accepts only argument registers for these inputs.
    let read = |r: u8| Value(unsafe { *frame.regs.add(usize::from(r)) });
    let string = read(text);
    let p = string.as_ptr().filter(|_| string.is_string())?;
    let header = unsafe { &*vm.heap.ptr_to_raw(p).cast::<CellHeader>() };
    if header.kind() != Some(CellKind::StringInline) {
        return None;
    }
    native_char_code_at(vm, frame, u16::from_le_bytes([lo, hi]))?;
    // SAFETY: the string is inline. No allocation, guest call or safepoint
    // occurs between reading its payload and committing the complete scan.
    let (bytes, wide, n, _) = unsafe { crate::string::string_parts(&vm.heap, p) };
    if n >= vm.state.fuel_budget_left {
        *reason = crate::jit_exit::JIT_EXIT_REASON_FUEL;
        return None;
    }
    if wide || bytes.len() != n as usize || !bytes.is_ascii() {
        return None;
    }
    let value = if copy == 0 {
        Value::from_f64(f64::from(n))
    } else {
        let offset = read(start).as_f64()?;
        if offset < 0.0 || f64::from(offset as i32) != offset {
            return None;
        }
        let dst = byte_span(vm, read(array), offset as usize, bytes.len())?;
        // SAFETY: the private EPT allocation is disjoint from the inline
        // string in the cage. Every byte has passed both range checks.
        unsafe { core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst, bytes.len()) };
        Value::UNDEFINED
    };
    vm.state.fuel_budget_left -= n;
    Some(value)
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn byte_span(vm: &Vm, array: Value, start: usize, n: usize) -> Option<*mut u8> {
    use ibex_heap::{
        ArrayBufferCell, CellHeader, CellKind, FLAG_AB_RESIZABLE, FLAG_AB_SHARED, FLAG_TA_AUTO_LEN,
        TypedArrayCell, TypedArrayKind,
    };

    let p = array.as_ptr().filter(|_| array.is_object())?;
    let raw = vm.heap.ptr_to_raw(p);
    let header = unsafe { &*raw.cast::<CellHeader>() };
    if header.kind() != Some(CellKind::TypedArray)
        || header.aux() != TypedArrayKind::Uint8 as u16
        || header.is_frozen_cell()
        || header.flags() & FLAG_TA_AUTO_LEN != 0
    {
        return None;
    }
    // SAFETY: a live, fixed typed view references an ArrayBuffer cell.
    let view = unsafe { &*raw.cast::<TypedArrayCell>() };
    if view.buffer.is_null() || crate::typed_array::is_typed_array_detached(vm, view) {
        return None;
    }
    let buffer = unsafe { &*vm.heap.ptr_to_raw(view.buffer).cast::<ArrayBufferCell>() };
    if buffer.header.flags() & (FLAG_AB_RESIZABLE | FLAG_AB_SHARED) != 0
        || start + n > view.header.extra.min(view.byte_len) as usize
    {
        return None;
    }
    let ptr = crate::typed_array::ta_resolve_bytes_rw(vm, view, 0, view.byte_len as usize)?;
    Some(ptr.wrapping_add(start))
}

// @ref LLP 0032.003#2.3 — enter with the original frame, before allocating the private array.
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) unsafe extern "C" fn byte_string(
    state: *mut VmState,
    fp: *mut CallFrame,
    out: *mut u64,
    layout: u64,
    names: u64,
) -> i32 {
    let mut reason = crate::jit_exit::JIT_EXIT_REASON_SPEC_GUARD;
    let result = {
        // SAFETY: the installed entry supplies this active, verified frame.
        let mut vm = unsafe { crate::slow::vm_from_state(state) };
        collect_bytes(&mut vm, unsafe { &*fp }, layout, names, &mut reason)
    };
    if let Some(value) = result {
        unsafe { out.write(value.raw()) };
        super::DISPATCH_OK
    } else {
        unsafe { super::ibex_jit_deopt_to_interp_with_reason(state, fp, 0, reason, out) }
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(super) fn captured_smi(vm: &Vm, frame: &CallFrame, slot: u8, cell: bool) -> Option<i32> {
    use ibex_heap::{CellHeader, CellKind, ClosureCell, UpvalCell};
    use ibex_value::SmallValue;

    let ptr = frame
        .closure
        .as_ptr()
        .filter(|p| frame.closure.is_object() && !p.is_null())?;
    let raw = vm.heap.ptr_to_raw(ptr);
    let header = unsafe { &*raw.cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Closure) || u16::from(slot) >= header.aux() {
        return None;
    }
    // SAFETY: the closure owns header.aux() packed slots immediately after its header and fields.
    let cap = unsafe {
        *raw.cast::<ClosureCell>()
            .add(1)
            .cast::<SmallValue>()
            .add(usize::from(slot))
    };
    if !cell {
        return cap.as_smi();
    }
    let val = cap.unpack_inline().ok()?;
    let ptr = val.as_ptr().filter(|p| val.is_cell() && !p.is_null())?;
    let cell = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<UpvalCell>() };
    if cell.header.kind() != Some(CellKind::UpvalCell) {
        return None;
    }
    cell.value.as_smi()
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
fn collect_bytes(
    vm: &mut Vm,
    frame: &CallFrame,
    layout: u64,
    names: u64,
    reason: &mut u8,
) -> Option<Value> {
    use ibex_heap::{CellHeader, CellKind, NativeFnCell, StringInlineCell, string_inline_size};

    let [source, start, count, slot, kind, ascii, ..] = layout.to_le_bytes();
    // SAFETY: the selector accepts only input registers below the parameter count.
    let read = |r: u8| Value(unsafe { *frame.regs.add(usize::from(r)) });
    let count = read(count).as_f64()?;
    let n = count as u32;
    let offset = read(start).as_f64()?;
    if !(1..=128).contains(&n)
        || f64::from(n) != count
        || offset < 0.0
        || f64::from(offset as i32) != offset
        || vm.state.gc_stress != 0
        || vm.nested_rust_depth >= Vm::SPREAD_STACK_GUARD.1
        || vm.state.fast_array_valid_epoch != vm.shapes.proto_epoch
        || vm.state.array_push_clean_epoch != vm.shapes.proto_epoch
        || (kind != 0 && captured_smi(vm, frame, slot, kind == 2)? <= n as i32)
    {
        return None;
    }
    // The global and static method can change without advancing the prototype epoch.
    let array_proto = vm.roots.intrinsics.array_proto;
    let global = vm.roots.intrinsics.global_obj;
    if array_proto.is_null() || global.is_null() {
        return None;
    }
    let push = own_data(vm, frame, Value::from_object(array_proto), names as u16)?;
    let ctor = own_data(vm, frame, Value::from_object(global), (names >> 16) as u16)?;
    if !is_intrinsic_native(vm, push, BuiltinId::ArrayPush)
        || !is_intrinsic_native(vm, ctor, BuiltinId::StringCtor)
    {
        return None;
    }
    // SAFETY: the native constructor check above proves the sidecar layout.
    let props = unsafe { (*vm.heap.ptr_to_raw(ctor.as_ptr()?).cast::<NativeFnCell>()).props };
    if props.is_null() {
        return None;
    }
    let method = own_data(vm, frame, Value::from_object(props), (names >> 32) as u16)?;
    if !is_intrinsic_native(vm, method, BuiltinId::StringFromCharCode) {
        return None;
    }
    let size = string_inline_size(n as usize);
    if vm.state.reg_stack_base.wrapping_add(n as usize) > vm.state.reg_stack_end
        || size > vm.state.nursery_end.saturating_sub(vm.state.nursery_ptr) as usize
    {
        return None;
    }
    let src = byte_span(vm, read(source), offset as usize, n as usize)?;
    // SAFETY: the checked fixed view is backed by an unshared EPT allocation.
    // The nursery bump cannot collect or change the allocation.
    let bytes = unsafe { core::slice::from_raw_parts(src, n as usize) };
    if ascii != 0 && !bytes.is_ascii() {
        return None;
    }
    // @ref LLP 0001#8 — the backedges use the slice, ReflectApply uses the reserve.
    let reserve = vm.state.fuel_remaining_u64;
    let spent = vm.state.fuel_spent.checked_add(u64::from(n));
    if n >= vm.state.fuel_budget_left || u64::from(n) > reserve || spent.is_none() {
        *reason = crate::jit_exit::JIT_EXIT_REASON_FUEL;
        return None;
    }
    let spent = spent?;
    let ptr = vm.heap.try_alloc_nursery(size)?;
    // SAFETY: all checks precede this fresh inline allocation. No guest code
    // can observe the omitted intermediate arrays or the string being filled.
    unsafe {
        let dst = vm.heap.ptr_to_raw(ptr).cast::<StringInlineCell>();
        dst.write(StringInlineCell {
            header: CellHeader::new(CellKind::StringInline, 0, 0, n),
            hash: 0,
            byte_len: n,
        });
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), dst.add(1).cast::<u8>(), bytes.len());
    }
    vm.state.nursery_ptr = vm.heap.nursery_ptr;
    vm.state.fuel_budget_left -= n;
    if reserve != u64::MAX {
        vm.state.fuel_remaining_u64 -= u64::from(n);
    }
    vm.state.fuel_spent = spent;
    Some(Value::from_string(ptr))
}
