//! @ref LLP 0032.003#2.3 — prove the zero test and effect order of two recursive calls.
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};

#[cfg(test)]
mod tests;

pub(crate) struct ZeroBranch {
    pub(crate) arg: u8,
    pub(crate) zero: u8,
    pub(crate) dst: u8,
    pub(crate) target: usize,
    pub(crate) jump_on_zero: bool,
}

pub(crate) fn zero_branch(code: &[DecodedInst]) -> Option<ZeroBranch> {
    let [load, test, jump, fall, ..] = code else {
        return None;
    };
    let Op::LoadZero(zero) = load.op else {
        return None;
    };
    let (dst, x, y, equal) = match test.op {
        Op::Eq { dst, a, b } | Op::StrictEq { dst, a, b } => (dst, a, b, true),
        Op::Neq { dst, a, b } | Op::StrictNeq { dst, a, b } => (dst, a, b, false),
        _ => return None,
    };
    let arg = match (x == zero, y == zero) {
        (true, false) => y,
        (false, true) => x,
        _ => return None,
    };
    let (cond, pc, taken) = match jump.op {
        Op::JTrue { cond, target } => (cond, target, true),
        Op::JFalse { cond, target } => (cond, target, false),
        _ => return None,
    };
    if cond != dst || pc < fall.pc || code.iter().any(|d| matches!(d.op, Op::NewRestArray { .. })) {
        return None;
    }
    let index = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    Some(ZeroBranch {
        arg,
        zero,
        dst,
        target: index,
        jump_on_zero: equal == taken,
    })
}

// @ref LLP 0032.003#2.3 — two sibling calls must read the same own
// global and pass identical pure arguments. No result or temporary may
// overwrite an argument used by the next call or the first return value.
fn sibling(code: &[DecodedInst], keep: Option<u8>) -> Option<(u16, i8, u8)> {
    let [get, step, call, ..] = code else {
        return None;
    };
    let Op::GetGlobalById { dst: fun, atom, .. } = get.op else {
        return None;
    };
    let Op::AddI8N {
        dst: count,
        src: 0,
        imm,
    } = step.op
    else {
        return None;
    };
    let Op::Call2 {
        dst,
        callee,
        a0,
        a1: 1,
    } = call.op
    else {
        return None;
    };
    if fun != callee
        || count != a0
        || count == fun
        || imm == 0
        || [fun, count, dst].iter().any(|&r| r < 2 || Some(r) == keep)
    {
        return None;
    }
    Some((atom, imm, dst))
}

pub(crate) fn children(calls: &[DecodedInst]) -> Option<(i8, u16)> {
    let (name, step, left) = sibling(calls, None)?;
    let (other, delta, right) = sibling(&calls[3..], Some(left))?;
    let tail = &calls[6..];
    let [alloc, one, two, ret] = tail else {
        return None;
    };
    let Op::NewObjectWithBuffer { dst, tid } = alloc.op else {
        return None;
    };
    if (other, delta) != (name, step)
        || dst == left
        || dst == right
        || !matches!(one.op, Op::PutOwnBySlot { obj, slot: 0, val } if obj == dst && val == left)
        || !matches!(two.op, Op::PutOwnBySlot { obj, slot: 1, val } if obj == dst && val == right)
        || !matches!(ret.op, Op::Ret(r) if r == dst)
    {
        return None;
    }
    Some((step, tid))
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) mod arm {
    use super::*;
    use crate::arch::{CodeBuf, aarch64_enc::Arm64Asm};
    use ibex_bc::{
        FUNC_FLAG_ASYNC, FUNC_FLAG_CLASS_CTOR, FUNC_FLAG_GENERATOR, FUNC_FLAG_NEEDS_ARGC,
    };
    use ibex_vm::{jit_rt::JitHelperId, vm::Vm};

    #[derive(Copy, Clone, PartialEq)]
    enum Input {
        Other,
        Argument,
        Literal(u32),
        Prefix(u32),
        Joined(u32, u32),
        Array(u16),
    }

    // Interpret the straight-line inputs symbolically. The literal may be
    // allocated before, after or between the two string additions.
    fn leaf(body: &[DecodedInst]) -> Option<(u16, u16, u32, u32, bool)> {
        let [inputs @ .., alloc, first, second, ret] = body else {
            return None;
        };
        let Op::NewObjectWithBuffer { dst, tid } = alloc.op else {
            return None;
        };
        let Op::PutOwnBySlot {
            obj,
            slot: 0,
            val: x,
        } = first.op
        else {
            return None;
        };
        let Op::PutOwnBySlot {
            obj: next,
            slot: 1,
            val: y,
        } = second.op
        else {
            return None;
        };
        if inputs.len() != 5
            || obj != dst
            || next != dst
            || dst == x
            || dst == y
            || !matches!(ret.op, Op::Ret(r) if r == dst)
        {
            return None;
        }
        let mut regs = [Input::Other; 256];
        regs[1] = Input::Argument;
        for inst in inputs {
            let (r, value) = match inst.op {
                Op::LoadStr { dst, sid } => (dst, Input::Literal(sid)),
                Op::NewArrayWithBuffer { dst, tid } => (dst, Input::Array(tid)),
                Op::Add { dst, a, b } => (
                    dst,
                    match (regs[a as usize], regs[b as usize]) {
                        (Input::Literal(l), Input::Argument) => Input::Prefix(l),
                        (Input::Prefix(l), Input::Literal(r)) => Input::Joined(l, r),
                        _ => return None,
                    },
                ),
                _ => return None,
            };
            regs[r as usize] = value;
        }
        match (regs[x as usize], regs[y as usize]) {
            (Input::Array(a), Input::Joined(l, r)) => Some((tid, a, l, r, false)),
            (Input::Joined(l, r), Input::Array(a)) => Some((tid, a, l, r, true)),
            _ => None,
        }
    }

    pub(crate) fn emit(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Vec<u8>> {
        if code.len() > 32
            || vm.heap.max_heap_bytes < ibex_heap::DEFAULT_MAX_HEAP_BYTES
            || vm.heap.gc_stress
        {
            return None;
        }
        let test = zero_branch(code)?;
        if test.arg != 0 || test.zero < 2 || test.dst < 2 || test.jump_on_zero {
            return None;
        }
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if meta.exc_count != 0
            || meta.num_params != 2
            || !(2..=40).contains(&meta.num_regs)
            || meta.flags
                & (FUNC_FLAG_ASYNC
                    | FUNC_FLAG_GENERATOR
                    | FUNC_FLAG_CLASS_CTOR
                    | FUNC_FLAG_NEEDS_ARGC)
                != 0
        {
            return None;
        }
        let (leaf, array, prefix, suffix, reverse) = leaf(code.get(3..test.target)?)?;
        let calls = code.get(test.target..)?;
        let (step, parent) = children(calls)?;
        if view.obj_template(leaf)?.len() != 2 || view.obj_template(parent)?.len() != 2 {
            return None;
        }
        let numbers = m.arr_tmpl_doubles.get(array as usize)?;
        if !(1..=16).contains(&numbers.len())
            || numbers
                .iter()
                .any(|&v| ibex_value::SmallValue::try_from_f64_smi(v).is_none())
        {
            return None;
        }
        // The IC predicts a shape. Look up this instruction's key on that
        // shape independently, since other instructions may share the IC.
        let Op::GetGlobalById { atom, ic, .. } = calls[0].op else {
            return None;
        };
        let shape = m.ics_storage.get(id as usize)?.get(ic as usize)?.entries[0].shape_id;
        let key = *m.mod_str_atoms.get(atom as usize)?;
        if key == u32::MAX
            || shape == 0
            || !vm.shapes.is_valid_id(shape)
            || vm.shapes.is_dict(shape)
        {
            return None;
        }
        let prop = vm.shapes.lookup(shape, key)?;
        if prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0
            || [
                "IBEX_JIT_NO_RECORD_TREE",
                "IBEX_JIT_NO_RECORD_BATCH",
                "IBEX_JIT_NO_SHARED_LITERALS",
                "IBEX_JIT_NO_TEMPLATE_TWO",
                "IBEX_JIT_NO_LITERAL_SMIS",
            ]
            .iter()
            .any(|k| std::env::var_os(k).is_some())
        {
            return None;
        }
        let old = std::env::var_os("IBEX_JIT_NO_OLD_BATCH").is_none();
        let mut buf = CodeBuf::new();
        let mut a = Arm64Asm::new(&mut buf);
        // Keep x0..x2 and the caller's LR. The immutable entry embeds only
        // module indices, shape feedback and flags, never heap addresses.
        a.mov_imm64(3, u64::from(shape) | (u64::from(prop.slot) << 32));
        a.mov_imm64(4, u64::from(prefix) | (u64::from(suffix) << 32));
        a.mov_imm64(
            5,
            u64::from(leaf) | (u64::from(parent) << 16) | (u64::from(array) << 32),
        );
        a.mov_imm64(
            6,
            u64::from(step as u8) | (u64::from(reverse) << 8) | (u64::from(old) << 9),
        );
        a.ldr_x(16, 0, crate::abi::VM_OFF_JIT_HELPERS as u32);
        a.ldr_x(16, 16, JitHelperId::RecordTree as u32 * 8);
        a.buf.emit_u32(0xd61f_0200); // br x16
        Some(buf.finish().ok()?.0)
    }
}
