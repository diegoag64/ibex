//! @ref LLP 0032.002#2.4 — a second predicate can return its unmodified fresh record.
use super::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Method {
    shape: u32,
    epoch: u32,
    slot: u16,
    id: u32,
}

impl Method {
    fn sample(vm: &Vm, pic: &ibex_vm::abi::Pic4) -> Option<Self> {
        let IcHint::ProtoJsMethod {
            recv_shape_id: shape,
            proto_mutation_epoch: epoch,
            fn_id: id,
            holder_slot: slot,
            holder_is_overflow: false,
            proto_hops: 1,
        } = classify_live_pic(
            vm,
            pic,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )?
        else {
            return None;
        };
        (id <= i32::MAX as u32 / 8).then_some(Self {
            shape,
            epoch,
            slot,
            id,
        })
    }
    pub(super) fn guard(self, a: &mut X64Asm<'_>, miss: Label) {
        crate::arch::x86_64_method::guard_method_slot(
            a, miss, self.shape, self.epoch, self.slot, false, false,
        );
        object(a, SCR0, miss);
        guard_known_closure(a, self.id, miss);
    }
}

#[derive(Clone, Debug)]
pub(super) struct Initial {
    callee: Method,
    steps: Vec<Step>,
    frame: Site,
    ticks: i32,
}

pub(super) fn select(
    vm: &Vm,
    module: u32,
    id: u32,
    ic: u8,
    flag: &Flag,
    cfg: &crate::CompileConfig,
) -> Option<Initial> {
    let m = vm.modules.get(module as usize)?;
    let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    for &entry in &pic.entries {
        if entry.shape_id == 0 {
            break;
        }
        if entry.shape_id == flag.receiver.0 {
            continue;
        }
        let mut one = ibex_vm::abi::Pic4::default();
        one.entries[0] = entry;
        let Some(callee) = Method::sample(vm, &one) else {
            continue;
        };
        let Some(h) = body(vm, module, callee.id, cfg) else {
            continue;
        };
        return trace(vm, &h, flag, callee);
    }
    None
}

fn trace(vm: &Vm, h: &HirFunction, flag: &Flag, callee: Method) -> Option<Initial> {
    let m = vm.modules.get(flag.fresh.module as usize)?;
    let entry = h.blocks.first()?;
    if h.has_exc_handlers
        || h.entry_bc_pc != 0
        || !entry.params.is_empty()
        || entry.insts.len() > 96
    {
        return None;
    }
    let body = live(h, entry);
    let [arg, receiver, global, rest @ ..] = body.as_slice() else {
        return None;
    };
    let mut rest = rest;
    if !matches!(arg.op, HirOp::EntryReg(0))
        || !matches!(receiver.op, HirOp::LoadThis)
        || !matches!(global.op, HirOp::LoadGlobal)
    {
        return None;
    }
    let start = flag.code.iter().position(|x| matches!(x, Step::Global))?;
    // scan_factory only sets its runtime token when this entire global path and the
    // nested constructors agree. Reuse it only for exactly the same lookup.
    let mut source = global.val;
    for step in &flag.code[start + 1..] {
        match *step {
            Step::Read(_, field, None) => source = norm::step(h, &mut rest, source, field)?,
            Step::Construct(_) => break,
            _ => return None,
        }
    }
    let (ctor, rest) = rest.split_first()?;
    if !matches!(ctor.op,HirOp::Construct{callee,ref args,..} if callee==source && args.is_empty())
    {
        return None;
    }
    // No value ID is assigned to the record. Any subsequent instruction
    // trying to use it before return fails the operand lookup.
    let mut frame = flag.fresh;
    let mut steps = vec![Step::Argument, Step::Receiver];
    let mut objects = vec![(arg.val, 0), (receiver.val, 8)];
    let mut owners = Vec::new();
    let mut numbers = Vec::new();
    let mut charges = 0;
    let mut method = None;
    let mut entered = false;
    // Take the unequal edge of the first comparison, then the true edge
    // of the second. Both early returns must expose the same initial object.
    let mut block = entry;
    for pass in 0..2 {
        let Terminator::Branch {
            cond,
            then_bb,
            else_bb,
            ref then_args,
            ref else_args,
            then_backedge: false,
            else_backedge: false,
        } = block.term
        else {
            return None;
        };
        let done = &h.blocks[then_bb.0 as usize];
        if !then_args.is_empty()
            || !else_args.is_empty()
            || !done.params.is_empty()
            || !live(h, done).is_empty()
            || !matches!(done.term,Terminator::Return(v) if v==ctor.val)
        {
            return None;
        }
        let code;
        let trace = if pass == 0 {
            rest
        } else {
            code = live(h, block);
            &code
        };
        let mut compared = false;
        for i in trace {
            let obj = |id| {
                objects
                    .iter()
                    .find_map(|&(v, off)| (v == id).then_some(off))
            };
            let num = |id| {
                numbers
                    .iter()
                    .find_map(|&(v, off)| (v == id).then_some(off))
            };
            let field = |id, slot| {
                owners.iter().find_map(|&(v, from, shape, cap)| {
                    (v == id && slot < cap).then_some((from, ObjectSlot { shape, slot }))
                })
            };
            let step = match i.op {
                HirOp::GuardObjShape {
                    val,
                    shape_id,
                    min_inline_cap,
                    ..
                } if !h.overflow_caps.contains_key(&shape_id) => {
                    owners.push((i.val, obj(val)?, shape_id, min_inline_cap));
                    continue;
                }
                HirOp::LoadObjSlot { obj, slot } => {
                    let (from, f) = field(obj, slot)?;
                    if trace
                        .iter()
                        .any(|q| matches!(q.op,HirOp::TaggedAdd{a,b,..} if a==i.val||b==i.val))
                    {
                        Step::Number(from, f)
                    } else {
                        Step::Read(from, Global::Inline(f), None)
                    }
                }
                HirOp::LoadObjSlotF64 { obj, slot, .. } => {
                    let (from, f) = field(obj, slot)?;
                    Step::Number(from, f)
                }
                HirOp::GetById { obj: owner, ic, .. } if method.is_none() && !entered => {
                    let target =
                        Method::sample(vm, m.ics_storage.get(h.fn_id as usize)?.get(ic as usize)?)?;
                    let f = m.funcs.get(target.id as usize)?;
                    if f.aot_fn.is_some()
                        || f.flags != 0
                        || f.code.is_null()
                        || f.num_params != 1
                        || !ordinary_frame(&m.view().function_meta(target.id)?)
                        || m.view().function_meta(target.id)?.num_upvalues != 0
                    {
                        return None;
                    }
                    method = Some((i.val, target.id));
                    frame.regs = frame.regs.max(f.num_regs);
                    Step::Method(obj(owner)?, target)
                }
                HirOp::GuardClosureFn { val, fn_id, .. } if method == Some((val, fn_id)) => {
                    method = None;
                    entered = true;
                    continue;
                }
                HirOp::ChargeCallFuel { count: 1, .. } if entered => {
                    charges += 1;
                    entered = false;
                    continue;
                }
                HirOp::ConstF64(bits) => Step::Const(bits),
                HirOp::F64Bin {
                    op: op @ (NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul | NumBinOp::Div),
                    a,
                    b,
                } => Step::Binary(op, num(a)?, num(b)?),
                // Negative zero minus x preserves the sign of either zero.
                HirOp::F64Neg(v) => {
                    let from = steps.len() as i32 * 8;
                    steps.push(Step::Const((-0.0f64).to_bits()));
                    Step::Binary(NumBinOp::Sub, from, num(v)?)
                }
                HirOp::F64Cmp { op, a, b }
                    if i.val == cond
                        && ((pass == 0 && matches!(op, CmpOp::Eq))
                            || (pass == 1
                                && matches!(
                                    op,
                                    CmpOp::Lt | CmpOp::Le | CmpOp::Gt | CmpOp::Ge
                                ))) =>
                {
                    compared = true;
                    Step::Compare(op, num(a)?, num(b)?)
                }
                // A tagged addition can be numeric here only when both inputs
                // are known numbers. A string or object must use the guest call.
                HirOp::BoxF64(v) | HirOp::GuardNum { val: v, .. } => {
                    numbers.push((i.val, num(v)?));
                    continue;
                }
                HirOp::TaggedAdd { a, b, .. } => Step::Binary(NumBinOp::Add, num(a)?, num(b)?),
                _ => return None,
            };
            let prior = if matches!(step, Step::Method(..) | Step::Read(..) | Step::Number(..)) {
                steps.iter().position(|&s| s == step)
            } else {
                None
            };
            let off = prior.unwrap_or_else(|| {
                steps.push(step);
                steps.len() - 1
            }) as i32
                * 8;
            match step {
                Step::Read(..) => objects.push((i.val, off)),
                Step::Number(..) | Step::Const(_) | Step::Binary(..) => numbers.push((i.val, off)),
                _ => {}
            }
        }
        if !compared || method.is_some() || entered || charges != pass + 1 {
            return None;
        }
        if pass == 0 {
            block = &h.blocks[else_bb.0 as usize];
            if block.insts.len() > 96 || !block.params.is_empty() {
                return None;
            }
        }
    }
    // The outer call, four entries of the nested constructor and one
    // backedge are additional to the two inlined method calls.
    if charges != 2 {
        return None;
    }
    frame.regs = frame.regs.checked_add(h.num_bc_regs)?;
    Some(Initial {
        callee,
        steps,
        frame,
        ticks: 6 + charges,
    })
}

impl Initial {
    pub(super) fn emit(
        &self,
        e: &mut X64Emitter<'_>,
        flag: &Flag,
        inputs: [ValId; 2],
        ic: u8,
        scan: &scan::Scan,
        header: usize,
    ) {
        #[cfg(test)]
        chains::EMITTED_INITIAL_FLAG.set(true);
        // An ordinary call, setter or scan recovery clears the original proof.
        let miss = e.buf.new_label();
        let restore = e.buf.new_label();
        // This is a profitability check only. An unfiltered scan uses
        // the ordinary call for this receiver even if it would return early.
        if std::env::var_os("IBEX_JIT_NO_SCAN_DISPATCH").is_none() {
            #[cfg(test)]
            chains::EMITTED_SCAN_DISPATCH.set(true);
            e.load_gp(SCR0, scan.excluded);
            let mut a = X64Asm::new(&mut e.buf);
            crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
            a.jcc(Cc::Ne, miss);
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.cmp32_mi(Gpr::Rbp, SCAN_SHAPE, 0);
        a.jcc(Cc::E, miss);
        e.load_gp(SCR0, inputs[0]);
        let mut a = X64Asm::new(&mut e.buf);
        self.callee.guard(&mut a, miss);
        guard_record_budget(&mut a, self.frame, self.ticks, 5, miss);
        guard_record_space(&mut a, 128, miss);
        a.guard_record_calls(2, miss);
        a.mov_rm64(SCR2, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        for id in std::iter::once(self.callee.id).chain(self.steps.iter().filter_map(|s| {
            if let Step::Method(_, m) = s {
                Some(m.id)
            } else {
                None
            }
        })) {
            a.test_entry(SCR0, SCR2, id);
            a.jcc(Cc::E, miss);
        }
        let size = (self.steps.len() as i32 * 8 + 15) & !15;
        a.sub_ri32(Gpr::Rsp, size);
        let scalars = Scalars::assign(&self.steps, &e.lir.val_loc, e.buf.record_fp);
        flag.evaluate(e, inputs, &scalars, restore, Pass::Unchanged(&self.steps), true);
        let mut a = X64Asm::new(&mut e.buf);
        // A fresh object with this shape has no own copy of an inherited
        // property. Check the live weak holder and its current value, even
        // when a replacement in the same slot leaves the shape unchanged.
        a.mov_rm32(SCR0, Gpr::Rbp, SCAN_SHAPE);
        a.mov_rm64(Rdi, Gpr::Rbp, OFF_FM_PTR);
        a.mov_rm64(Rdi, Rdi, FM_OFF_ICS as i32);
        a.add_ri32(Rdi, i32::from(ic) * SIZE_PIC4 as i32);
        let found = a.buf.new_label();
        for _ in 1..4 {
            a.cmp_rm32(SCR0, Rdi, PIC_OFF_SHAPE_ID as i32);
            a.jcc(Cc::E, found);
            a.add_ri32(Rdi, SIZE_PIC_ENTRY as i32);
        }
        a.cmp_rm32(SCR0, Rdi, PIC_OFF_SHAPE_ID as i32);
        a.jcc(Cc::Ne, restore);
        a.buf.bind(found);
        a.mov_rm32(SCR1, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.shl32_imm(SCR1, 8);
        a.or32_ri(SCR1, C_PIC_PROTO_INLINE);
        a.cmp_rm32(SCR1, Rdi, PIC_OFF_KIND_EPOCH as i32);
        a.jcc(Cc::Ne, restore);
        a.mov_rm32(SCR2, Rdi, PIC_OFF_AUX_U32 as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, restore);
        a.mov_rm32(SCR3, Rdi, PIC_OFF_SLOT as i32);
        a.movzx_rm16_sib(SCR0, R_CAGE, SCR2, 1, 2);
        a.cmp32_rr(SCR3, SCR0);
        a.jcc(Cc::Ae, restore);
        a.lea_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
        a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
        a.cmp32_ri(SCR0, SmallValue::FALSE.0 as i32);
        a.jcc(Cc::Ne, restore);
        a.add_ri32(Gpr::Rsp, size);
        a.debit_record(self.ticks);
        scan.repeat(e, header);
        let mut a = X64Asm::new(&mut e.buf);
        a.buf.bind(restore);
        a.add_ri32(Gpr::Rsp, size);
        a.buf.bind(miss);
    }
}

// One checked owner can supply several numeric fields. Every field retains
// its own live value and packed-number check.
pub(super) fn numeric_guard(
    code: &[Step],
    at: usize,
    owner: i32,
    field: ObjectSlot,
) -> Option<ObjectSlot> {
    let same = |step: &Step| match step {
        Step::Number(from, slot) if *from == owner && slot.shape == field.shape => Some(slot.slot),
        _ => None,
    };
    if code[..at].iter().any(|s| same(s).is_some()) {
        return None;
    }
    let slot = code[at..].iter().filter_map(same).max()?;
    Some(ObjectSlot { slot, ..field })
}
