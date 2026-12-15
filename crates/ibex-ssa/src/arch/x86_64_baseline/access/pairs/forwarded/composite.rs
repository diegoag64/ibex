//! @ref LLP 0032.002#2.4 — compose two scalar record operations with a binary factory.
use super::*;
use chains::Operation;

#[derive(Clone, Copy, Debug)]
struct Method {
    id: u32,
    slot: u16,
    op: Operation,
    pair: bool,
}

#[derive(Clone, Copy, Debug)]
struct Leaf {
    ordinal: u8,
    record: u8,
    scalar: u8,
    complement: bool,
    method: Method,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Composite {
    id: u32,
    pub(super) path: [Option<Global>; 4],
    shape: u32,
    proto: u32,
    leaves: [Leaf; 2],
    join: Method,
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

pub(in super::super) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    callee: ValId,
    result: ValId,
) -> Option<Site> {
    let v = predict(vm, module, h, callee, 8)?;
    let id = forward::closure(vm, module, v)?.header.extra;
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
    let (ret, body) = code.split_last()?;
    let Op::Ret(out) = ret.op else { return None };
    let (sample, layout, wrapper, extra) = Sample::constructor(vm, module, id, body)?;
    let (c, regs) = sample.scan(id, body, out)?;
    Some(Site {
        result,
        module,
        layout,
        regs: f.num_regs.checked_add(regs)?.checked_add(extra)?,
        kind: Kind::Forwarded(Plan {
            wrapper,
            inputs: Inputs::Composite(c),
        }),
    })
}

// Live pointers and keys are needed only while verifying the body.
// The emitted plan keeps shape IDs and slots, never guest addresses.
struct Sample<'a> {
    vm: &'a Vm,
    module: u32,
    keys: Vec<u16>,
    path: [Option<Global>; 4],
    shape: u32,
    prototype: ibex_value::HeapPtr32,
    proto_shape: u32,
    capacity: u16,
}

impl<'a> Sample<'a> {
    fn constructor(
        vm: &'a Vm,
        module: u32,
        id: u32,
        body: &[DecodedInst],
    ) -> Option<(Self, Layout, Wrapper, u16)> {
        // Sample one own-data path. Every subsequent lookup in this wrapper
        // and in each verified factory must refer to the same module keys.
        let mut keys = Vec::new();
        let mut path = [None; 4];
        let mut owner = vm.state.global_obj;
        let mut last = None;
        let mut ctor = None;
        for (i, read) in body.iter().take(4).enumerate() {
            let (dst, atom, ic) = match read.op {
                Op::GetGlobalById { dst, atom, ic } if i == 0 => (dst, atom, ic),
                Op::GetById { dst, obj, atom, ic } if Some(obj) == last => (dst, atom, ic),
                _ => return None,
            };
            let step = Global::hint(vm, module, id, ic)?;
            let (shape, slot) = step.check_key(vm, module, atom)?;
            if owner.is_null() {
                return None;
            }
            // SAFETY: the live global roots this path during sampling.
            let header = unsafe { &*vm.heap.ptr_to_raw(owner).cast::<CellHeader>() };
            if header.kind() != Some(CellKind::Object) || header.extra != shape {
                return None;
            }
            let value = ibex_vm::object::read_own_slot(vm, owner, slot);
            keys.push(atom);
            path[i] = Some(step);
            if let Some(cl) = forward::closure(vm, module, value) {
                ctor = Some((cl, value));
                break;
            }
            owner = value.as_ptr().filter(|_| value.is_object())?;
            last = Some(dst);
        }
        let (cl, value) = ctor?;
        let (layout, wrapper, extra) = Wrapper::sample(vm, module, value, 3)?;
        let proto = layout
            .props
            .sample(vm, ibex_value::Value::from_object(cl.props))?;
        let p = proto.as_ptr().filter(|_| proto.is_object())?;
        if p.is_null() {
            return None;
        }
        // SAFETY: this prototype belongs to the rooted constructor above.
        let header = unsafe { &*vm.heap.ptr_to_raw(p).cast::<CellHeader>() };
        if header.kind() != Some(CellKind::Object)
            || header.extra == 0
            || !vm.shapes.is_valid_id(header.extra)
            || vm.shapes.is_dict(header.extra)
        {
            return None;
        }
        let shape = vm
            .state
            .forward_cache
            .entries
            .iter()
            .find(|e| {
                e.shape == wrapper.shape && e.keys == wrapper.keys && e.target == wrapper.target
            })?
            .final_shape;
        if shape == 0 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
            return None;
        }
        Some((
            Self {
                vm,
                module,
                keys,
                path,
                shape,
                prototype: p,
                proto_shape: header.extra,
                capacity: header.aux(),
            },
            layout,
            wrapper,
            extra,
        ))
    }
    fn method(&self, atom: u16) -> Option<(Method, u16)> {
        let (vm, module) = (self.vm, self.module);
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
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
            Method {
                id: target,
                slot: prop.slot as u16,
                pair,
                op: chains::operation(vm, module, self.shape, tail, pair)?,
            },
            f.num_regs,
        ))
    }
    fn scan(&self, id: u32, body: &[DecodedInst], out: u8) -> Option<(Composite, u16)> {
        let (vm, keys) = (self.vm, &self.keys);
        let m = vm.modules.get(self.module as usize)?;
        let mut regs = 0;
        let mut method = |atom| {
            let (method, n) = self.method(atom)?;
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
        if calls != 3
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

impl Composite {
    pub(super) fn prepare(
        self,
        e: &mut X64Emitter<'_>,
        args: &[ValId],
        ctor: u32,
        wrapper: Wrapper,
        miss: Label,
    ) {
        let [fp0, fp1] = e.buf.record_fp;
        let mut a = X64Asm::new(&mut e.buf);
        guard_closure(&mut a, self.id, miss);
        a.guard_record_calls(1, miss);
        a.mov_rm64(SCR2, R_VM, VM_OFF_JIT_FNS as i32);
        a.mov_rm64(SCR3, R_VM, VM_OFF_JIT_HOTNESS as i32);
        for reg in [SCR2, SCR3] {
            a.test_rr(reg, reg);
            a.jcc(Cc::E, miss);
        }
        let [left, right] = self.leaves;
        let ids = [self.id, left.method.id, right.method.id, self.join.id];
        for (i, &id) in ids.iter().enumerate() {
            if ids[..i].contains(&id) {
                continue;
            }
            a.test_entry(SCR0, SCR2, id);
            a.jcc(Cc::Ne, miss);
            a.test_hotness(SCR1, SCR3, id);
            a.jcc(Cc::Ne, miss);
        }
        // Keep both weights in private scratch. Their boxed values are
        // unchanged at the ordinary call if a later check fails.
        for (leaf, reg, slot) in [(left, SCR2, -48), (right, SCR3, -56)] {
            e.load_gp(SCR0, args[leaf.scalar as usize]);
            let mut a = X64Asm::new(&mut e.buf);
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
            if leaf.complement {
                a.movq_xmm_gpr(fp1, SCR0);
                a.mov_ri64(SCR0, 1.0f64.to_bits());
                a.movq_xmm_gpr(fp0, SCR0);
                a.subsd(fp0, fp1);
                a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT + slot, fp0);
            } else {
                a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT + slot, SCR0);
            }
            e.load_record_object(args[leaf.record as usize], miss);
            let mut a = X64Asm::new(&mut e.buf);
            ObjectSlot {
                shape: self.shape,
                slot: 2,
            }
            .guard(&mut a, miss);
            a.mov32_rr(reg, SCR0);
        }
        let mut a = X64Asm::new(&mut e.buf);
        for slot in 0..3 {
            arithmetic::number(&mut a, SCR2, slot, fp0, miss);
            arithmetic::number(&mut a, SCR3, slot, fp1, miss);
            for (method, fp, off) in [(left.method, fp0, -48), (right.method, fp1, -56)] {
                let disp = OFF_TMP_OUT + off;
                match method.op {
                    Operation::Add => a.addsd_rm(fp, Gpr::Rbp, disp),
                    Operation::Sub => a.subsd_rm(fp, Gpr::Rbp, disp),
                    Operation::Mul => a.mulsd_rm(fp, Gpr::Rbp, disp),
                }
            }
            match self.join.op {
                Operation::Add => a.addsd(fp0, fp1),
                Operation::Sub => a.subsd(fp0, fp1),
                Operation::Mul => a.mulsd(fp0, fp1),
            }
            a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i32::from(slot), fp0);
        }
        if wrapper.saved_prototype.is_some() {
            return;
        }
        if owners::lookup(&mut a, self.path, None, None, miss).is_none() {
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            for step in self.path.into_iter().flatten() {
                step.load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
            }
        }
        wrapper.raw(&mut a, ctor, None, miss);
    }

    pub(super) fn guard_methods(self, a: &mut X64Asm<'_>, miss: Label) {
        let methods = [self.leaves[0].method, self.leaves[1].method, self.join];
        guard_prototype_methods(
            a,
            self.shape,
            self.proto,
            &methods.map(|m| (m.slot, m.id)),
            miss,
        );
    }
}

pub(super) fn guard_prototype_methods(
    a: &mut X64Asm<'_>,
    shape: u32,
    proto: u32,
    methods: &[(u16, u32)],
    miss: Label,
) {
    a.cmp32_ri(Rdi, shape as i32);
    a.jcc(Cc::Ne, miss);
    // The forwarding probe returns the live prototype in the upper
    // half of SCR3. Restore the header words after the closure checks.
    a.mov_rr(Rdi, SCR3);
    a.sar_imm(Rdi, 32);
    a.mov32_rr(Rdi, Rdi);
    let last = methods.iter().map(|m| m.0).max().unwrap();
    ObjectSlot {
        shape: proto,
        slot: last,
    }
    .guard_at(a, R_CAGE, Rdi, SCR1, miss);
    for (i, m) in methods.iter().enumerate() {
        if methods[..i].iter().any(|o| o.0 == m.0) {
            continue;
        }
        a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, offset_of(m.0));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        crate::arch::x86_64_call::guard_method_closure(a, m.1, miss);
    }
    a.mov_rr(SCR3, Rdi);
    a.shl_imm(SCR3, 32);
    a.mov_ri32(Rdi, shape as i32);
}
