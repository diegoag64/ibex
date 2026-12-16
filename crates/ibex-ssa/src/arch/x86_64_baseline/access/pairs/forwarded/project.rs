//! @ref LLP 0032.002#2.4 — project a private arithmetic record into inlined numeric methods.
pub(super) mod flag;
use super::*;
use crate::hir::{HirInst, InstId, NumBinOp, Terminator};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Project {
    pub(super) first: ValId,
    site: Site,
    shape: u32,
    proto: u32,
    method: (u16, u32),
    holder: ValId,
    member: ObjectSlot,
    other: ValId,
    other_shape: u32,
    epoch: Option<u32>,
    ticks: i32,
    last: ValId,
}

// All object values and method lookups disappear on success. A later
// snapshot can observe them even without a direct use. Check the actual
// consumers of each map because several guards can share a snapshot.
pub(super) fn private(h: &HirFunction, region: &[&HirInst], hidden: &[ValId]) -> bool {
    // @ref LLP 0032.002#2.4 — filter repeated membership checks while
    // retaining exact SSA identities for colliding bits.
    let bit = |v: ValId| 1u64.rotate_left(v.0);
    let (region_mask, hidden_mask) = if std::env::var_os("IBEX_JIT_NO_PRIVATE_USE_INDEX").is_some()
    {
        (u64::MAX, u64::MAX)
    } else {
        (
            region.iter().fold(0, |mask, inst| mask | bit(inst.val)),
            hidden.iter().fold(0, |mask, &v| mask | bit(v)),
        )
    };
    let region = |v| region_mask & bit(v) != 0 && region.iter().any(|i| i.val == v);
    let hidden = |v| hidden_mask & bit(v) != 0 && hidden.contains(&v);
    let needs = |id: u32| {
        h.deopts[id as usize]
            .reg_map
            .iter()
            .any(|(_, v)| hidden(*v))
    };
    for inst in h.insts.iter().filter(|i| !i.dead) {
        if region(inst.val) {
            continue;
        }
        let mut used = false;
        inst.op.for_each_use(|v| used |= hidden(v));
        if used || crate::rules_phi::inst_deopt_id(&inst.op).is_some_and(needs) {
            return false;
        }
    }
    h.blocks.iter().all(|b| match &b.term {
        Terminator::Return(v) => !hidden(*v),
        Terminator::Jump { args, .. } => !args.iter().any(|v| hidden(*v)),
        Terminator::Branch {
            cond,
            then_args,
            else_args,
            ..
        } => !hidden(*cond) && !then_args.iter().chain(else_args).any(|v| hidden(*v)),
        Terminator::Deopt { deopt } => !needs(*deopt),
    })
}

pub(super) fn sample(vm: &Vm, module: u32, h: &HirFunction, ins: &[InstId]) -> Option<Project> {
    let first = &h.insts[ins[0].0 as usize];
    let HirOp::Call {
        callee, ref args, ..
    } = first.op
    else {
        return None;
    };
    if args.len() != 2 || std::env::var_os("IBEX_JIT_NO_PROJECT").is_some() {
        return None;
    }
    let live: Vec<_> = ins
        .iter()
        .take(64)
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead)
        .take(32)
        .collect();
    let [_, lookup, base, field, guard, receiver, body @ ..] = live.as_slice() else {
        return None;
    };
    let HirOp::GetById { obj, atom, .. } = lookup.op else {
        return None;
    };
    let HirOp::GuardObjShape {
        val: holder,
        shape_id: parent,
        min_inline_cap: cap,
        ..
    } = base.op
    else {
        return None;
    };
    let HirOp::LoadObjSlot { obj: from, slot } = field.op else {
        return None;
    };
    let HirOp::GuardClosureFn {
        val: target, fn_id, ..
    } = guard.op
    else {
        return None;
    };
    let HirOp::GuardObjShape {
        val,
        shape_id: shape,
        min_inline_cap,
        ..
    } = receiver.op
    else {
        return None;
    };
    if obj != first.val
        || val != first.val
        || from != base.val
        || target != lookup.val
        || !matches!(h.inst(holder).op, HirOp::EntryReg(_) | HirOp::LoadThis)
        || slot.checked_add(1)? != cap
        || min_inline_cap > 12
    {
        return None;
    }
    let value = predict(vm, module, h, callee, 8)?;
    let factory = arithmetic::analyze(vm, module, value, first.val)?;
    let mut site = factory.site;
    let Kind::Forwarded(plan) = site.kind else {
        return None;
    };
    let Inputs::Arithmetic(arithmetic) = plan.inputs else {
        return None;
    };
    let sample = norm::receiver(vm, module, &factory, plan.wrapper)?;
    let method = sample.method(atom, 1)?;
    if sample.shape != shape || method.id != fn_id || arithmetic.id > i32::MAX as u32 / 8 {
        return None;
    }
    site.regs = site.regs.max(method.regs);

    // The inliner already chose the expression and operand order.
    // Only the two sources of its field reads change on a hit.
    let mut other = None;
    let mut epoch = None;
    let mut ticks = 3;
    let mut last = None;
    let mut fields = [0_u8; 2];
    let mut numbers = Vec::new();
    for (i, inst) in body.iter().enumerate() {
        match inst.op {
            HirOp::GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } if val == field.val && min_inline_cap <= 3 && other.is_none() => {
                other = Some((inst.val, shape_id));
            }
            HirOp::LoadObjSlotF64 { obj, slot, .. } if slot < 3 => {
                let side = if obj == receiver.val {
                    0
                } else if obj == other?.0 {
                    1
                } else {
                    return None;
                };
                fields[side] |= 1 << slot;
                numbers.push(inst.val);
            }
            HirOp::F64Bin {
                op: NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul | NumBinOp::Div,
                a,
                b,
            } if numbers.contains(&a) && numbers.contains(&b) => numbers.push(inst.val),
            HirOp::GuardProtoEpoch { expected, .. } if epoch.is_none() => epoch = Some(expected),
            HirOp::ChargeCallFuel { count: 1, .. } if fields == [7, 7] => {
                ticks += 1;
                last = Some((i, inst.val));
                if ticks == 5 {
                    break;
                }
            }
            _ => break,
        }
    }
    let (end, last) = last?;
    let (other, other_shape) = other?;
    let hidden = [
        first.val,
        lookup.val,
        base.val,
        field.val,
        receiver.val,
        other,
    ];
    let start = live.len() - body.len();
    if !private(h, &live[..=start + end], &hidden) {
        return None;
    }
    Some(Project {
        first: first.val,
        site,
        shape,
        proto: sample.proto_shape,
        method: (method.slot, fn_id),
        holder,
        member: ObjectSlot {
            shape: parent,
            slot,
        },
        other,
        other_shape,
        epoch,
        ticks,
        last,
    })
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.4 — both projections have passed all guards.
    // The scratch slots are private until the inlined arithmetic finishes.
    pub(in super::super) fn load_projected_float(&mut self, dst: ValId, offset: i32) {
        let reg = self.float_target(dst, self.buf.record_fp[0]);
        X64Asm::new(&mut self.buf).movsd_rm(reg, Gpr::Rbp, offset);
        self.store_fp(dst, reg);
    }
}

impl Project {
    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        first: &HirInst,
        rest: &[InstId],
    ) -> Result<Option<usize>, String> {
        let HirOp::Call {
            callee, ref args, ..
        } = first.op
        else {
            return Ok(None);
        };
        let h = e.hir;
        let Some(end) = rest
            .iter()
            .position(|id| h.insts[id.0 as usize].val == self.last)
        else {
            return Ok(None);
        };
        if args
            .iter()
            .chain([&callee, &self.holder])
            .any(|v| matches!(e.lir.val_loc[v.0 as usize], crate::lir::Loc::RematUpval(_)))
        {
            return Ok(None);
        }
        let body = || {
            rest[..=end]
                .iter()
                .map(|id| &h.insts[id.0 as usize])
                .filter(|i| !i.dead)
        };
        let miss = e.buf.new_label();
        let done = e.buf.new_label();
        self.prepare(e, callee, args, miss);
        // All guards have now passed. Only unboxed arithmetic remains.
        // Write the original locations in program order for later exits.
        for inst in body() {
            match inst.op {
                HirOp::LoadObjSlotF64 { obj, slot, .. } => {
                    let offset = if obj == self.other { 40 } else { 16 };
                    e.load_projected_float(inst.val, OFF_TMP_OUT - offset - 8 * i32::from(slot));
                }
                HirOp::F64Bin { .. } => e.emit_inst(inst)?,
                _ => {}
            }
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.debit_record(self.ticks);
        a.begin_replay(miss, done);
        e.emit_inst(first)?;
        for inst in body() {
            e.emit_inst(inst)?;
        }
        e.buf.bind(done);
        Ok(Some(end + 1))
    }

    fn prepare(self, e: &mut X64Emitter<'_>, callee: ValId, args: &[ValId], miss: Label) {
        let site = self.site;
        let Kind::Forwarded(plan) = site.kind else {
            unreachable!()
        };
        let Inputs::Arithmetic(arithmetic) = plan.inputs else {
            unreachable!()
        };
        let mut a = X64Asm::new(&mut e.buf);
        guard_record_budget(&mut a, site, self.ticks, 3, miss);
        if let Some(epoch) = self.epoch {
            a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, epoch as i32);
            a.jcc(Cc::Ne, miss);
        }
        a.load_record_entries(SCR2, miss);
        for id in [arithmetic.id, self.method.1] {
            a.test_entry(SCR0, SCR2, id);
            a.jcc(Cc::E, miss);
        }
        guard_record_space(&mut a, 112, miss);

        e.load_gp(SCR0, callee);
        arithmetic.prepare(e, args, site.layout.id, plan.wrapper, miss);
        self.guard_result(&mut X64Asm::new(&mut e.buf), miss);
        e.load_record_object(self.holder, miss);
        let mut a = X64Asm::new(&mut e.buf);
        self.load_other(&mut a, miss);
    }

    fn guard_result(self, a: &mut X64Asm<'_>, miss: Label) {
        self.guard_layout(a, None, miss);
        self.guard_values(a, miss);
    }

    fn guard_layout(self, a: &mut X64Asm<'_>, projected: Option<(u16, u32)>, miss: Label) {
        let site = self.site;
        let Kind::Forwarded(plan) = site.kind else {
            unreachable!()
        };
        plan.wrapper.guard(a, site.module, site.layout, 3, miss);
        let methods: &[_] = match projected {
            Some(target) => &[target, self.method],
            None => &[self.method],
        };
        composite::guard_prototype_methods(a, self.shape, self.proto, methods, miss);
    }

    fn guard_values(self, a: &mut X64Asm<'_>, miss: Label) {
        // A forwarding initializer can substitute zero for falsy inputs.
        // Reject both signed zeros and all nonfinite values. Every packed
        // integer surviving this check round trips exactly.
        a.mov_ri64(SCR1, 0xffe0000000000000);
        for i in 0..3 {
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i);
            a.shl_imm(SCR0, 1);
            a.jcc(Cc::E, miss);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
        }
    }
    fn load_other(self, a: &mut X64Asm<'_>, miss: Label) {
        self.load_other_into(a, miss, None);
    }

    fn load_other_into(
        self,
        a: &mut X64Asm<'_>,
        miss: Label,
        fields: Option<[crate::arch::x86_64_enc::Xmm; 3]>,
    ) {
        let [fp0, _] = a.buf.record_fp;
        self.member.guard(a, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.member.slot));
        object(a, SCR0, miss);
        ObjectSlot {
            shape: self.other_shape,
            slot: 2,
        }
        .guard(a, miss);
        a.mov32_rr(SCR2, SCR0);
        for i in 0..3 {
            let reg = fields.map(|rs| rs[i as usize]).unwrap_or(fp0);
            arithmetic::number(a, SCR2, i, reg, miss);
            if fields.is_none() {
                a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT - 40 - 8 * i32::from(i), fp0);
            }
        }
    }
}

#[test]
fn private_region_checks_external_operands_and_each_consumer_of_a_shared_snapshot() {
    use crate::hir::{DeoptState, ValueType};

    let mut h = HirFunction::new(0, 2, 0);
    let bb = h.new_block(0);
    let number = ValueType::UNBOXED_F64;
    let input = h.emit(bb, 0, number, HirOp::ConstF64(1.0f64.to_bits()));
    let value = h.emit(bb, 0, number, HirOp::F64Neg(input));
    let deopt = h.add_deopt(DeoptState {
        bc_pc: 0,
        reg_map: vec![(1, value)],
    });
    let poll = |target_pc| HirOp::FuelCheck { target_pc, deopt };
    let inside = h.emit(bb, 1, ValueType::ANY_TAGGED, poll(1));
    for _ in 0..62 {
        h.emit(bb, 1, number, HirOp::ConstF64(0));
    }
    let other = h.emit(bb, 1, number, HirOp::ConstF64(0));
    let outside = h.emit(bb, 2, ValueType::ANY_TAGGED, poll(2));
    assert_eq!(other.0, value.0 + 64);
    assert_eq!(outside.0, inside.0 + 64);
    h.emit(bb, 2, number, HirOp::F64Neg(other));
    h.blocks[bb.0 as usize].term = Terminator::Return(input);
    let can_hide = |h: &HirFunction| private(h, &[h.inst(value), h.inst(inside)], &[value]);

    assert!(!can_hide(&h));
    let outside_inst = h.val_to_inst[outside.0 as usize];
    h.insts[outside_inst.0 as usize].dead = true;
    assert!(can_hide(&h));
    h.blocks[bb.0 as usize].term = Terminator::Deopt { deopt };
    assert!(!can_hide(&h));
    h.blocks[bb.0 as usize].term = Terminator::Return(value);
    assert!(!can_hide(&h));
    h.blocks[bb.0 as usize].term = Terminator::Return(input);
    h.emit(bb, 2, number, HirOp::F64Neg(value));
    assert!(!can_hide(&h));
}
