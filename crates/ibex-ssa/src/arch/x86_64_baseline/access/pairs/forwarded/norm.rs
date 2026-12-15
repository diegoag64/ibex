//! @ref LLP 0032.002#2.4 — a private arithmetic result divided by its Euclidean length.
mod branch;
mod fuse;
use super::*;
use crate::hir::{HirInst, InstId};
pub(super) use fuse::step;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Methods {
    shape: u32,
    proto: u32,
    calls: [(u16, u32); 2],
    consumer: Option<(u16, u32)>,
    producer: Option<(u16, u32)>,
    pub(super) fields: Option<[Xmm; 3]>,
}

impl Methods {
    pub(super) fn guard(self, a: &mut X64Asm<'_>, miss: Label) {
        let [divide, length] = self.calls;
        if let Some(extra) = self.producer.or(self.consumer) {
            composite::guard_prototype_methods(
                a,
                self.shape,
                self.proto,
                &[divide, length, extra],
                miss,
            );
        } else {
            composite::guard_prototype_methods(a, self.shape, self.proto, &self.calls, miss);
        }
    }

    pub(super) fn count(self) -> i32 {
        if self.producer.is_some() { 3 } else { 1 }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Unit {
    branch: Option<branch::Branch>,
    pub(super) first: ValId,
    target: ValId,
    slot: Option<ObjectSlot>,
    arithmetic: arithmetic::Arithmetic,
    sqrt: [Global; 2],
    site: Site,
}

pub(super) struct Sample<'a> {
    vm: &'a Vm,
    module: u32,
    pub(super) shape: u32,
    pub(super) proto_shape: u32,
    capacity: u16,
    proto: ibex_value::HeapPtr32,
}

pub(super) struct Method {
    pub(super) slot: u16,
    pub(super) id: u32,
    pub(super) regs: u16,
    code: Vec<DecodedInst>,
}

impl Sample<'_> {
    fn field(&self, atom: u16) -> Option<u8> {
        let key = *self.vm.modules[self.module as usize]
            .mod_str_atoms
            .get(atom as usize)?;
        let prop = self.vm.shapes.lookup(self.shape, key)?;
        (key != u32::MAX && prop.attrs == ibex_vm::shape::PROP_DEFAULT && prop.slot < 3)
            .then_some(prop.slot as u8)
    }

    pub(super) fn method(&self, atom: u16, arity: u16) -> Option<Method> {
        let vm = self.vm;
        let m = vm.modules.get(self.module as usize)?;
        let key = *m.mod_str_atoms.get(atom as usize)?;
        if key == u32::MAX || vm.shapes.lookup(self.shape, key).is_some() {
            return None;
        }
        let prop = vm.shapes.lookup(self.proto_shape, key)?;
        if prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 || prop.slot >= u32::from(self.capacity)
        {
            return None;
        }
        let value = ibex_vm::object::read_own_slot(vm, self.proto, prop.slot);
        let id = forward::closure(vm, self.module, value)?.header.extra;
        let f = m.funcs.get(id as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if f.num_params != arity
            || f.flags != 0
            || f.aot_fn.is_some()
            || f.code.is_null()
            || !ordinary_frame(&meta)
            || meta.num_upvalues != 0
            || meta.code_len > 128
            || id > i32::MAX as u32 / 8
            || m.jit_fns.get(id as usize)?.is_none()
        {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let body = decode_all(bytes).ok()?;
        if !ibex_bc::decode::distinct_inline_caches(bytes, &body) {
            return None;
        }
        Some(Method {
            slot: prop.slot as u16,
            id,
            regs: f.num_regs,
            code: body,
        })
    }

    // Only the checked constructor path can intervene between the
    // divisor call and division. Track registers across every overwrite.
    fn division(&self, code: &[DecodedInst], keys: &[Option<u16>; 4]) -> Option<u16> {
        #[derive(Clone, Copy, PartialEq)]
        enum Value {
            Unknown,
            Receiver,
            Divisor,
            Path(usize),
            Field(u8),
            Ratio(u8),
            Hole,
        }
        use Value::*;
        let [load, method, body @ .., construct, ret] = code else {
            return None;
        };
        let Op::LoadThis(receiver) = load.op else {
            return None;
        };
        let Op::CallProp0 { dst, obj, atom, .. } = method.op else {
            return None;
        };
        if obj != receiver {
            return None;
        }
        let mut state = [Unknown; 256];
        state[receiver as usize] = Receiver;
        state[dst as usize] = Divisor;
        for inst in body {
            let read = |r: u8| state[r as usize];
            let (dst, v) = match inst.op {
                Op::GetGlobalById { dst, atom, .. } if keys[0] == Some(atom) => (dst, Path(1)),
                Op::GetById { dst, obj, atom, .. } => match read(obj) {
                    Receiver => (dst, Field(self.field(atom)?)),
                    Path(i) if keys.get(i) == Some(&Some(atom)) => (dst, Path(i + 1)),
                    _ => return None,
                },
                Op::LoadUndef(dst) => (dst, Hole),
                Op::Div { dst, a, b } => {
                    let (Field(i), Divisor) = (read(a), read(b)) else {
                        return None;
                    };
                    (dst, Ratio(i))
                }
                _ => return None,
            };
            state[dst as usize] = v;
        }
        let Op::Construct { dst, base, argc: 3 } = construct.op else {
            return None;
        };
        let depth = keys.iter().flatten().count();
        let window = state.get(base as usize..base as usize + 5)?;
        (ret.op == Op::Ret(dst) && window == [Path(depth), Hole, Ratio(0), Ratio(1), Ratio(2)])
            .then_some(atom)
    }

    // Prove the exact left-to-right sequence of squares and additions.
    // The global and method names need no special treatment. The live
    // function must be the native, unbound square root.
    fn length(&self, id: u32, code: &[DecodedInst]) -> Option<[Global; 2]> {
        #[derive(Clone, Copy, PartialEq)]
        enum Value {
            Unknown,
            Receiver,
            Owner,
            Root,
            Field(u8),
            Square(u8),
            Partial,
            Sum,
        }
        use Value::*;
        let [load, global, member, body @ .., call, ret] = code else {
            return None;
        };
        let Op::LoadThis(receiver) = load.op else {
            return None;
        };
        let Op::GetGlobalById {
            dst: owner,
            atom,
            ic,
        } = global.op
        else {
            return None;
        };
        let first = Global::hint(self.vm, self.module, id, ic)?;
        first.check_key(self.vm, self.module, atom)?;
        let Op::GetById {
            dst: root,
            obj,
            atom,
            ic,
        } = member.op
        else {
            return None;
        };
        if obj != owner {
            return None;
        }
        let IcHint::OwnNativeFn {
            shape_id,
            slot,
            is_overflow: false,
            builtin_id,
        } = ObjectSlot::hint(self.vm, self.module, id, ic)?
        else {
            return None;
        };
        if builtin_id != BuiltinId::MathSqrt as u32 {
            return None;
        }
        let second = Global::Inline(ObjectSlot {
            shape: shape_id,
            slot,
        });
        second.check_key(self.vm, self.module, atom)?;
        let mut state = [Unknown; 256];
        state[receiver as usize] = Receiver;
        state[owner as usize] = Owner;
        state[root as usize] = Root;
        for inst in body {
            let read = |r: u8| state[r as usize];
            let (dst, v) = match inst.op {
                Op::GetById { dst, obj, atom, .. } if read(obj) == Receiver => {
                    (dst, Field(self.field(atom)?))
                }
                Op::Mul { dst, a, b } => {
                    let Field(i) = read(a) else { return None };
                    if read(b) != Field(i) {
                        return None;
                    }
                    (dst, Square(i))
                }
                Op::Add { dst, a, b } => match (read(a), read(b)) {
                    (Square(0), Square(1)) => (dst, Partial),
                    (Partial, Square(2)) => (dst, Sum),
                    _ => return None,
                },
                _ => return None,
            };
            state[dst as usize] = v;
        }
        let Op::CallThis1 {
            dst,
            callee,
            this_r,
            a0,
        } = call.op
        else {
            return None;
        };
        (state[callee as usize] == Root
            && state[this_r as usize] == Owner
            && state[a0 as usize] == Sum
            && ret.op == Op::Ret(dst))
        .then_some([first, second])
    }
}

pub(super) fn receiver<'a>(
    vm: &'a Vm,
    module: u32,
    factory: &arithmetic::Factory,
    wrapper: Wrapper,
) -> Option<Sample<'a>> {
    let site = factory.site;
    let cl = forward::closure(vm, module, factory.ctor)?;
    let value = site
        .layout
        .props
        .sample(vm, ibex_value::Value::from_object(cl.props))?;
    let proto = value.as_ptr().filter(|_| value.is_object())?;
    if proto.is_null() {
        return None;
    }
    // SAFETY: this prototype belongs to the rooted constructor. The
    // compiler cannot invoke JS or collect while checking this chain.
    let header = unsafe { &*vm.heap.ptr_to_raw(proto).cast::<CellHeader>() };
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
        .find(|e| e.shape == wrapper.shape && e.keys == wrapper.keys && e.target == wrapper.target)?
        .final_shape;
    if shape == 0 || !vm.shapes.is_valid_id(shape) || vm.shapes.is_dict(shape) {
        return None;
    }
    Some(Sample {
        vm,
        module,
        shape,
        proto,
        proto_shape: header.extra,
        capacity: header.aux(),
    })
}

pub(super) fn sample(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    first: &HirInst,
    last: &HirInst,
) -> Option<Unit> {
    let HirOp::CallProp {
        obj, atom, args, ..
    } = &last.op
    else {
        return None;
    };
    if *obj != first.val || !args.is_empty() {
        return None;
    }
    let (target, slot, value) = match &first.op {
        HirOp::Call { callee, args, .. } if args.len() == 2 => {
            (*callee, None, predict(vm, module, h, *callee, 8)?)
        }
        HirOp::CallProp {
            obj,
            ic,
            atom,
            args,
            ..
        } if args.len() == 2 => {
            let slot = ObjectSlot::own(vm, module, h.fn_id, *ic)?;
            Global::Inline(slot).check_key(vm, module, *atom)?;
            let holder = predict(vm, module, h, *obj, 8)?;
            (*obj, Some(slot), slot.sample(vm, holder)?)
        }
        _ => return None,
    };
    if std::env::var_os("IBEX_JIT_NO_UNIT_NORM").is_some() {
        return None;
    }
    let factory = arithmetic::analyze(vm, module, value, last.val)?;
    let mut site = factory.site;
    let Kind::Forwarded(mut plan) = site.kind else {
        return None;
    };
    let Inputs::Arithmetic(arithmetic) = plan.inputs else {
        return None;
    };
    let sample = receiver(vm, module, &factory, plan.wrapper)?;
    let divide = sample.method(*atom, 0)?;
    let key = sample.division(&divide.code, &factory.keys)?;
    let length = sample.method(key, 0)?;
    let sqrt = sample.length(length.id, &length.code)?;
    if arithmetic.id > i32::MAX as u32 / 8 {
        return None;
    }
    let producer = vm.modules[module as usize]
        .funcs
        .get(arithmetic.id as usize)?
        .num_regs;
    let constructor = site.regs.checked_sub(producer)?;
    site.regs = site
        .regs
        .max(divide.regs.checked_add(constructor.max(length.regs))?);
    plan.inputs = Inputs::Unit(Methods {
        shape: sample.shape,
        proto: sample.proto_shape,
        calls: [(divide.slot, divide.id), (length.slot, length.id)],
        consumer: None,
        producer: None,
        fields: None,
    });
    site.kind = Kind::Forwarded(plan);
    Some(Unit {
        branch: branch::select(&sample, h, last.val),
        first: first.val,
        target,
        slot,
        arithmetic,
        sqrt,
        site,
    })
}

impl Unit {
    pub(super) fn constructor(self) -> ([Option<Global>; 4], Site) {
        (self.arithmetic.path, self.site)
    }

    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        first: &HirInst,
        rest: &[InstId],
    ) -> Result<Option<usize>, String> {
        let Some(next) = rest.first().map(|id| &e.hir.insts[id.0 as usize]) else {
            return Ok(None);
        };
        let HirOp::CallProp { deopt, .. } = next.op else {
            return Ok(None);
        };
        let args = match &first.op {
            HirOp::Call { args, .. } | HirOp::CallProp { args, .. } => args,
            _ => return Ok(None),
        };
        // Any use beyond the receiver and its own entry snapshot
        // requires a real object, including a later side exit.
        let v = first.val;
        let uses = e.hir.deopts[deopt as usize]
            .reg_map
            .iter()
            .filter(|&&(_, x)| x == v)
            .count();
        if next.val != self.site.result
            || e.val_term_uses[v.0 as usize] != 0
            || e.val_inst_deopt_uses[v.0 as usize] != 1 + uses as u32
            || args
                .iter()
                .chain([&self.target])
                .any(|v| matches!(e.lir.val_loc[v.0 as usize], crate::lir::Loc::RematUpval(_)))
        {
            return Ok(None);
        }
        let Kind::Forwarded(mut plan) = self.site.kind else {
            unreachable!()
        };
        let Inputs::Unit(mut methods) = plan.inputs else {
            unreachable!()
        };
        plan.wrapper.saved_prototype = (e.saved_factory == Some(self.first)).then_some(SAVED_PROTOTYPE);
        if let Some(group) = fuse::select(self, e, first, rest, methods) {
            return group.emit(self, e, first, args, plan, methods).map(Some);
        }
        let miss = e.buf.new_label();
        let done = e.buf.new_label();
        let pair = registers(e);
        let fields = pair.map(|[a, _]| a);
        self.prepare(e, args, methods, miss, fields);
        if let Some(fields) = fields {
            // @ref LLP 0032.002#2.4 — the same registers survive all the
            // publication checks and the optional direct consumer below.
            if std::env::var_os("IBEX_JIT_NO_UNIT_RESULT").is_none() {
                methods.fields = Some(fields);
            } else {
                spill_fields(&mut X64Asm::new(&mut e.buf), fields);
            }
        }
        // Authenticate the extra prototype data slot alongside the
        // normalizing methods. Only this direct success edge retains
        // the unallocated registers. The ordinary calls may clobber them.
        let branch = self
            .branch
            .zip(pair)
            .filter(|(p, _)| e.unit_resume.is_none() && p.allowed(e, self.site.result));
        if let Some((p, _)) = branch {
            methods.consumer = Some(p.method);
        }
        plan.inputs = Inputs::Unit(methods);
        let fast = branch.map(|_| e.buf.new_label()).unwrap_or(done);
        e.finish_record(self.site, plan, &[], fast, miss);
        e.emit_inst(first)?;
        e.emit_inst(next)?;
        if let Some((p, fields)) = branch {
            // The replay must skip the consumer even in the out-of-line
            // stream. Supply its explicit return in place of bind's jump
            // to the success-only label.
            X64Asm::new(&mut e.buf).jmp(done);
            if e.buf.replay_join == Some(fast) {
                e.buf.replay_join = None;
                e.buf.set_section(crate::arch::Section::Hot);
            }
            e.buf.bind(fast);
            p.emit(e, fields, done)?;
        }
        e.buf.bind(done);
        Ok(Some(1))
    }

    fn prepare(
        self,
        e: &mut X64Emitter<'_>,
        args: &[ValId],
        methods: Methods,
        miss: Label,
        fields: Option<[Xmm; 3]>,
    ) {
        self.guard_callees(e, methods, miss);
        let ctor = (e.saved_factory != Some(self.first)).then_some(self.site.layout.id);
        self.arithmetic
            .prepare_with(e, args, ctor, miss, fields, None);
        let mut a = X64Asm::new(&mut e.buf);
        if let Some(fields) = fields {
            normalize_registers(&mut a, fields);
        } else {
            normalize(&mut a);
        }
    }

    fn guard_callees(self, e: &mut X64Emitter<'_>, methods: Methods, miss: Label) {
        let mut a = X64Asm::new(&mut e.buf);
        if !a.buf.record_module_zero || self.site.module != 0 {
            a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, self.site.module as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.guard_record_calls(2, miss);
        a.mov_rm64(SCR2, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        for id in [self.arithmetic.id, methods.calls[0].1, methods.calls[1].1] {
            a.test_entry(SCR0, SCR2, id);
            a.jcc(Cc::E, miss);
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        for step in self.sqrt {
            step.load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
        }
        crate::arch::x86_64_call::guard_known_native(&mut a, BuiltinId::MathSqrt as u32, miss);
        a.cmp32_mi_sib(R_CAGE, SCR2, NF_OFF_BOUND_CAP as i32, 0);
        a.jcc(Cc::Ne, miss);
        e.load_gp(SCR0, self.target);
        if let Some(slot) = self.slot {
            let mut a = X64Asm::new(&mut e.buf);
            forward::untag_object(&mut a, miss);
            slot.guard(&mut a, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot.slot));
            object(&mut a, SCR0, miss);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
        }
    }
}

fn normalize(a: &mut X64Asm<'_>) {
    let [fp0, fp1] = a.buf.record_fp;
    // A hit requires finite, nonzero final fields. Any zero, NaN or
    // infinite intermediate would fail those checks, so zero defaults
    // cannot change a successful result. Keep the three divisions.
    let slots = [OFF_TMP_OUT - 16, OFF_TMP_OUT - 24, OFF_TMP_OUT - 32];
    a.movsd_rm(fp0, Gpr::Rbp, slots[0]);
    a.mulsd(fp0, fp0);
    for &slot in &slots[1..] {
        a.movsd_rm(fp1, Gpr::Rbp, slot);
        a.mulsd(fp1, fp1);
        a.addsd(fp0, fp1);
    }
    a.sqrtsd(fp0, fp0);
    for slot in slots {
        a.movsd_rm(fp1, Gpr::Rbp, slot);
        a.divsd(fp1, fp0);
        a.movsd_mr(Gpr::Rbp, slot, fp1);
    }
}

// @ref LLP 0032.002#2.4 — retain private numeric arguments across
// normalization only in XMM registers unused by the entire caller.
fn registers(e: &X64Emitter<'_>) -> Option<[[Xmm; 3]; 2]> {
    if std::env::var_os("IBEX_JIT_NO_UNIT_REG").is_some() {
        return None;
    }
    scratch(&e.lir.val_loc, e.buf.record_fp)
}

fn scratch(caller: &[crate::lir::Loc], reserved: [Xmm; 2]) -> Option<[[Xmm; 3]; 2]> {
    use crate::{arch::x86_64::ALLOC_FP, lir::Loc};
    let mut busy = [false; ALLOC_FP.len()];
    for &loc in caller {
        if let Loc::FpReg(r) = loc {
            busy[r as usize] = true;
        }
    }
    let mut free = ALLOC_FP
        .into_iter()
        .zip(busy)
        .filter_map(|(x, used)| (!used && !reserved.contains(&x)).then_some(x));
    Some([
        [free.next()?, free.next()?, free.next()?],
        [free.next()?, free.next()?, free.next()?],
    ])
}

fn normalize_registers(a: &mut X64Asm<'_>, fields: [Xmm; 3]) {
    let [fp0, fp1] = a.buf.record_fp;
    a.movaps_rr(fp0, fields[0]);
    a.mulsd(fp0, fp0);
    for &field in &fields[1..] {
        a.movaps_rr(fp1, field);
        a.mulsd(fp1, fp1);
        a.addsd(fp0, fp1);
    }
    a.sqrtsd(fp0, fp0);
    for field in fields {
        a.divsd(field, fp0);
    }
}

fn spill_fields(a: &mut X64Asm<'_>, fields: [Xmm; 3]) {
    for (i, field) in fields.into_iter().enumerate() {
        a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i as i32, field);
    }
}

#[test]
fn normalization_requires_six_disjoint_scratch_registers() {
    use crate::{arch::x86_64::ALLOC_FP, lir::Loc};
    let mut caller: Vec<_> = (0..ALLOC_FP.len() as u8).map(Loc::FpReg).collect();
    let free = [1, 3, 5, 7, 9, 11];
    for i in free {
        caller[i] = Loc::None;
    }
    let pair = scratch(&caller, [F_SCR0, F_SCR1]).unwrap();
    assert_eq!(pair.concat(), free.map(|i| ALLOC_FP[i]));
    caller[9] = Loc::FpReg(9);
    assert!(scratch(&caller, [F_SCR0, F_SCR1]).is_none());
}
