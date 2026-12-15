//! @ref LLP 0032.002#2.4 — an inlined arithmetic consumer of the last normalized record.
use super::*;
use crate::hir::NumBinOp;

// Retain global reads evaluated before the expression, e.g. outer
// callees. They can still be live on the next deoptimization edge.
struct Members {
    global: ObjectSlot,
    shape: u32,
    owner: ValId,
    fields: Vec<(ValId, u16)>,
}

pub(super) struct Projection<'a> {
    pub(super) body: &'a [InstId],
    members: Option<Members>,
    operand: Operand,
    other: ValId,
    shape: u32,
    epoch: u32,
}

impl Members {
    fn parse(ins: &[&HirInst]) -> Option<Self> {
        let [base, global, owner, guard, reads @ ..] = ins else {
            return None;
        };
        let HirOp::GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } = global.op
        else {
            return None;
        };
        let HirOp::LoadObjSlot { obj, slot } = owner.op else {
            return None;
        };
        if !matches!(base.op, HirOp::LoadGlobal)
            || val != base.val
            || obj != global.val
            || shape_id == 0
            || min_inline_cap > slot.checked_add(1)?
            || !(1..=3).contains(&reads.len())
        {
            return None;
        }
        let global = ObjectSlot {
            shape: shape_id,
            slot,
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
        if val != owner.val || shape_id == 0 {
            return None;
        }
        let mut fields = Vec::new();
        for read in reads {
            let HirOp::LoadObjSlot { obj, slot } = read.op else {
                return None;
            };
            if obj != guard.val {
                return None;
            }
            fields.push((read.val, slot));
        }
        let out = Self {
            global,
            owner: owner.val,
            shape: shape_id,
            fields,
        };
        (min_inline_cap <= out.max_slot().checked_add(1)?).then_some(out)
    }

    fn max_slot(&self) -> u16 {
        self.fields.iter().map(|p| p.1).max().unwrap()
    }

    fn values(&self) -> impl Iterator<Item = ValId> + '_ {
        std::iter::once(self.owner).chain(self.fields.iter().map(|p| p.0))
    }

    fn prepare(&self, e: &mut X64Emitter<'_>, miss: Label) {
        let h = e.hir;
        let mut a = X64Asm::new(&mut e.buf);
        let check = |a: &mut X64Asm<'_>, field: ObjectSlot| {
            field.guard(a, miss);
            if let Some(&cap) = h.overflow_caps.get(&field.shape) {
                a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
                a.cmp32_ri(SCR1, cap as i32);
                a.jcc(Cc::Ne, miss);
            }
        };
        // Use the ordinary live global, never an address from sampling.
        check(&mut a, self.global);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(self.global.slot));
        object(&mut a, SCR0, miss);
        check(
            &mut a,
            ObjectSlot {
                shape: self.shape,
                slot: self.max_slot(),
            },
        );
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT + 4, SCR0);
        for (i, &(_, slot)) in self.fields.iter().enumerate() {
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, offset_of(slot));
            object(&mut a, SCR1, miss);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 4 * i as i32, SCR1);
        }
    }
}

pub(super) fn select<'a>(
    e: &X64Emitter<'_>,
    group: &[&HirInst],
    rest: &'a [InstId],
    shape: u32,
) -> Option<Projection<'a>> {
    if std::env::var_os("IBEX_JIT_NO_UNIT_DOT").is_some() {
        return None;
    }
    let h = e.hir;
    let last = *group.last()?;
    let end = rest.iter().take(48).position(|id| {
        let i = &h.insts[id.0 as usize];
        !i.dead && matches!(i.op, HirOp::ChargeCallFuel { count: 1, .. })
    })?;
    let body = &rest[..=end];
    let live: Vec<_> = body
        .iter()
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead)
        .collect();
    let at = live
        .iter()
        .position(|i| matches!(i.op, HirOp::GuardProtoEpoch { .. }))?;
    let mut prefix = &live[..at];
    let [epoch, guard, ops @ .., _] = &live[at..] else {
        return None;
    };
    let HirOp::GuardProtoEpoch { expected, .. } = epoch.op else {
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
    if shape_id == 0
        || min_inline_cap > 3
        || h.overflow_caps.contains_key(&shape_id)
        || h.overflow_caps.contains_key(&shape)
    {
        return None;
    }
    let operand = Operand::parse(&mut prefix, val)?;
    if group
        .iter()
        .chain(live.iter())
        .any(|i| i.val == operand.root)
        || matches!(
            e.lir.val_loc[operand.root.0 as usize],
            crate::lir::Loc::None | crate::lir::Loc::RematUpval(_)
        )
    {
        return None;
    }
    let members = if prefix.is_empty() {
        None
    } else {
        Some(Members::parse(prefix)?)
    };
    let mut kept: Vec<_> = members.iter().flat_map(Members::values).collect();
    let mut receiver = None;
    let mut seen = [0u8; 2];
    let mut numbers = Vec::new();
    for inst in ops {
        match inst.op {
            HirOp::GuardObjShape {
                val,
                shape_id,
                min_inline_cap,
                ..
            } if val == last.val
                && shape_id == shape
                && min_inline_cap <= 3
                && receiver.is_none() =>
            {
                receiver = Some(inst.val)
            }
            HirOp::LoadObjSlotF64 { obj, slot, .. } if slot < 3 => {
                let side = if obj == guard.val {
                    0
                } else if Some(obj) == receiver {
                    1
                } else {
                    return None;
                };
                seen[side] |= 1 << slot;
                numbers.push(inst.val);
            }
            HirOp::F64Bin {
                op: NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul | NumBinOp::Div,
                a,
                b,
            } if numbers.contains(&a) && numbers.contains(&b) => numbers.push(inst.val),
            _ => return None,
        }
    }
    kept.extend(numbers);
    let region: Vec<_> = std::iter::once(last).chain(live.iter().copied()).collect();
    let hidden: Vec<_> = region
        .iter()
        .map(|i| i.val)
        .filter(|v| !kept.contains(v))
        .collect();
    if seen != [7, 7] || !project::private(h, &region, &hidden) {
        return None;
    }
    Some(Projection {
        body,
        members,
        operand,
        other: guard.val,
        shape: shape_id,
        epoch: expected,
    })
}

impl Projection<'_> {
    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        site: Site,
        plan: Plan,
        methods: Methods,
        miss: Label,
    ) -> Result<(), String> {
        let [fp0, _] = e.buf.record_fp;
        let ticks = 7 * methods.count() + 1;
        let mut a = X64Asm::new(&mut e.buf);
        guard_record_budget(&mut a, site, ticks, 3, miss);
        plan.wrapper
            .guard(&mut a, site.module, site.layout, 3, miss);
        methods.guard(&mut a, miss);
        guard_record_space(&mut a, 224 * methods.count(), miss);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, self.epoch as i32);
        a.jcc(Cc::Ne, miss);
        for i in 0..3 {
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i);
            guard_box(&mut a, miss);
        }
        self.operand.load(e, self.shape, SCR2, miss);
        let mut a = X64Asm::new(&mut e.buf);
        for i in 0..3 {
            arithmetic::number(&mut a, SCR2, i, fp0, miss);
            a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT - 40 - 8 * i32::from(i), fp0);
        }
        if let Some(members) = self.members {
            X64Asm::new(&mut e.buf).mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            members.prepare(e, miss);
            for (i, v) in members.values().enumerate() {
                let mut a = X64Asm::new(&mut e.buf);
                a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT + 4 - 4 * i as i32);
                a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
                a.or_rr(SCR0, SCR1);
                e.store_gp(v, SCR0);
            }
        }
        // Every miss precedes any write to an allocated location. Keep
        // expression order and all locations needed by subsequent exits.
        for id in self.body {
            let inst = &e.hir.insts[id.0 as usize];
            if inst.dead {
                continue;
            }
            match inst.op {
                HirOp::LoadObjSlotF64 { obj, slot, .. } => {
                    let offset = if obj == self.other { 40 } else { 16 };
                    X64Asm::new(&mut e.buf).movsd_rm(
                        fp0,
                        Gpr::Rbp,
                        OFF_TMP_OUT - offset - 8 * i32::from(slot),
                    );
                    e.store_fp(inst.val, fp0);
                }
                HirOp::F64Bin { .. } => e.emit_inst(inst)?,
                _ => {}
            }
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.debit_record(ticks);
        Ok(())
    }
}
