//! @ref LLP 0032.003#2.1 — compare selected records before a conditional call.
//! All speculative loads use packed values. No helper or safepoint separates
//! them from the stores, so guard failure can restart the ordinary entry.
use super::*;
mod affine;
mod empty;
mod preflight;
pub(super) use preflight::save_operand;
mod repeat;
mod walk;
#[derive(Clone, Copy, Default)]
pub(super) struct Checked {
    pub(super) choice: bool,
    selector: Option<i32>,
    repeat: Option<repeat::Repeat>,
    pub(super) scan: Option<ObjectSlot>,
    appended: bool,
}
use crate::arch::x86_64_method::Method;
use crate::arch::x86_64_update::can_write;
use crate::hir::Terminator;
use ibex_value::SmallValue;
pub(in super::super) use preflight::Preflight;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Select {
    first: ObjectSlot,
    limit: u16,
    compare: Option<(Global, ObjectSlot, [u16; 2])>,
    regs: u16,
}

fn selector(vm: &Vm, module: u32, id: u32, ic: u8) -> Option<Select> {
    let IcHint::ProtoJsMethod {
        recv_shape_id,
        fn_id,
        ..
    } = ObjectSlot::hint(vm, module, id, ic)?
    else {
        return None;
    };
    selection(arm(vm, module, fn_id, recv_shape_id)?)
}

fn selection(
    Arm {
        first,
        leaf,
        limit,
        regs,
    }: Arm,
) -> Option<Select> {
    let compare = match leaf {
        Leaf::Field => None,
        Leaf::Access(Read::Compare {
            global,
            rhs,
            equal,
            arms: Some(mut arms),
        }) => {
            if !equal {
                arms.swap(0, 1)
            }
            Some((global, rhs, arms))
        }
        _ => return None,
    };
    Some(Select {
        first,
        limit,
        compare,
        regs,
    })
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Input {
    Receiver,
    First,
    Second,
}

impl Input {
    fn reg(self) -> Gpr {
        match self {
            Self::Receiver => Rdi,
            Self::First => R8,
            Self::Second => R9,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Field {
    base: Input,
    field: ObjectSlot,
}

// @ref LLP 0032.003#2.1 — reuse both checked records in a conditional copy.
#[derive(Clone, Copy, Debug)]
struct TailCopy {
    coefficients: Option<[u16; 2]>,
    from: u16,
    to: u16,
    regs: u16,
}

impl TailCopy {
    fn ticks(self) -> i32 {
        // The arithmetic callback accesses the receiver fields directly.
        if self.coefficients.is_some() { 1 } else { 3 }
    }
}

// The writes must leave the receiver and all selector inputs unchanged.
fn stable(selectors: [Select; 2], result: Field) -> bool {
    let target = result.field.shape;
    result.base == Input::Second
        && target != selectors[0].first.shape
        && !selectors.iter().any(|s| {
            s.compare.is_some_and(|(g, rhs, _)| {
                let global = match g {
                    Global::Inline(field) => field.shape,
                    Global::Overflow { shape, .. } => shape,
                };
                target == global || target == rhs.shape
            })
        })
}

fn tail_copy(vm: &Vm, module: u32, id: u32, ic: u8, plan: &Stores) -> Option<TailCopy> {
    let selectors = plan.selectors;
    let guards = plan.guards;
    let shape = selectors[0].first.shape;
    let (result, flag) = (plan.result, plan.copy);
    if !updates_enabled() || !stable(selectors, result) {
        return None;
    }
    let method = method_for_shape(vm, module, id, ic, shape)?;
    if !plan.extra.is_empty()
        && let Some(tail) = affine::select(vm, module, method, plan)
    {
        return Some(tail);
    }
    let (frame, body) = transfer::body(vm, module, method)?;
    let [load, left, right, get, put, ret] = body.as_slice() else {
        return None;
    };
    let Op::LoadThis(this) = load.op else {
        return None;
    };
    let check = |op, expected| match op {
        Op::CallProp0 { obj, dst, ic, .. }
            if obj == this && selector(vm, module, method, ic) == Some(expected) =>
        {
            Some(dst)
        }
        _ => None,
    };
    let dest = check(left.op, selectors[1])?;
    let src = check(right.op, selectors[0])?;
    let Op::GetById {
        obj, dst, ic: read, ..
    } = get.op
    else {
        return None;
    };
    let Op::PutById {
        obj: receiver,
        val,
        ic: store,
        ..
    } = put.op
    else {
        return None;
    };
    if [this, src, dst].contains(&dest)
        || obj != src
        || receiver != dest
        || val != dst
        || ret.op != Op::RetUndef
    {
        return None;
    }
    let from = ObjectSlot::own(vm, module, method, read)?;
    let to = ObjectSlot::own(vm, module, method, store)?;
    for (base, field) in [(Input::First, from), (Input::Second, to)] {
        let checked = guards[base as usize]?;
        if checked.shape != field.shape || checked.slot < field.slot {
            return None;
        }
    }
    if from == result.field || from == flag.field {
        return None;
    }
    Some(TailCopy {
        coefficients: None,
        from: from.slot,
        to: to.slot,
        regs: frame.checked_add(selectors[0].regs.max(selectors[1].regs))?,
    })
}

#[derive(Clone, Debug)]
struct Stores {
    selectors: [Select; 2],
    guards: [Option<ObjectSlot>; 3],
    tail_copy: Option<TailCopy>,
    epoch: u32,
    owner: Global,
    method: Global,
    choice: Choice,
    args: [Field; 2],
    result: Field,
    // A boolean copy may short-circuit across additional nested reads.
    flag: Field,
    extra: Vec<(Field, ObjectSlot)>,
    copy: Field,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    stores: Stores,
    call: usize,
    exit: usize,
    receiver: ValId,
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    body: &[DecodedInst],
    choice: Choice,
) -> Option<Box<Plan>> {
    if std::env::var_os("IBEX_JIT_NO_SELECTED_STORES").is_some()
        || module != vm.state.cur_module_id
        || h.entry_bc_pc != 0
        || h.has_exc_handlers
    {
        return None;
    }
    let [.., tail, end] = body else { return None };
    let (call, exit, receiver) = continuation(h, tail.pc, end.pc)?;
    let stores = parse(vm, module, h.fn_id, body, choice)?;
    Some(Box::new(Plan {
        stores,
        call,
        exit,
        receiver,
    }))
}

#[derive(Clone, Debug)]
pub(super) struct Update {
    stores: Stores,
    pub(super) regs: u16,
}

pub(super) fn updates_enabled() -> bool {
    std::env::var_os("IBEX_JIT_NO_RECORD_UPDATE").is_none()
        && std::env::var_os("IBEX_JIT_NO_SELECTED_STORES").is_none()
}

// @ref LLP 0032.003#2.1 — inline a complete update at an existing loop site.
pub(super) fn update(vm: &Vm, module: u32, id: u32, shape: u32) -> Option<Update> {
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    let f = m.funcs.get(id as usize)?;
    if meta.exc_count != 0
        || meta.num_upvalues != 0
        || meta.code_len > 128
        || f.aot_fn.is_some()
        || f.code.is_null()
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    let choice = super::super::candidate(vm, module, bytes, &body)?;
    let stores = parse(vm, module, id, &body, choice)?;
    let regs = meta.num_regs.checked_add(stores.slots())?;
    (shape == stores.selectors[0].first.shape).then_some(Update { stores, regs })
}

fn parse(vm: &Vm, module: u32, id: u32, body: &[DecodedInst], choice: Choice) -> Option<Stores> {
    let m = vm.modules.get(module as usize)?;
    let meta = m.view().function_meta(id)?;
    if meta.flags != 0 || meta.num_params != 0 || meta.num_regs > 32 {
        return None;
    }
    let [ops @ .., put, read, branch, tail, end] = body else {
        return None;
    };
    // Track provenance through register moves and argument evaluation.
    // Account for every lookup, including dead reads that could be getters.
    #[derive(Clone, Copy)]
    enum Value {
        Unknown,
        Base(Input),
        GlobalRef(u8),
        Method(u8, u8),
        Argument(u8, Field),
    }
    use Value::*;
    let mut registers = [Unknown; 32];
    let mut inputs = vec![];
    let (mut n_globals, mut n_members, mut n_args) = (0, 0, 0);
    let mut it = ops.iter();
    let (a, b, gi, fi, dst) = loop {
        let d = it.next()?;
        let (dst, value) = match d.op {
            Op::LoadThis(dst) => (dst, Base(Input::Receiver)),
            Op::Mov { dst, src } => (dst, registers[src as usize]),
            Op::CallProp0 { obj, dst, ic, .. }
                if matches!(registers[obj as usize], Base(Input::Receiver)) =>
            {
                let base = *[Input::First, Input::Second].get(inputs.len())?;
                inputs.push(selector(vm, module, id, ic)?);
                (dst, Base(base))
            }
            Op::GetGlobalById { dst, ic, .. } => {
                n_globals += 1;
                (dst, GlobalRef(ic))
            }
            Op::GetById { obj, dst, ic, .. } => match registers[obj as usize] {
                Base(base) => {
                    n_args += 1;
                    let field = ObjectSlot::own(vm, module, id, ic)?;
                    (dst, Argument(n_args, Field { base, field }))
                }
                GlobalRef(g) => {
                    n_members += 1;
                    (dst, Method(g, ic))
                }
                _ => return None,
            },
            Op::CallThis2 {
                dst,
                callee,
                this_r,
                a0,
                a1,
            } => {
                let [Method(gi, fi), GlobalRef(g), Argument(x, a), Argument(y, b)] =
                    [callee, this_r, a0, a1].map(|r| registers[r as usize])
                else {
                    return None;
                };
                if x == y
                    || (n_globals, n_members, n_args) != (1, 1, 2)
                    || g != gi
                    || (d.pc + d.len) as u32 != choice.post
                {
                    return None;
                }
                break (a, b, gi, fi, dst);
            }
            _ => return None,
        };
        registers[dst as usize] = value;
    };
    let mut bases = registers.map(|r| if let Base(v) = r { Some(v) } else { None });
    let selectors: [Select; 2] = inputs.try_into().ok()?;
    let shape = selectors[0].first.shape;
    if selectors[1].first.shape != shape {
        return None;
    }
    let field = |obj: u8, ic: u8, bases: &[Option<Input>; 32]| {
        Some(Field {
            base: bases[obj as usize]?,
            field: ObjectSlot::own(vm, module, id, ic)?,
        })
    };
    bases[dst as usize] = None;
    let Op::PutById { obj, val, ic, .. } = it.next()?.op else {
        return None;
    };
    if val != dst {
        return None;
    }
    let result = field(obj, ic, &bases)?;
    if !can_write(vm, result.field.shape) || result.base == Input::Receiver {
        return None;
    }
    let mid = it.as_slice();
    let Op::PutById {
        obj: target,
        val: cond,
        ic: ci,
        ..
    } = put.op
    else {
        return None;
    };
    let mut mid = mid;
    if let Some((d, rest)) = mid.split_first()
        && let Op::Mov { dst, src } = d.op
    {
        bases[dst as usize] = bases[src as usize];
        mid = rest;
    }
    let (d, mut rest) = mid.split_first()?;
    let read_field = |d: &DecodedInst| match d.op {
        Op::GetById { obj, dst, ic, .. } => Some((obj, dst, ic)),
        _ => None,
    };
    let (obj, dst, ic) = read_field(d)?;
    if cond != dst {
        return None;
    }
    let flag = field(obj, ic, &bases)?;
    bases[dst as usize] = None;
    let mut extra = Vec::new();
    while let [test, base, prop, left @ ..] = rest {
        let (obj, tmp, ic) = read_field(base)?;
        let (receiver, out, pi) = read_field(prop)?;
        let next = left.first().unwrap_or(put).pc;
        // A false value either reaches the next test of the same register
        // or the store directly after predicate threading.
        if !matches!(test.op, Op::JFalse { cond: r, target }
            if r == cond && (target == next || target == put.pc))
            || (receiver, out) != (tmp, cond)
        {
            return None;
        }
        extra.push((
            field(obj, ic, &bases)?,
            ObjectSlot::own(vm, module, id, pi)?,
        ));
        bases[tmp as usize] = None;
        rest = left;
    }
    if !rest.is_empty() {
        return None;
    }
    let copy = field(target, ci, &bases)?;
    let (obj, dst, ic) = read_field(read)?;
    let reread = field(obj, ic, &bases)?;
    if copy.base != result.base
        || copy.field.shape != result.field.shape
        || copy.base != reread.base
        || copy.field.shape != reread.field.shape
        || copy.field.slot != reread.field.slot
    {
        return None;
    }
    bases[dst as usize] = None;
    // The staged first store must not be visible to a later input load,
    // even if two distinct register values denote the same object.
    let conflict = |s: ObjectSlot| s.shape == result.field.shape && s.slot == result.field.slot;
    if conflict(flag.field) || extra.iter().any(|(b, s)| conflict(b.field) || conflict(*s)) {
        return None;
    }
    let Op::CallProp0 { obj, ic, .. } = tail.op else {
        return None;
    };
    if bases[obj as usize] != Some(Input::Receiver)
        || branch.op
            != (Op::JFalse {
                cond: dst,
                target: end.pc,
            })
        || end.op != Op::RetUndef
    {
        return None;
    }
    let args = [a, b];
    // Merge capacity checks only when the base and shape agree. Looking at
    // the base here does not follow a short-circuited reference.
    let mut guards: [Option<ObjectSlot>; 3] = [None; 3];
    for f in args
        .into_iter()
        .chain([flag, result, copy])
        .chain(extra.iter().map(|(f, _)| *f))
    {
        let guard = guards[f.base as usize].get_or_insert(f.field);
        if f.field.shape != guard.shape {
            return None;
        }
        guard.slot = guard.slot.max(f.field.slot);
    }
    let me = guards[Input::Receiver as usize].get_or_insert(selectors[0].first);
    if me.shape != shape {
        return None;
    }
    me.slot = me.slot.max(selectors[0].limit).max(selectors[1].limit);
    let mut plan = Stores {
        selectors,
        tail_copy: None,
        epoch: vm.shapes.proto_mutation_epoch,
        owner: Global::hint(vm, module, id, gi)?,
        method: Global::hint(vm, module, id, fi)?,
        choice,
        args,
        guards,
        result,
        flag,
        extra,
        copy,
    };
    plan.tail_copy = tail_copy(vm, module, id, ic, &plan);
    Some(plan)
}

// Both successors use the existing code. In particular a throwing or
// suspended callback sees the two committed fields and the original frame.
fn continuation(h: &HirFunction, tail_pc: usize, end_pc: usize) -> Option<(usize, usize, ValId)> {
    let block = |pc: usize| {
        h.blocks
            .iter()
            .position(|b| b.bc_pc == pc as u32 && b.params.is_empty())
    };
    let call = block(tail_pc)?;
    let exit = block(end_pc)?;
    let mut live = h.blocks[call]
        .insts
        .iter()
        .map(|i| &h.insts[i.0 as usize])
        .filter(|i| !i.dead);
    let HirOp::CallProp {
        obj: receiver,
        bc_pc,
        deopt,
        ..
    } = live.next()?.op
    else {
        return None;
    };
    if live.next().is_some()
        || !matches!(h.inst(receiver).op, HirOp::LoadThis)
        || bc_pc != tail_pc as u32
        || h.deopts[deopt as usize]
            .reg_map
            .iter()
            .any(|(_, v)| *v != receiver)
        || !matches!(&h.blocks[call].term,Terminator::Jump{target,args,is_backedge:false} if target.0 as usize==exit && args.is_empty())
        || !matches!(&h.blocks[exit].term,Terminator::Return(v) if matches!(h.inst(*v).op,HirOp::ConstTagged(VAL_ETAG_UNDEFINED)))
    {
        return None;
    }
    Some((call, exit, receiver))
}

impl Stores {
    fn slots(&self) -> u16 {
        let p = self.choice;
        let [l, r] = self.selectors;
        (p.frame + p.slots)
            .max(l.regs)
            .max(r.regs)
            .max(self.tail_copy.map_or(0, |c| c.regs))
    }

    fn emit(
        &self,
        a: &mut X64Asm<'_>,
        miss: Label,
        in_caller: bool,
        test: Option<Test>,
        checked: Checked,
    ) {
        let p = self.choice;
        let [l, r] = self.selectors;
        // @ref LLP 0032.003#2.1 — the unequal edge reserves up to nine
        // ticks. Its two outer calls can be charged with this update.
        let ticks = 4 + self.tail_copy.map_or(0, TailCopy::ticks);
        let prechecked = test.is_some_and(|t| t.prechecked);
        if !prechecked && checked.scan.is_none() {
            a.cmp32_mi(
                R_VM,
                VM_OFF_FUEL_BUDGET_LEFT as i32,
                ticks + i32::from(in_caller),
            );
            a.jcc(Cc::Be, miss);
        }
        if !in_caller {
            a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
            guard_frames(a, miss, 2, i32::from(self.slots()), SCR2);
            a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, self.epoch as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
            forward::untag_object(a, miss);
            a.mov32_rr(Rdi, SCR0);
        }
        let mut early_owner = false;
        if checked.appended {
            // @ref LLP 0032.002#2.1 — the primary assignment and its
            // setter supply exactly this input and the nursery output.
            a.mov_rm32(R8, Gpr::Rbp, pairs::direct::INPUT);
            a.mov_rm32(
                R9,
                crate::arch::x86_64::R_ROOTS,
                test.unwrap().predicted.unwrap(),
            );
        } else {
            if checked.scan.is_none() {
                self.guards[Input::Receiver as usize]
                    .unwrap()
                    .guard(a, miss);
            }
            let common = matches!((l.compare,r.compare),(Some((g,x,_)),Some((h,y,_))) if g==h && x==y && l.first==r.first);
            let share = std::env::var_os("IBEX_JIT_NO_SHARED_OWNER").is_none();
            let reuse = test.and_then(|t| t.reuse(a));
            for (s, out) in [(l, R8), (r, R9)] {
                if let Some((global, rhs, arms)) = s.compare {
                    // Both cmovs consume the same flags when the complete
                    // guarded inputs coincide. Loads leave those flags intact.
                    if out != R9 || !common {
                        if checked.scan.is_some() {
                            // Only the scan reaches here with SCR1 holding the
                            // tagged predicate word. No call separates the tests.
                            a.mov32_rr(SCR3, SCR1);
                        } else {
                            a.mov_rm32_sib(SCR3, R_CAGE, Rdi, 1, offset_of(s.first.slot));
                            tagged_int(a, SCR3, miss);
                        }
                        if let Some(slot) = checked.selector {
                            a.cmp_rm32(SCR3, Gpr::Rbp, slot);
                        } else {
                            if !checked.choice
                                && reuse.is_none()
                                && share
                                && out == R8
                                && self.owner.load_pair(a, global, miss)
                            {
                                #[cfg(test)]
                                if matches!(global, Global::Overflow { .. }) {
                                    EMITTED_OVERFLOW_PAIR.set(true);
                                }
                                early_owner = true;
                            } else {
                                global.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
                            }
                            rhs.guard(a, miss);
                            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(rhs.slot));
                            tagged_int(a, SCR0, miss);
                            a.cmp32_rr(SCR3, SCR0);
                        }
                    }
                    if self.tail_copy.is_some_and(|c| c.coefficients.is_some()) {
                        if out == R8 {
                            a.jcc(Cc::Ne, miss);
                        }
                        a.mov_rm32_sib(out, R_CAGE, Rdi, 1, offset_of(arms[0]));
                        continue;
                    }
                    a.mov_rm32_sib(SCR1, R_CAGE, Rdi, 1, offset_of(arms[0]));
                    a.mov_rm32_sib(out, R_CAGE, Rdi, 1, offset_of(arms[1]));
                    a.cmov32(Cc::E, out, SCR1);
                } else {
                    a.mov_rm32_sib(out, R_CAGE, Rdi, 1, offset_of(s.first.slot));
                }
            }
            if let Some(ready) = reuse {
                a.buf.bind(ready);
            }
            for base in [Input::First, Input::Second] {
                object(a, base.reg(), miss);
                if let Some(slot) = self.guards[base as usize] {
                    slot.guard_at(a, R_CAGE, base.reg(), SCR1, miss);
                }
            }
        }
        if let Some(test) = test {
            test.emit(a, R9, miss);
        }
        let publish = checked.prepare(a, self, miss, early_owner, test);
        for ((arg, slot), (tmp, num)) in self
            .args
            .into_iter()
            .zip([p.lhs, p.rhs])
            .zip([(R10, SCR2), (Rcx, SCR3)])
        {
            a.mov_rm32_sib(tmp, R_CAGE, arg.base.reg(), 1, offset_of(arg.field.slot));
            object(a, tmp, miss);
            slot.guard_at(a, R_CAGE, tmp, SCR1, miss);
            a.mov_rm32_sib(num, R_CAGE, tmp, 1, offset_of(slot.slot));
            tagged_int(a, num, miss);
        }
        a.cmp32_rr(SCR2, SCR3);
        a.cmov32(p.cc, Rcx, R10);
        let dest = self.result.base.reg();
        // A selected heap reference needs the regular write barrier on
        // old-to-young edges. Keep that case on the ordinary path.
        if !checked.appended || dest != R9 {
            a.mov_rm32_sib(SCR1, R_CAGE, dest, 1, 0);
            a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
            a.jcc(Cc::Ne, miss);
            let safe = a.buf.new_label();
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
            for (reg, fail) in [(dest, safe), (Rcx, miss)] {
                a.mov32_rr(SCR0, reg);
                a.sub32_rr(SCR0, SCR1);
                a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_SIZE as i32);
                a.cmp32_rr(SCR0, SCR2);
                a.jcc(Cc::B, fail);
            }
            a.buf.bind(safe);
        }
        let ready = a.buf.new_label();

        a.mov_rm32_sib(
            SCR3,
            R_CAGE,
            self.flag.base.reg(),
            1,
            offset_of(self.flag.field.slot),
        );
        for (base, slot) in &self.extra {
            a.cmp32_ri(SCR3, SmallValue::FALSE.0 as i32);
            a.jcc(Cc::E, ready);
            a.cmp32_ri(SCR3, SmallValue::TRUE.0 as i32);
            a.jcc(Cc::Ne, miss);

            a.mov_rm32_sib(SCR0, R_CAGE, base.base.reg(), 1, offset_of(base.field.slot));
            object(a, SCR0, miss);
            slot.guard(a, miss);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(slot.slot));
        }
        a.cmp32_ri(SCR3, SmallValue::FALSE.0 as i32);
        if in_caller && self.tail_copy.is_none() {
            // There is no partial continuation for an unknown callback here.
            a.jcc(Cc::Ne, miss);
        } else {
            a.jcc(Cc::E, ready);
            a.cmp32_ri(SCR3, SmallValue::TRUE.0 as i32);
            a.jcc(Cc::Ne, miss);
            if let Some(copy) = self.tail_copy {
                // A packed integer needs neither allocation nor a barrier.
                a.mov_rm32_sib(SCR2, R_CAGE, R8, 1, offset_of(copy.from));
                tagged_int(a, SCR2, miss);
                if let Some(coefficients) = copy.coefficients {
                    affine::emit(a, miss, coefficients, copy.from);
                }
            }
        }
        a.buf.bind(ready);
        if let Some((row, done)) = publish {
            row.remember(a);
            a.buf.bind(done);
        }
        // The entire prefix can now commit. Charge both selectors, the
        // saved choice method and its comparator before the continuation.
        a.mov_mr32_sib(R_CAGE, dest, 1, offset_of(self.result.field.slot), Rcx);
        a.mov_mr32_sib(R_CAGE, dest, 1, offset_of(self.copy.field.slot), SCR3);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, if prechecked { 6 } else { 4 });
        if let Some(copy) = self.tail_copy {
            let skip = a.buf.new_label();
            a.cmp32_ri(SCR3, SmallValue::TRUE.0 as i32);
            a.jcc(Cc::Ne, skip);
            a.mov_mr32_sib(R_CAGE, R9, 1, offset_of(copy.to), SCR2);
            a.sub_ri32(SCR0, copy.ticks());
            a.buf.bind(skip);
        }
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_selected_stores(&mut self) {
        let Some(p) = self.lir.selected_stores.as_deref() else {
            return;
        };
        if self.lir.block_live_in[p.call]
            .iter()
            .any(|&v| v != p.receiver)
            || !self.lir.block_live_in[p.exit].is_empty()
        {
            return;
        }
        let miss = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        p.stores.emit(&mut a, miss, false, None, Checked::default());
        if p.stores.tail_copy.is_some() {
            a.jmp(self.bb_labels[p.exit]);
            a.buf.bind(miss);
            return;
        }
        a.cmp32_ri(SCR3, SmallValue::TRUE.0 as i32);
        a.jcc(Cc::Ne, self.bb_labels[p.exit]);
        a.mov_rm64(SCR0, R_FP, FP_OFF_THIS_VAL as i32);
        self.store_gp(p.receiver, SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(self.bb_labels[p.call]);
        a.buf.bind(miss);
    }
}

#[test]
fn selected_stores_recheck_operands_and_preserve_tail_replay() {
    let source = r#"
      function Score(v) {this.v=v}
      Score.better=function(a,b){return a.v>b.v};
      Score.pick=function(a,b){return this.better(a,b)?a:b};
      var modes={active:1,fail:false}, calls=0;
      function Pair(a,b){this.a=a;this.b=b;this.score=new Score(3);this.mode=1;this.test={ok:true}}
      Pair.prototype.source=function(){return this.mode==modes.active?this.a:this.b};
      Pair.prototype.target=function(){return this.mode==modes.active?this.b:this.a};
      Pair.prototype.report=function(){++calls; if(modes.fail) throw 17;};
      Pair.prototype.refresh=function refresh(){
          var from=this.source(), to=this.target();
          to.score=Score.pick(this.score,from.score);
          to.ok=from.ok && this.test.ok;
          if(to.ok)this.report();
      };
      var a={score:new Score(1),ok:true}, b={score:new Score(2),ok:true};
      var pair=new Pair(a,b);
      for(var i=0;i<32;++i){pair.mode=i&1;pair.refresh()}
      a.score=new Score(6); pair.refresh();
      print(calls,b.score===a.score,b.ok);
      CHANGE
      try {pair.refresh()} catch (e){print("throw",e)}
      print(calls,b.score.v,b.ok);
    "#;
    for change in [
        // Keep the receiver shapes and prototype intact. The original
        // callback throws after both stores have become observable.
        "a.score=new Score(11); b.ok=false; modes.fail=true",
        "Object.defineProperty(pair.test,'ok',{get(){print(b.score===a.score);return false}})",
        "Object.defineProperty(pair,'report',{get(){print(b.score.v,b.ok);throw 8}})",
        "Object.defineProperty(b,'ok',{set(x){print(b.score.v,x);throw 9},get(){return 0}})",
        "Score.better=function(){print('changed');return true}",
        "Pair.prototype.source=function(){print('other');return this.b}",
        "a.ok=false; Object.defineProperty(pair.test,'ok',{get(){throw 1}})",
        "pair.b=a; a.ok=7",
        "Object.freeze(b); pair.score=new Score(11)",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "refresh",
            "IBEX_JIT_NO_SELECTED_STORES",
        );
    }
}

#[cfg(test)]
impl Plan {
    pub(super) fn has_tail_copy(&self) -> bool {
        self.stores.tail_copy.is_some()
    }
}

#[cfg(test)]
pub(super) fn assert_inline_copy(hir: &HirFunction, lir: &crate::lir::LirFunction) {
    assert!(lir.loop_methods.iter().any(
        |s| s.updates.iter().any(|u| u.stores.tail_copy.is_some())
            && lir.caller_mask(s.result).0 == 0
            && matches!(hir.inst(s.result).op, HirOp::CallProp {obj, ..}
                if matches!(lir.val_loc[obj.0 as usize], crate::lir::Loc::RootSlot(_)))
    ));
}

#[test]
fn conditional_copy_reuses_records_only_while_selectors_stay_valid() {
    let source = r#"
          function Score(v) {this.v=v}
          Score.better=function(a,b){return a.v>b.v};
          Score.pick=function(a,b){return this.better(a,b)?a:b};
          var modes={active:1};
          function Pair(a,b){this.a=a;this.b=b;this.score=new Score(3);this.mode=1}
          Pair.prototype.source=function(){return this.mode==modes.active?this.a:this.b};
          Pair.prototype.target=function(){return this.mode==modes.active?this.b:this.a};
          Pair.prototype.copy=function(){this.target().value=this.source().value};
          Pair.prototype.refresh=function(){
              var from=this.source(), to=this.target();
              to.score=Score.pick(this.score,from.score);
              to.ok=from.ok;
              if(to.ok)this.copy();
          };
          function Queue(){this.items=[]}
          Queue.prototype.size=function(){return this.items.length};
          Queue.prototype.take=function(){return this.items.pop()};
          function Other(item){this.item=item}
          Other.prototype.refresh=Other.prototype.target=function(){return this.item};
          function inspect(){}
          function drainPair(q) {
            inspect();
            while(q.size()>0) {
              var x=q.take();
              if (x.target().value==0) return inspect(x);
              x.refresh();
              inspect(x.target());
            }
            inspect();
          }
          function Item(n){this.value=n;this.score=new Score(n);this.ok=true}
          var a=new Item(11), b=new Item(2), pair=new Pair(a,b), q=new Queue(), other=new Other(a);
          for(var i=0;i<20;++i){pair.mode=i&1; q.items.push(pair,other); drainPair(q)}
          a.value=17; b.value=3; a.score=new Score(20);
          CHANGE
          q.items.push(other,pair);
          try {drainPair(q)} catch (e){print("throw",e)}
          print(q.size(),a.value,b.value,a.ok,b.ok,a.score.v,b.score.v);
    "#;
    for change in [
        "",
        "a.ok=false",
        "modes.active=0",
        "a.value=-0.5",
        "a.value={v:2}",
        "pair.b=a",
        "Object.freeze(b)",
        "Pair.prototype.copy=function(){print('copy',this.b.score.v);throw 8}",
        "Pair.prototype.target=function(){print('changed');return this.a}",
        "Object.defineProperty(a,'value',{get(){print(b.score.v,b.ok);return 13}})",
        "Object.defineProperty(b,'value',{set(v){print(b.score.v,b.ok,v);throw 7},get(){return 2}})",
    ] {
        let src = source.replace("CHANGE", change);
        super::tests::check_source(&src, "drainPair", "IBEX_JIT_NO_RECORD_UPDATE");
        // A named function expression captures its own name. This keeps
        // it out of the loop and exercises the ordinary method entry.
        let named = src.replace("refresh=function(){", "refresh=function refresh(){");
        super::tests::check_source(&named, "refresh", "IBEX_JIT_NO_RECORD_UPDATE");
    }
}

// @ref LLP 0032.003#2.1 — reuse the destination after an update when
// the following selector reads precisely the same fields.
#[derive(Clone, Copy)]
pub(super) struct Follow {
    pub(super) slots: i32,
    owner: u16,
    receiver: ValId,
    method: Method,
    target: Label,
}

impl Site {
    // All specialized arms must check the same output layout, and
    // the selector must denote that output on each receiver shape.
    fn prove_destination(&self, select: &Site, field: ObjectSlot) -> Option<()> {
        if self.write.is_some()
            || self.argument.is_some()
            || select.argument.is_some()
            || select.write.is_some()
            || !select.updates.is_empty()
        {
            return None;
        }
        let matching = |first| select.arms.iter().find(|a| a.first == first).copied();
        let limit = field.slot;
        for arm in &self.arms {
            let Leaf::Transfer(plan) = arm.leaf else {
                return None;
            };
            if !matches!(matching(arm.first)?.leaf, Leaf::Field)
                || plan.target.shape != field.shape
                || plan.target.slot < limit
            {
                return None;
            }
        }
        for u in &self.updates {
            let s = &u.stores;
            let expected = s.selectors[1];
            let checked = s.guards[Input::Second as usize]?;
            if !stable(s.selectors, s.result)
                || selection(matching(expected.first)?)? != expected
                || checked.shape != field.shape
                || checked.slot < limit
            {
                return None;
            }
        }
        Some(())
    }
}

impl X64Emitter<'_> {
    pub(super) fn after_update(&self, site: &Site, obj: ValId) -> Option<Follow> {
        // Publishing the undefined result must not overwrite the retained destination.
        if matches!(self.lir.val_loc[site.result.0 as usize], crate::lir::Loc::GpReg(r)
            if crate::arch::x86_64::ALLOC_GP[r as usize] == R9)
            || site.argument.is_some()
            || std::env::var_os("IBEX_JIT_NO_UPDATE_FILTER").is_some()
        {
            return None;
        }
        let block = self
            .hir
            .blocks
            .iter()
            .find(|b| b.insts.contains(&self.hir.inst(site.result).id))?;
        let Terminator::Jump {
            target,
            ref args,
            is_backedge: false,
        } = block.term
        else {
            return None;
        };
        let ti = target.0 as usize;
        let mut it = block
            .insts
            .iter()
            .rev()
            .map(|i| &self.hir.insts[i.0 as usize])
            .filter(|i| !i.dead);
        let call = it.next()?;
        let select = it.next()?;
        let lookup = it.next()?;
        if it.next()?.val != site.result
            || !args.is_empty()
            || !self.hir.blocks[ti].params.is_empty()
            || self.lir.block_live_in[ti]
                .iter()
                .any(|v| [lookup.val, select.val, call.val].contains(v))
        {
            return None;
        }
        let HirOp::Call {
            callee,
            this_val,
            args,
            ..
        } = &call.op
        else {
            return None;
        };
        if *callee != lookup.val
            || args.len() != 2
            || args[0] != select.val
            || !matches!(lookup.op, HirOp::GetById {obj: owner, ..} if owner == *this_val)
            || !matches!(&select.op, HirOp::CallProp {obj: base, args, ..} if *base == obj && args.is_empty())
        {
            return None;
        }
        let crate::lir::Loc::RootSlot(owner) = self.lir.val_loc[this_val.0 as usize] else {
            return None;
        };
        let method = *self.lir.methods.iter().find(|m| {
            m.result == call.val && m.excluded.is_some() && m.shape != 0 && m.epoch == site.epoch
        })?;
        let filter = method.excluded?;
        let select = self
            .lir
            .loop_methods
            .iter()
            .find(|s| s.result == select.val && s.epoch == site.epoch)?;
        let mut field = filter.list;
        field.slot = field.slot.max(filter.omitted.slot);
        site.prove_destination(select, field)?;
        Some(Follow {
            slots: filter
                .slots
                .max(i32::from(select.arms.iter().map(|a| a.regs).max()?)),
            method,
            owner,
            receiver: *this_val,
            target: self.bb_labels[ti],
        })
    }
}

impl Follow {
    pub(super) fn emit(self, a: &mut X64Asm<'_>, miss: Label, empty: Option<Label>) {
        #[cfg(test)]
        {
            EMITTED_FILTER.set(true);
            if empty.is_some() {
                EMITTED_EMPTY.set(true);
            }
        }
        // The update is committed. A miss or a nonempty filter continues
        // at the saved lookup, before charging either subsequent call.
        if empty.is_none() {
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 10);
            a.jcc(Cc::Be, miss);
            a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, self.method.module as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm64(
            SCR0,
            crate::arch::x86_64::R_ROOTS,
            i32::from(self.owner) * 8,
        );
        self.method.guard(a, miss, false);
        a.mov32_rr(SCR0, R9);
        let done = a.buf.new_label();
        self.method
            .excluded
            .unwrap()
            .test(a, miss, done, miss, None, None);
        a.buf.bind(done);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub32_rr(SCR0, SCR2);
        // Charge the selector and, on the private queue path, the five
        // ticks through the first pop and the final unsuccessful size test.
        a.sub_ri32(SCR0, if empty.is_some() { 7 } else { 1 });
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.jmp(empty.unwrap_or(self.target));
    }
}

// @ref LLP 0032.003#2.1 — test a field on the selected object before
// an update. A failed comparison retries the original selector call.
#[derive(Clone, Copy)]
pub(super) struct Test {
    joined: bool,
    parent: bool,
    repeated: bool,
    pub(super) prechecked: bool,
    offset: i32,
    value: Xmm,
    predicted: Option<i32>,
}

pub(in super::super) struct Early<'a> {
    selector: ValId,
    update: &'a Site,
    follow: Option<Follow>,
    test: Test,
    obj: ValId,
    pub(in super::super) slots: i32,
    empty: Option<Label>,
    pub(in super::super) compare: ValId,
}

impl<'a> X64Emitter<'a> {
    pub(super) fn try_early_update(&mut self, site: &Site, obj: ValId) {
        if let Some(plan) = self.early_plan(site, obj) {
            self.emit_early_update(plan);
        }
    }

    fn early_plan(&self, site: &Site, obj: ValId) -> Option<Early<'a>> {
        if !self.lir.record_chains.is_empty()
            || !self.lir.loop_methods.iter().any(|s| !s.updates.is_empty())
            || site.argument.is_some()
            || site.write.is_some()
            || !site.updates.is_empty()
            || self.lir.caller_mask(site.result).0 != 0
            || !matches!(
                self.lir.val_loc[obj.0 as usize],
                crate::lir::Loc::RootSlot(_)
            )
            || std::env::var_os("IBEX_JIT_NO_UPDATE_FILTER").is_some()
        {
            return None;
        }
        let block = self
            .hir
            .blocks
            .iter()
            .find(|b| b.insts.contains(&self.hir.inst(site.result).id))?;
        let Terminator::Branch {
            cond,
            else_bb,
            ref else_args,
            else_backedge: false,
            ..
        } = block.term
        else {
            return None;
        };
        let ti = else_bb.0 as usize;
        let next = &self.hir.blocks[ti];
        if ti <= block.id.0 as usize || next.preds != [block.id] {
            return None;
        }
        // All values skipped on the unequal edge must be dead,
        // including those used only by a recovery map.
        let mut it = block
            .insts
            .iter()
            .rev()
            .map(|i| &self.hir.insts[i.0 as usize])
            .filter(|i| !i.dead);
        let cmp = it.next()?;
        let load = it.next()?;
        let guard = it.next()?;
        let HirOp::F64Cmp {
            op: crate::hir::CmpOp::Eq,
            a,
            b,
        } = cmp.op
        else {
            return None;
        };
        let HirOp::LoadObjSlotF64 {
            obj: target, slot, ..
        } = load.op
        else {
            return None;
        };
        let HirOp::GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } = guard.op
        else {
            return None;
        };
        let skipped = [site.result, guard.val, load.val, cmp.val];
        if it.next()?.val != site.result
            || val != site.result
            || cmp.val != cond
            || target != guard.val
            || a != load.val
            || skipped.contains(&b)
            || slot >= min_inline_cap
            || !else_args.is_empty()
            || !next.params.is_empty()
            || self.lir.block_live_in[ti]
                .iter()
                .any(|v| skipped.contains(v))
        {
            return None;
        }
        let crate::lir::Loc::FpReg(fp) = self.lir.val_loc[b.0 as usize] else {
            return None;
        };
        // The FP argument predates the selector. No instruction in
        // either fast arm clobbers allocatable FP registers.
        let test = Test {
            joined: false,
            parent: false,
            repeated: false,
            predicted: None,
            prechecked: std::env::var_os("IBEX_JIT_NO_EARLY_FUEL").is_none(),
            offset: offset_of(slot),
            value: crate::arch::x86_64::ALLOC_FP[fp as usize],
        };
        let call = next
            .insts
            .iter()
            .map(|i| &self.hir.insts[i.0 as usize])
            .find(|i| !i.dead)?;
        if !matches!(&call.op, HirOp::CallProp {obj: base, args, ..} if *base == obj && args.is_empty())
            || self.lir.caller_mask(call.val).0 != 0
        {
            return None;
        }
        let update = self
            .lir
            .loop_methods
            .iter()
            .find(|s| s.result == call.val && s.epoch == site.epoch && !s.updates.is_empty())?;
        if self.early_update.is_some_and(|(v, _)| v != update.result) {
            return None;
        }
        let follow = self.after_update(update, obj);
        update.prove_destination(
            site,
            ObjectSlot {
                shape: shape_id,
                slot: min_inline_cap.checked_sub(1)?,
            },
        )?;
        let regs = site
            .arms
            .iter()
            .chain(&update.arms)
            .map(|a| a.regs)
            .chain(update.updates.iter().map(|u| u.regs))
            .max()?;
        Some(Early {
            selector: site.result,
            update,
            follow,
            test,
            obj,
            slots: i32::from(regs).max(follow.map_or(0, |f| f.slots)),
            empty: None,
            compare: b,
        })
    }

    pub(in super::super) fn emit_early_update(&mut self, plan: Early<'_>) {
        let Early {
            selector: _,
            update,
            follow,
            mut test,
            obj,
            slots,
            empty,
            compare,
        } = plan;
        let miss = self.buf.new_label();
        // Both the fresh first iteration and ordinary loop can recover
        // after the same update. Only its original call binds this label.
        let done = self
            .early_update
            .map(|(_, l)| l)
            .unwrap_or_else(|| self.buf.new_label());
        let commit = self.buf.new_label();
        #[cfg(test)]
        EMITTED_TEST.set(true);
        // The slow path still emits the ordinary update call. Its end
        // label is also the continuation for a post-commit filter miss.
        self.early_update = Some((update.result, done));
        if empty.is_none() {
            walk::emit(self, &plan, done);
        }
        if empty.is_some() {
            // Read the checked operand directly. SSA homes are restored
            // only if the ordinary loop has to continue.
            let HirOp::GuardNum { val, .. } = self.hir.inst(compare).op else {
                unreachable!()
            };
            self.load_gp(SCR0, val);
            let mut a = X64Asm::new(&mut self.buf);
            test.value = F_SCR1;
            a.movq_xmm_gpr(test.value, SCR0);
            a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        } else {
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 9);
            a.jcc(Cc::Be, miss);
            a.cmp32_mi(
                R_VM,
                VM_OFF_PROTO_MUTATION_EPOCH as i32,
                update.epoch as i32,
            );
            a.jcc(Cc::Ne, miss);
            a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
            guard_frames(&mut a, miss, 3, slots, SCR2);
            self.load_gp(SCR0, obj);
            forward::untag_object(&mut X64Asm::new(&mut self.buf), miss);
        }
        let mut a = X64Asm::new(&mut self.buf);
        for u in &update.updates {
            u.emit(&mut a, miss, commit, Some(test), Checked::default());
        }
        for &arm in &update.arms {
            let next = a.buf.new_label();
            a.cmp32_mi_sib(R_CAGE, SCR0, 4, arm.first.shape as i32);
            a.jcc(Cc::Ne, next);
            arm.emit(&mut a, miss, true, Some(test));
            a.jmp(commit);
            a.buf.bind(next);
        }
        a.jmp(miss);
        a.buf.bind(commit);
        if !test.prechecked {
            // The individual guards leave the two outer calls to this commit.
            a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.sub_ri32(SCR1, 2);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
        }
        if let Some(exit) = empty {
            let post = self.buf.new_label();
            let restore = self.buf.new_label();
            let mut a = X64Asm::new(&mut self.buf);
            follow.unwrap().emit(&mut a, post, Some(exit));
            a.buf.bind(post);
            a.mov_ri32(SCR1, 1);
            a.jmp(restore);
            a.buf.bind(miss);
            a.xor32_rr(SCR1, SCR1);
            a.buf.bind(restore);
            a.mov_mr32(Gpr::Rbp, empty::COMMITTED, SCR1);
        } else {
            self.store_gp(update.result, SCR0);
            if let Some(f) = follow {
                f.emit(&mut X64Asm::new(&mut self.buf), done, None);
            } else {
                X64Asm::new(&mut self.buf).jmp(done);
            }
            self.buf.bind(miss);
        }
    }
}

#[cfg(test)]
thread_local! {
    static EMITTED_TEST: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_EMPTY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_FILTER: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_SHARED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static EMITTED_OVERFLOW_PAIR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
const FILTER: &str = r#"
          function Score(v) {this.v=v}
          Score.better=function(a,b){return a.v>b.v};
          Score.pick=function(a,b){return this.better(a,b)?a:b};
          var modes={active:1};
          function Pair(a,b){this.a=a;this.b=b;this.score=new Score(3);this.mode=1}
          Pair.prototype.source=function(){return this.mode==modes.active?this.a:this.b};
          Pair.prototype.target=function(){return this.mode==modes.active?this.b:this.a};
          Pair.prototype.copy=function(){this.target().value=this.source().value};
          Pair.prototype.refresh=function(){
              var from=this.source(), to=this.target();
              to.score=Score.pick(this.score,from.score);
              to.ok=from.ok;
              if(to.ok)this.copy();
          };
          QUEUE
          Queue.prototype.size=function(){return this.items.length};
          Queue.prototype.take=function(){return this.items.pop()};
          Queue.prototype.at=function(i){return this.items[i]};
          function Other(item){this.item=item;this.score=new Score(11)}
          Other.prototype.skip=function(){return true};
          Other.prototype.done=function(){};
          Other.prototype.refresh=function(){
              this.item.score=this.score;
              this.item.ok=!this.skip();
              if(this.item.ok)this.done();
          };
          Other.prototype.target=function(){return this.item};
          Other.prototype=Object.create(Other.prototype); Pair.prototype=Object.create(Pair.prototype);
          var limits={off:0};
          function Member(n){this.state=n}
          Member.prototype.active=function(){return this.state!=limits.off};
          function Filter(){}
          Filter.prototype.visit=function(arg,out){
              var excluded=arg.skip,list=arg.queue;
              for(var i=0;i<list.size();i++){
                  var item=list.at(i);
                  if(item!=excluded && item.active()) out.hits++;
              }
          };
    "#;

#[test]
fn filter_misses_keep_the_committed_record_and_reload_the_method() {
    let source = FILTER.replace("QUEUE", "function Queue(items){this.items=items}")
        + r#"
          function inspect(){}
          function walk(q,f,out) {
            inspect();
            while(q.size()>0) {
              var x=q.take();
              if (x.target().value==0) return inspect(x);
              x.refresh();
              f.visit(x.target(),out);
            }
            inspect();
          }
          function Item(n){
            this.value=n; this.skip={}; this.queue=new Queue([this.skip]);
            this.score=new Score(n); this.ok=true;
          }
          var a=new Item(11), b=new Item(2), pair=new Pair(a,b), q=new Queue([]), other=new Other(a);
          var f=new Filter(), out={hits:0};
          a.queue.items.push(new Member(0));
          for(var i=0;i<24;++i){pair.mode=i&1; q.items.push(pair,other); walk(q,f,out)}
          a.value=17; b.value=3; a.score=new Score(20); a.ok=true;
          CHANGE
          q.items.push(other,pair);
          try {walk(q,f,out)} catch (e){print("throw",e)}
          print(q.size(),a.value,b.value,a.ok,b.ok,a.score.v,b.score.v,out.hits);
    "#;
    EMITTED_TEST.set(false);
    EMITTED_FILTER.set(false);
    for change in [
        "",
        "b.value=0",
        "b.value=-0.25",
        "b.queue.items[0]=new Member(1)",
        "b.queue.items.push(new Member(0))",
        "b.queue.items.unshift(new Member(1))",
        "b.queue.items.push(b.skip,new Member(1))",
        "Object.defineProperty(b.queue.items,0,{get(){print(b.value);throw 7}})",
        "Object.defineProperty(f,'visit',{get(){print(b.value);pair.mode=0;return function(t){print(t===a)}}})",
        "Pair.prototype.target=function(){print('changed');return this.a}",
        "Filter.prototype.visit=function(arg,out){print(arg.value);throw 2}",
        "Object.freeze(b)",
    ] {
        super::tests::check_source(
            &source.replace("CHANGE", change),
            "walk",
            "IBEX_JIT_NO_UPDATE_FILTER",
        );
    }
    if [
        "UPDATE_FILTER",
        "LOOP_METHODS",
        "INLINE_CHOICE",
        "FAST_COMPARE",
        "EXCLUDED",
        "LOADED_METHOD",
        "DIRECT_METHOD",
        "CHILD_TRANSFER",
        "RECORD_UPDATE",
        "SELECTED_STORES",
    ]
    .iter()
    .all(|flag| std::env::var_os(format!("IBEX_JIT_NO_{flag}")).is_none())
    {
        assert!(EMITTED_TEST.get());
        assert!(EMITTED_FILTER.get());
    }
}
