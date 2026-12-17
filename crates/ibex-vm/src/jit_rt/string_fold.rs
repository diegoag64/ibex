//! @ref LLP 0032.003#2.3 — bounded string folds, with no guest calls or allocation.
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
    let atoms = &vm.modules.get(frame.module_id() as usize)?.mod_str_atoms;
    let data = |obj: Value, id: u16| {
        let atom = *atoms.get(usize::from(id))?;
        if atom == u32::MAX {
            return None;
        }
        match fast_own_prop_desc(vm, obj, atom) {
            FastOwnProp::Data { val, .. } => Some(val),
            _ => None,
        }
    };
    let math = data(
        Value::from_object(vm.roots.intrinsics.global_obj),
        names as u16,
    )?;
    let mul = data(math, (names >> 16) as u16)?;
    let proto = vm.roots.intrinsics.string_proto;
    if proto.is_null() || !is_intrinsic_native(vm, mul, BuiltinId::MathImul) {
        return None;
    }
    let char_code = data(Value::from_object(proto), u16::from_le_bytes([lo, hi]))?;
    if !is_intrinsic_native(vm, char_code, BuiltinId::StringCharCodeAt) {
        return None;
    }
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
