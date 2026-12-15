//! @ref LLP 0032.002#2.4 — adjacent field additions after a forwarded constructor.
use super::*;
use crate::{
    arch::x86_64_returned::transition,
    hir::{HirInst, InstId},
    lir::Loc,
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Group {
    start: InstId,
    obj: ValId,
    first: ValId,
    from: u32,
    to: u32,
    proto: u32,
    epoch: u32,
    slot: u16,
    tail: Tail,
}

#[derive(Clone, Copy, Debug)]
enum Tail {
    Boolean(u64),
    Fields {
        source: ValId,
        shape: u32,
        field: u16,
        number: ValId,
    },
}

pub(crate) fn select(vm: &Vm, module: u32, h: &HirFunction, sites: &[Site]) -> Vec<Group> {
    if sites.is_empty()
        || h.entry_bc_pc != 0
        || h.has_exc_handlers
        || std::env::var_os("IBEX_JIT_NO_ADD_GROUP").is_some()
        || std::env::var_os("IBEX_JIT_NO_RECORD_ADD").is_some()
    {
        return Vec::new();
    }
    let mut groups = Vec::new();
    for b in &h.blocks {
        for (i, id) in b.insts.iter().enumerate() {
            let op = &h.insts[id.0 as usize];
            if !op.dead
                && let HirOp::PutById { obj, .. } = op.op
                && sites.iter().any(|s| {
                    s.result == obj
                        && matches!(
                            s.kind,
                            Kind::Forwarded(Plan {
                                inputs: Inputs::Child(_),
                                ..
                            })
                        )
                })
                && let Some(g) = group(vm, module, h, &b.insts[i..])
            {
                groups.push(g);
            }
        }
    }
    groups
}

fn group(vm: &Vm, module: u32, h: &HirFunction, ids: &[InstId]) -> Option<Group> {
    let get = |i: usize| -> Option<&HirInst> {
        let inst = &h.insts[ids.get(i)?.0 as usize];
        (!inst.dead).then_some(inst)
    };
    let start = get(0)?;
    let HirOp::PutById {
        obj, val: first, ..
    } = start.op
    else {
        return None;
    };
    let second = get(1)?;
    let (tail, next, third) = match second.op {
        HirOp::ConstTagged(bits @ (VAL_ETAG_TRUE | VAL_ETAG_FALSE)) => {
            if !matches!(get(2)?.op,HirOp::PutById{val,..} if val==second.val) {
                return None;
            }
            (Tail::Boolean(bits), 2, None)
        }
        HirOp::GuardObjShape {
            val: source,
            shape_id: shape,
            min_inline_cap,
            ..
        } if min_inline_cap <= 4 && !h.overflow_caps.contains_key(&shape) => {
            let HirOp::LoadObjSlot {
                obj: guard,
                slot: field,
            } = get(2)?.op
            else {
                return None;
            };
            let HirOp::PutById { val, .. } = get(3)?.op else {
                return None;
            };
            let HirOp::PutById { val: number, .. } = get(4)?.op else {
                return None;
            };
            if guard != second.val
                || field >= min_inline_cap
                || val != get(2)?.val
                || !matches!(h.inst(number).op, HirOp::BoxF64(_))
                || std::env::var_os("IBEX_JIT_NO_ADD_BOX").is_some()
            {
                return None;
            }
            (
                Tail::Fields {
                    source,
                    shape,
                    field,
                    number,
                },
                3,
                Some(4),
            )
        }
        _ => return None,
    };
    let m = vm.modules.get(module as usize)?;
    let pics = m.ics_storage.get(h.fn_id as usize)?;
    // No instruction outside the adjacent group can contribute a shape
    // fact. In particular a call can expose the receiver or change a setter.
    let write = |i| {
        let HirOp::PutById {
            obj: receiver,
            atom,
            ic,
            ..
        } = get(i)?.op
        else {
            return None;
        };
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let e = pics.get(ic as usize)?.entries[0];
        if receiver != obj || e.slot >= 12 {
            return None;
        }
        Some((ic, e, transition(vm, key, e)?))
    };
    let (ic, first_add, proto) = write(0)?;
    let (next_ic, second_add, p) = write(next)?;
    if next_ic == ic || second_add.shape_id != first_add.aux_u32 || proto != p {
        return None;
    }
    let to = if let Some(i) = third {
        let (third_ic, last_add, p) = write(i)?;
        if [ic, next_ic].contains(&third_ic)
            || last_add.shape_id != second_add.aux_u32
            || proto != p
        {
            return None;
        }
        last_add.aux_u32
    } else {
        second_add.aux_u32
    };
    Some(Group {
        start: start.id,
        obj,
        first,
        from: first_add.shape_id,
        to,
        proto,
        slot: first_add.slot as u16,
        tail,
        epoch: vm.state.proto_mutation_epoch,
    })
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn try_additions(
        &mut self,
        ids: &[InstId],
    ) -> Result<Option<usize>, String> {
        let Some(g) = self
            .lir
            .record_additions
            .iter()
            .find(|g| g.start == ids[0])
            .copied()
        else {
            return Ok(None);
        };
        let normal = |v: ValId| {
            !matches!(
                self.lir.val_loc[v.0 as usize],
                Loc::None | Loc::RematUpval(_)
            )
        };
        if self.buf.parent_slot.is_some()
            || self.scan_factory.is_some()
            || !normal(g.first)
            || !normal(g.obj)
            || matches!(g.tail,Tail::Fields{source,number,..} if !normal(source)||!normal(number))
        {
            return Ok(None);
        }
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        // The exact low header rejects frozen, non-extensible and
        // prototype cells. The nursery check covers every write barrier.
        self.load_record_object(g.obj, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR2, SCR0);
        a.mov_ri64(
            SCR1,
            (u64::from(g.from) << 32) | (12 << 16) | u64::from(CELL_OBJECT),
        );
        a.cmp_rm_sib(true, SCR1, R_CAGE, SCR2, 0);
        a.jcc(Cc::Ne, miss);
        a.sub_rm32(SCR0, R_VM, VM_OFF_NURSERY_START as i32);
        a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.jcc(Cc::Ae, miss);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, g.epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, g.proto as i32);
        a.jcc(Cc::Ne, miss);
        self.load_record_object(g.first, miss);
        let mut a = X64Asm::new(&mut self.buf);
        let slot = OBJ_OFF_SLOTS as i32 + 4 * i32::from(g.slot);
        // Each arm reserves every resource before its first mutation.
        let n = match g.tail {
            Tail::Boolean(bits) => {
                a.mov_mr32_sib(R_CAGE, SCR2, 1, slot, SCR0);
                let bit = if bits == VAL_ETAG_TRUE {
                    SmallValue::TRUE
                } else {
                    SmallValue::FALSE
                };
                a.mov_ri32(SCR1, bit.0 as i32);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, slot + 4, SCR1);
                3
            }
            Tail::Fields {
                source,
                shape,
                field,
                number,
            } => {
                // Read the second object before committing the first write.
                // Exclude aliases and retain the payload across numeric packing.
                a.movq_xmm_gpr(F_SCR1, SCR0);
                self.load_record_object(source, miss);
                let mut a = X64Asm::new(&mut self.buf);
                a.cmp32_rr(SCR0, SCR2);
                a.jcc(Cc::E, miss);
                crate::arch::x86_64_slots::global::small_record(&mut a, SCR0, SCR1, shape, miss);
                a.mov_rm32_sib(
                    Rdi,
                    R_CAGE,
                    SCR0,
                    1,
                    OBJ_OFF_SLOTS as i32 + 4 * i32::from(field),
                );
                a.test32_rr(Rdi, Rdi);
                a.jcc(Cc::E, miss);
                a.test32_ri(Rdi, SV_TAG_MASK);
                a.jcc(Cc::Ne, miss);
                self.load_gp(SCR0, number);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rr(SCR3, SCR0);
                guard_box(&mut a, miss);
                a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
                a.jcc(Cc::Ne, miss);
                box_new_field(&mut a, miss);
                a.movq_gpr_xmm(SCR0, F_SCR1);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, slot, SCR0);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, slot + 4, Rdi);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, slot + 8, SCR3);
                5
            }
        };
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri32(SCR1, g.to as i32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR1);
        // Preserve the original HIR locations in definition order. They
        // can still be live in a later deoptimization snapshot.
        let output = self.hir.insts[ids[1].0 as usize].val;
        match g.tail {
            Tail::Boolean(bits) => {
                a.mov_ri64(SCR0, bits);
                self.store_gp(output, SCR0);
            }
            Tail::Fields { source, .. } => {
                self.load_gp(SCR0, source);
                self.store_gp(output, SCR0);
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
                a.or_rr(SCR0, Rdi);
                self.store_gp(self.hir.insts[ids[2].0 as usize].val, SCR0);
            }
        }
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(miss);
        // Replay at the first store, including any inherited setter.
        for id in &ids[..n] {
            let inst = &self.hir.insts[id.0 as usize];
            if let HirOp::PutById {
                obj,
                val,
                atom,
                ic,
                deopt,
            } = inst.op
            {
                let end = self.buf.new_label();
                self.ordinary_put(obj, val, atom, ic, deopt, end);
            } else {
                self.emit_inst(inst)?;
            }
        }
        self.buf.bind(done);
        Ok(Some(n))
    }
}
