//! Restartability of the saved bytecode instruction for a stepped dense fill.

use super::dense_fill_range;
use crate::vm::Vm;
use ibex_value::Value;

use crate::abi::VmState;
use crate::object_fast::{FastOwnProp, fast_own_prop_desc};
use ibex_bc::decode::{DecodedOp, decode_inst};

fn inputs(vm: &Vm) -> Option<(DecodedOp, &[Value], &crate::modules_rt::LoadedModule)> {
    let frame = unsafe { vm.state.fp.as_ref()? };
    let module = vm.modules.get(frame.module_id() as usize)?;
    let code = module
        .view()
        .function_code(module.func_metas.get(frame.fn_id as usize)?)?;
    let pc = (vm.state.cur_ip as usize).wrapping_sub(code.as_ptr() as usize);
    let inst = decode_inst(code, pc).ok()?;
    if frame.regs.is_null() {
        return None;
    }
    // Both dispatchers publish the caller's register file before entering a suspending helper.
    let regs =
        unsafe { std::slice::from_raw_parts(frame.regs.cast::<Value>(), frame.num_regs.into()) };
    Some((inst.op, regs, module))
}

fn may_pause(vm: &Vm) -> bool {
    vm.state.fuel_remaining_u64 != u64::MAX
        && vm.allow_pause_active
        && vm.nested_rust_depth == 0
        && vm.state.fuel_slice_granted != 0
        && vm.locked_down
}

/// @ref LLP 0031.007#charge — pause the fused instruction before lookup can enter a getter.
#[unsafe(no_mangle)]
pub(crate) unsafe extern "C" fn ibex_defer_fill_lookup(
    state: *mut VmState,
    receiver: u64,
    a0: u64,
    a1: u64,
    argc: u32,
) -> i32 {
    let mut vm = unsafe { crate::slow::vm_from_state(state) };
    let actual = [Value(a0), Value(a1)];
    let Some(args) = actual.get(..argc as usize) else {
        return 0;
    };
    defer_fill_lookup(&mut vm, Value(receiver), Some(args)) as i32
}

// The interpreter reads the saved operands itself. A compact native
// call must additionally prove its private operands agree with them.
pub(crate) fn defer_fill_lookup(vm: &mut Vm, this_val: Value, actual: Option<&[Value]>) -> bool {
    if !may_pause(vm) || !this_val.is_object() {
        return false;
    }
    let Some((op, regs, module)) = inputs(vm) else {
        return false;
    };
    let (obj, atom, indices, argc) = match op {
        DecodedOp::CallProp0 { obj, atom, .. } => (obj, atom, [0, 0], 0),
        DecodedOp::CallProp1 { obj, atom, a0, .. } => (obj, atom, [a0, 0], 1),
        DecodedOp::CallProp2 {
            obj, atom, a0, a1, ..
        } => (obj, atom, [a0, a1], 2),
        _ => return false,
    };
    let mut saved = [Value::UNDEFINED; 2];
    let args = &mut saved[..argc];
    for (arg, &index) in args.iter_mut().zip(&indices) {
        let Some(&v) = regs.get(index as usize) else {
            return false;
        };
        *arg = v;
    }
    if regs.get(obj as usize) != Some(&this_val) || actual.is_some_and(|a| a != args) {
        return false;
    }
    let Some(key) = vm.roots.atoms.lookup("fill") else {
        return false;
    };
    let Some(name) = module.view().string_entry(atom.into()) else {
        return false;
    };
    if name.raw
        != (if name.is_two_byte {
            b"f\0i\0l\0l\0".as_slice()
        } else {
            b"fill".as_slice()
        })
    {
        return false;
    }
    let Some(range) = dense_fill_range(vm, this_val, args) else {
        return false;
    };
    if range.fuel() == 0 {
        return false;
    }
    let proto = Value::from_object(vm.roots.intrinsics.array_proto);
    let FastOwnProp::Data {
        val,
        writable: false,
        configurable: false,
    } = fast_own_prop_desc(vm, proto, key)
    else {
        return false;
    };
    crate::collections::collections_builtins::is_intrinsic_native(
        vm,
        val,
        crate::builtins::BuiltinId::ArrayFill,
    ) && vm.defer_unpaid_charge(range.fuel())
}

fn evaluated_call(vm: &Vm, actual: Value, this_val: Value, args: &[Value]) -> bool {
    let Some((op, regs, _)) = inputs(vm) else {
        return false;
    };
    let reg = |index: u8| regs.get(index as usize).copied();
    let direct = |f, recv| reg(f) == Some(actual) && reg(recv) == Some(this_val);
    match (op, args) {
        (DecodedOp::Call { base, argc, .. }, _) => {
            let i = base as usize;
            usize::from(argc) == args.len()
                && regs.get(i) == Some(&actual)
                && regs.get(i + 1) == Some(&this_val)
                && regs.get(i + 2..i + 2 + args.len()) == Some(args)
        }
        (
            DecodedOp::CallThis0 {
                callee: f, this_r, ..
            },
            [],
        ) => direct(f, this_r),
        (
            DecodedOp::CallThis1 {
                callee: f,
                this_r,
                a0,
                ..
            },
            [x],
        ) => direct(f, this_r) && reg(a0) == Some(*x),
        (
            DecodedOp::CallThis2 {
                callee: f,
                this_r,
                a0,
                a1,
                ..
            },
            [x, y],
        ) => direct(f, this_r) && reg(a0) == Some(*x) && reg(a1) == Some(*y),
        _ => false,
    }
}

/// @ref LLP 0031.007#charge — only a direct call with already evaluated operands may retry.
pub(crate) fn defer_array_fill(
    vm: &mut Vm,
    callee: Value,
    this_val: Value,
    args: &[Value],
) -> bool {
    if !may_pause(vm) {
        return false;
    }
    let Some(range) = dense_fill_range(vm, this_val, args) else {
        return false;
    };
    let units = range.fuel();
    units != 0 && evaluated_call(vm, callee, this_val, args) && vm.defer_unpaid_charge(units)
}
