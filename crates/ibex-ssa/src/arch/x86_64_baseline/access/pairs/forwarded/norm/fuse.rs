//! @ref LLP 0032.002#2.4 — two private normalized records feeding a third.
mod cache;
mod dot;
use super::*;
use crate::hir::InlineSlots;

struct Operand {
    root: ValId,
    steps: Vec<InlineSlots>,
}

pub(super) struct Group<'a> {
    rest: &'a [InstId],
    inputs: [Operand; 2],
    producer: u16,
    reversed: bool,
    result: ValId,
    projection: Option<dot::Projection<'a>>,
}

pub(in super::super) fn step(
    h: &HirFunction,
    ins: &mut &[&HirInst],
    parent: ValId,
    expected: Global,
) -> Option<ValId> {
    let [guard, read, tail @ ..] = *ins else {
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
    if val != parent {
        return None;
    }
    match (expected, &read.op) {
        (Global::Inline(field), HirOp::LoadObjSlot { obj, slot })
            if *obj == guard.val
                && *slot == field.slot
                && shape_id == field.shape
                && min_inline_cap <= slot.checked_add(1)? => {}
        (
            Global::Overflow { shape, slot, cap },
            HirOp::LoadObjOverflowSlot { obj, ov_slot, .. },
        ) if *obj == guard.val
            && *ov_slot == slot
            && shape_id == shape
            && min_inline_cap <= cap
            // Relative overflow offsets identify the same property only
            // when the caller and constructor agree on inline capacity.
            && h.overflow_caps.get(&shape).copied() == Some(u32::from(cap)) => {}
        _ => return None,
    }
    *ins = tail;
    Some(read.val)
}

// The producer's constructor guards follow this path all the way to its
// live prototype. Nothing in the group can change an ordinary data slot.
fn prototype(h: &HirFunction, ins: &mut &[&HirInst], unit: Unit) -> Option<ValId> {
    let [start, tail @ ..] = *ins else {
        return None;
    };
    if !matches!(start.op, HirOp::LoadGlobal) {
        return None;
    }
    *ins = tail;
    let mut parent = start.val;
    for global in unit.arithmetic.path.into_iter().flatten() {
        parent = step(h, ins, parent, global)?;
    }
    step(h, ins, parent, Global::Inline(unit.site.layout.props))
}

impl Operand {
    // Walk only contiguous ordinary reads. A residual instruction can be
    // an observable effect and prevents selection.
    fn parse(ins: &mut &[&HirInst], mut root: ValId) -> Option<Self> {
        let mut steps = Vec::new();
        while let [prefix @ .., read] = *ins {
            if read.val != root {
                break;
            }
            if steps.len() == 4 {
                return None;
            }
            *ins = prefix;
            match read.op {
                HirOp::LoadObjSlotPoly { obj, slots, .. } if !slots.entries().is_empty() => {
                    root = obj;
                    steps.push(slots);
                }
                HirOp::LoadObjSlot { obj, slot } => {
                    let [before @ .., guard] = prefix else {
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
                    if guard.val != obj || shape_id == 0 || min_inline_cap > slot.checked_add(1)? {
                        return None;
                    }
                    *ins = before;
                    root = val;
                    let mut slots = InlineSlots::default();
                    slots.0[0] = (shape_id, slot);
                    steps.push(slots);
                }
                _ => return None,
            }
        }
        Some(Self { root, steps })
    }

    fn load(&self, e: &mut X64Emitter<'_>, shape: u32, out: Gpr, miss: Label) {
        e.load_record_object(self.root, miss);
        let mut a = X64Asm::new(&mut e.buf);
        for slots in self.steps.iter().rev() {
            let entries = slots.entries();
            let done = a.buf.new_label();
            for (i, &(shape, slot)) in entries.iter().enumerate() {
                let last = i + 1 == entries.len();
                let next = if last { miss } else { a.buf.new_label() };
                ObjectSlot { shape, slot }.guard(&mut a, next);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(slot));
                if !last {
                    a.jmp(done);
                    a.buf.bind(next);
                }
            }
            a.buf.bind(done);
            object(&mut a, SCR0, miss);
        }
        ObjectSlot { shape, slot: 2 }.guard(&mut a, miss);
        a.mov32_rr(out, SCR0);
    }
}

fn next_unit(e: &X64Emitter<'_>, first: ValId, unit: Unit, methods: Methods) -> Option<Unit> {
    e.lir.record_chains.iter().find_map(|chain| {
        let chains::Chain::Unit(next) = chain else {
            return None;
        };
        let Kind::Forwarded(plan) = next.site.kind else {
            return None;
        };
        let Inputs::Unit(other) = plan.inputs else {
            return None;
        };
        (next.first == first
            && unit.arithmetic == next.arithmetic
            && unit.sqrt == next.sqrt
            && next.site.module == unit.site.module
            && next.site.layout.id == unit.site.layout.id
            && next.site.layout.props == unit.site.layout.props
            && next.site.regs == unit.site.regs
            && methods == other)
            .then_some(*next)
    })
}

pub(super) fn select<'a>(
    unit: Unit,
    e: &X64Emitter<'_>,
    first: &HirInst,
    rest: &'a [InstId],
    methods: Methods,
) -> Option<Group<'a>> {
    if unit.slot.is_some()
        || methods.shape != unit.arithmetic.shape
        || std::env::var_os("IBEX_JIT_NO_FUSE_UNIT").is_some()
    {
        return None;
    }
    let h = e.hir;
    let region: Vec<_> = std::iter::once(first)
        .chain(rest.iter().take(48).map(|id| &h.insts[id.0 as usize]))
        .take_while(|i| !i.dead)
        .collect();
    let mut calls = region
        .iter()
        .enumerate()
        .skip(2)
        .filter(|(_, i)| matches!(i.op, HirOp::Call { .. } | HirOp::CallProp { .. }));
    let (b, second) = calls.next()?;
    let (c, _) = calls.next()?;
    let (d, third) = calls.next()?;
    let (end, last) = calls.next()?;
    if c != b + 1 || end != d + 1 {
        return None;
    }
    let second_unit = next_unit(e, second.val, unit, methods)?;
    let third_unit = next_unit(e, third.val, unit, methods)?;
    if second_unit.site.result != region[c].val || third_unit.site.result != last.val {
        return None;
    }
    let HirOp::Call {
        callee,
        this_val,
        args,
        ..
    } = &second.op
    else {
        return None;
    };
    let HirOp::CallProp {
        obj, args: join, ..
    } = &third.op
    else {
        return None;
    };
    let member = third_unit.slot?;
    if member.shape != methods.proto {
        return None;
    }
    let mut middle = &region[2..b];
    let holder = prototype(h, &mut middle, unit)?;
    if holder != *this_val || step(h, &mut middle, holder, Global::Inline(member))? != *callee {
        return None;
    }
    let mut finish = &region[c + 1..d];
    if prototype(h, &mut finish, unit)? != *obj || !finish.is_empty() {
        return None;
    }
    let [left, right] = **args else { return None };
    let right = Operand::parse(&mut middle, right)?;
    let left = Operand::parse(&mut middle, left)?;
    if !middle.is_empty() {
        return None;
    }
    let pair = [unit.site.result, second_unit.site.result];
    let reversed = **join == [pair[1], pair[0]];
    if !reversed && **join != pair {
        return None;
    }
    let hidden: Vec<_> = region[..end].iter().map(|i| i.val).collect();
    for root in [left.root, right.root] {
        if hidden.contains(&root)
            || matches!(
                e.lir.val_loc[root.0 as usize],
                crate::lir::Loc::RematUpval(_) | crate::lir::Loc::None
            )
        {
            return None;
        }
    }
    if !project::private(h, &region[..=end], &hidden) {
        return None;
    }
    let projection = dot::select(e, &region[..=end], &rest[end..], methods.shape);
    let extra = projection.as_ref().map_or(0, |p| p.body.len());
    Some(Group {
        rest: &rest[..end + extra],
        projection,
        inputs: [left, right],
        producer: member.slot,
        reversed,
        result: last.val,
    })
}

fn finish_normalized(
    a: &mut X64Asm<'_>,
    arithmetic: arithmetic::Arithmetic,
    pair: [[Xmm; 3]; 2],
    left: usize,
    miss: Label,
) {
    // Both inputs are private and independent. Check each lane
    // before overwriting the left operand, preserving argument order.
    for i in 0..3 {
        for triple in pair {
            a.movq_gpr_xmm(SCR0, triple[i]);
            guard_box(a, miss);
        }
        arithmetic.combine(a, i, pair[left][i], pair[left ^ 1][i]);
    }
    normalize_registers(a, pair[left]);
    spill_fields(a, pair[left]);
}

impl Group<'_> {
    pub(super) fn emit(
        self,
        unit: Unit,
        e: &mut X64Emitter<'_>,
        first: &HirInst,
        args: &[ValId],
        mut plan: Plan,
        mut methods: Methods,
    ) -> Result<usize, String> {
        let [fp0, fp1] = e.buf.record_fp;
        let miss = e.buf.new_label();
        let done = e.buf.new_label();
        let regs = registers(e);
        let arithmetic = unit.arithmetic;
        if let Some(registers) =
            regs.filter(|_| std::env::var_os("IBEX_JIT_NO_NORMALIZED_FIELDS").is_none())
        {
            self.cached_fields(e, unit, args, methods, miss, registers);
        } else {
            unit.prepare(e, args, methods, miss, regs.map(|[a, _]| a));
            // Save the guarded constructor across both lookups. Keep the
            // triples in disjoint registers or use the existing call scratch.
            let mut a = X64Asm::new(&mut e.buf);
            a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR2);
            if regs.is_none() {
                for i in 0..3 {
                    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16 - 8 * i);
                    a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 40 - 8 * i, SCR0);
                    guard_box(&mut a, miss);
                }
            }
            for (i, reg) in [SCR2, SCR3].into_iter().enumerate() {
                self.inputs[arithmetic.left ^ i].load(e, arithmetic.shape, reg, miss);
            }
            let mut a = X64Asm::new(&mut e.buf);
            let left = arithmetic.left ^ usize::from(self.reversed);
            if let Some(pair) = regs {
                arithmetic.fields(&mut a, pair[1], miss);
                normalize_registers(&mut a, pair[1]);
                finish_normalized(&mut a, arithmetic, pair, left, miss);
            } else {
                arithmetic.calculate(&mut a, miss);
                normalize(&mut a);
                let offsets = [OFF_TMP_OUT - 40, OFF_TMP_OUT - 16];
                for i in 0..3 {
                    let at = 8 * i as i32;
                    a.mov_rm64(SCR0, Gpr::Rbp, offsets[1] - at);
                    guard_box(&mut a, miss);
                    a.movsd_rm(fp0, Gpr::Rbp, offsets[left] - at);
                    a.movsd_rm(fp1, Gpr::Rbp, offsets[left ^ 1] - at);
                    arithmetic.apply(&mut a, i);
                }
                normalize(&mut a);
            }
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_rm64(SCR2, Gpr::Rbp, OFF_TMP_OUT);
        methods.producer = Some((self.producer, arithmetic.id));
        plan.inputs = Inputs::Unit(methods);
        let mut site = unit.site;
        site.result = self.result;
        if let Some(projection) = self.projection {
            projection.emit(e, site, plan, methods, miss)?;
            X64Asm::new(&mut e.buf).jmp(done);
            e.buf.bind(miss);
        } else {
            e.finish_record(site, plan, &[], done, miss);
        }
        e.emit_inst(first)?;
        for id in self.rest {
            let inst = &e.hir.insts[id.0 as usize];
            if !inst.dead {
                e.emit_inst(inst)?;
            }
        }
        e.buf.bind(done);
        Ok(self.rest.len())
    }
}

#[test]
fn matching_overflow_offsets_also_require_the_same_capacity() {
    use crate::hir::ValueType;
    let mut h = HirFunction::new(0, 0, 0);
    let bb = h.new_block(0);
    let ty = ValueType::ANY_TAGGED;
    let parent = h.emit(bb, 0, ty, HirOp::LoadGlobal);
    let obj = h.emit(
        bb,
        1,
        ty,
        HirOp::GuardObjShape {
            val: parent,
            shape_id: 7,
            min_inline_cap: 0,
            deopt: 0,
        },
    );
    let slot = h.emit(
        bb,
        1,
        ty,
        HirOp::LoadObjOverflowSlot {
            obj,
            ov_slot: 1,
            deopt: 0,
        },
    );
    let load = |h: &HirFunction| {
        let ops = [h.inst(obj), h.inst(slot)];
        let field = Global::Overflow {
            shape: 7,
            slot: 1,
            cap: 4,
        };
        step(h, &mut &ops[..], parent, field)
    };
    assert_eq!(load(&h), None);
    h.overflow_caps.insert(7, 2);
    assert_eq!(load(&h), None);
    h.overflow_caps.insert(7, 4);
    assert_eq!(load(&h), Some(slot));
}
