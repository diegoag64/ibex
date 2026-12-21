//! @ref LLP 0032.002#2.4 — compose two scalar record operations with a binary factory.
use super::leaf::{self as forward, ordinary_frame};
use ibex_bc::decode::{DecodedInst, DecodedOp as Op, decode_all};
use ibex_vm::Vm;
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Operation {
    Add,
    Sub,
    Mul,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Method {
    pub(super) id: u32,
    pub(super) slot: u16,
    pub(super) op: Operation,
    pub(super) pair: bool,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Leaf {
    pub(super) ordinal: u8,
    pub(super) record: u8,
    pub(super) scalar: u8,
    pub(super) complement: bool,
    pub(super) method: Method,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Composite<G> {
    pub(super) id: u32,
    pub(super) path: [Option<G>; 4],
    pub(super) shape: u32,
    pub(super) proto: u32,
    pub(super) leaves: [Leaf; 2],
    pub(super) join: Method,
    pub(super) blank: bool,
}

// Only the last value held in a guest register matters. Recording the
// source of each value checks aliases and overwritten temporaries.
#[derive(Clone, Copy)]
enum Input {
    Unknown,
    Arg(u8),
    Complement(u8),
    Path(usize),
    Prototype,
    Method(Method),
    One,
    Hole,
    Zero,
    Leaf(Leaf),
    Result([Leaf; 2], Method),
}

// Live pointers and keys are needed only while verifying the body.
// The emitted plan keeps shape IDs and slots, never guest addresses.
pub(super) struct Sample<'a, G> {
    pub(super) vm: &'a Vm,
    pub(super) module: u32,
    pub(super) keys: Vec<u16>,
    pub(super) path: [Option<G>; 4],
    pub(super) shape: u32,
    pub(super) prototype: ibex_value::HeapPtr32,
    pub(super) proto_shape: u32,
    pub(super) capacity: u16,
}

pub(super) fn body(vm: &Vm, module: u32, id: u32) -> Option<(Vec<DecodedInst>, u16)> {
    let m = vm.modules.get(module as usize)?;
    let f = m.funcs.get(id as usize)?;
    if f.num_params != 3
        || f.num_ics < 3
        || f.flags != 0
        || f.code.is_null()
        || f.aot_fn.is_some()
        || m.jit_fns.get(id as usize)?.is_some()
        || *m.jit_hotness.get(id as usize)? != u16::MAX
        || id > i32::MAX as u32 / 8
        || std::env::var_os("IBEX_JIT_NO_COMPOSITE").is_some()
    {
        return None;
    }
    let view = m.view();
    let meta = view.function_meta(id)?;
    if !ordinary_frame(&meta) || meta.num_upvalues != 0 || meta.code_len > 256 {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    if !ibex_bc::decode::distinct_inline_caches(bytes, &code) {
        return None;
    }
    Some((code, f.num_regs))
}
impl<G: Copy> Sample<'_, G> {
    fn method(&self, atom: u16) -> Option<(Method, u16)> {
        let (vm, module) = (self.vm, self.module);
        let m = vm.modules.get(module as usize)?;
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let prop = vm.shapes.lookup(self.proto_shape, key)?;
        if key == u32::MAX
            || prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0
            || prop.slot >= u32::from(self.capacity)
        {
            return None;
        }
        let v = ibex_vm::object::read_own_slot(vm, self.prototype, prop.slot);
        let target = forward::closure(vm, module, v)?.header.extra;
        let (op, pair, regs) = self.overwrite(target)?;
        Some((
            Method {
                id: target,
                slot: prop.slot as u16,
                pair,
                op,
            },
            regs,
        ))
    }

    pub(super) fn overwrite(&self, target: u32) -> Option<(Operation, bool, u16)> {
        let (vm, module) = (self.vm, self.module);
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let f = m.funcs.get(target as usize)?;
        // @ref LLP 0007.019#2.2 — verified zero prefix and field updates.
        if f.pad0 != 7
            || (f.pad1 >> 24) as usize != self.keys.len()
            || (f.pad1 >> 8) & 255 != 3
            || f.num_params != 2
            || f.flags != 0
            || f.code.is_null()
            || f.aot_fn.is_some()
            || m.jit_fns.get(target as usize)?.is_some()
            || *m.jit_hotness.get(target as usize)? != u16::MAX
            || target > i32::MAX as u32 / 8
        {
            return None;
        }
        let meta = view.function_meta(target)?;
        if !ordinary_frame(&meta) || meta.num_upvalues != 0 {
            return None;
        }
        let (prefix, tail) = view
            .function_code(&meta)?
            .split_at_checked(f.pad1 as u8 as usize)?;
        let reads = decode_all(prefix).ok()?;
        for (i, key) in self.keys.iter().enumerate() {
            let atom = match reads.get(i)?.op {
                Op::GetGlobalById { atom, .. } | Op::GetById { atom, .. } => atom,
                _ => return None,
            };
            if atom != *key {
                return None;
            }
        }
        let pair = f.pad1 & (1 << 16) != 0;
        Some((
            operation(vm, module, self.shape, tail, pair)?,
            pair,
            f.num_regs,
        ))
    }
    pub(super) fn scan(
        &self,
        id: u32,
        body: &[DecodedInst],
        out: u8,
    ) -> Option<(Composite<G>, u16)> {
        let (vm, keys) = (self.vm, &self.keys);
        let m = vm.modules.get(self.module as usize)?;
        let mut regs = 0;
        // An otherwise unused property read could start invoking a getter
        // after compilation. Require a live guard for every method we read.
        let mut reads = Vec::new();
        let mut method = |atom| {
            let (method, n) = self.method(atom)?;
            reads.push(method.slot);
            regs = regs.max(n);
            Some(method)
        };
        let mut state = [Input::Unknown; 256];
        state[..3].copy_from_slice(&[Input::Arg(0), Input::Arg(1), Input::Arg(2)]);
        let mut blank = false;
        let mut calls = 0;
        let mut sub_args = 0u8;
        for ins in body {
            let get = |r: u8| state[usize::from(r)];
            let (dst, value) = match ins.op {
                Op::GetGlobalById { dst, atom, .. } if atom == keys[0] => (dst, Input::Path(1)),
                Op::GetById { dst, obj, atom, .. } => {
                    let v = match get(obj) {
                        Input::Path(i) if keys.get(i) == Some(&atom) => Input::Path(i + 1),
                        Input::Path(i)
                            if i == keys.len()
                                && *m.mod_str_atoms.get(atom as usize)? == vm.wk.prototype =>
                        {
                            Input::Prototype
                        }
                        Input::Prototype => Input::Method(method(atom)?),
                        _ => return None,
                    };
                    (dst, v)
                }
                Op::Mov { dst, src } => (dst, get(src)),
                Op::LoadUndef(dst) => (dst, Input::Hole),
                Op::LoadZero(dst) => (dst, Input::Zero),
                Op::LoadI8 { dst, imm: 1 } => (dst, Input::One),
                Op::Sub { dst, a, b } => {
                    let (Input::One, Input::Arg(arg)) = (get(a), get(b)) else {
                        return None;
                    };
                    sub_args |= 1 << arg;
                    (dst, Input::Complement(arg))
                }
                Op::Construct { dst, base, argc: 3 } if !blank => {
                    let [
                        Input::Path(i),
                        Input::Hole,
                        Input::Zero,
                        Input::Zero,
                        Input::Zero,
                        ..,
                    ] = &state[base as usize..]
                    else {
                        return None;
                    };
                    if *i != keys.len() {
                        return None;
                    }
                    blank = true;
                    (dst, Input::Unknown)
                }
                Op::CallThis2 {
                    dst,
                    callee,
                    this_r,
                    a0,
                    a1,
                } if matches!(get(this_r), Input::Prototype) => {
                    let Input::Method(f) = get(callee) else {
                        return None;
                    };
                    calls += 1;
                    (dst, apply(f, get(a0), get(a1), calls)?)
                }
                Op::CallProp2 {
                    dst,
                    obj,
                    atom,
                    a0,
                    a1,
                    ..
                } if matches!(get(obj), Input::Prototype) => {
                    calls += 1;
                    (dst, apply(method(atom)?, get(a0), get(a1), calls)?)
                }
                _ => return None,
            };
            state[dst as usize] = value;
        }
        let Input::Result(leaves, join) = state[out as usize] else {
            return None;
        };
        // Every call must contribute to the result. A discarded factory
        // could have effects on unchecked inputs. Cover every subtraction
        // with an actual numeric scalar guard, including unused results.
        let guarded = [join.slot, leaves[0].method.slot, leaves[1].method.slot];
        if calls != 3
            || reads.iter().any(|slot| !guarded.contains(slot))
            || leaves[0].ordinal == leaves[1].ordinal
            || sub_args & !((1 << leaves[0].scalar) | (1 << leaves[1].scalar)) != 0
        {
            return None;
        }
        Some((
            Composite {
                id,
                path: self.path,
                shape: self.shape,
                proto: self.proto_shape,
                leaves,
                join,
                blank,
            },
            regs,
        ))
    }
}

fn apply(f: Method, a: Input, b: Input, ordinal: u8) -> Option<Input> {
    if f.pair {
        let (Input::Leaf(left), Input::Leaf(right)) = (a, b) else {
            return None;
        };
        Some(Input::Result([left, right], f))
    } else {
        let Input::Arg(record) = a else { return None };
        let (scalar, complement) = match b {
            Input::Arg(i) => (i, false),
            Input::Complement(i) => (i, true),
            _ => return None,
        };
        Some(Input::Leaf(Leaf {
            ordinal,
            record,
            scalar,
            complement,
            method: f,
        }))
    }
}

pub(super) fn operation(
    vm: &Vm,
    module: u32,
    shape: u32,
    tail: &[u8],
    pair: bool,
) -> Option<Operation> {
    let m = vm.modules.get(module as usize)?;
    let body = decode_all(tail).ok()?;
    let width = if pair { 4 } else { 3 };
    for j in 0..3 {
        let Op::GetById { atom, obj: 0, .. } = body.get(j * width)?.op else {
            return None;
        };
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let prop = vm.shapes.lookup(shape, key)?;
        if key == u32::MAX || prop.slot != j as u32 || prop.attrs != ibex_vm::shape::PROP_DEFAULT {
            return None;
        }
    }
    if pair && !matches!(body.get(1)?.op, Op::GetById { obj: 1, .. }) {
        return None;
    }
    Some(match body.get(width - 2)?.op {
        Op::Add { b, .. } if pair || b == 1 => Operation::Add,
        Op::Sub { b, .. } if pair || b == 1 => Operation::Sub,
        Op::Mul { b, .. } if pair || b == 1 => Operation::Mul,
        _ => return None,
    })
}
