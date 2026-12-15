//! @ref LLP 0032.003#2.1 — continue through singleton records that both scans skip.
use super::*;
use crate::lir::Loc;

#[derive(Clone, Copy, Debug)]
pub(super) struct Pop {
    id: ValId,
    method: ObjectSlot,
    pub(super) regs: u16,
    field: ObjectSlot,
}
pub(super) fn find(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    output: ValId,
    field: ObjectSlot,
) -> Option<Pop> {
    if std::env::var_os("IBEX_JIT_NO_SCAN_DRAIN").is_some() {
        return None;
    }
    h.insts.iter().filter(|i| !i.dead).find_map(|i| {
        let CallProp {
            obj, ic, ref args, ..
        } = i.op
        else {
            return None;
        };
        if obj != output || !args.is_empty() {
            return None;
        }
        let id = method_for_shape(vm, module, h.fn_id, ic, field.shape)?;
        let Arm {
            first,
            leaf: Leaf::Pop(method),
            regs,
            ..
        } = arm(vm, module, id, field.shape)?
        else {
            return None;
        };
        (first == field).then_some(Pop {
            id: i.val,
            method,
            regs,
            field,
        })
    })
}

pub(super) struct Drain {
    pub(super) pop: Pop,
    queue: u16,
}

impl Drain {
    pub(super) fn select(e: &X64Emitter<'_>, p: &Plan, bi: usize) -> Option<Self> {
        let h = e.hir;
        let step = e
            .lir
            .loop_methods
            .iter()
            .filter_map(|s| s.step.as_deref())
            .find(|s| s.method.epoch == p.epoch && s.pop.is_some_and(|pop| pop.id == p.pop))?;
        let pop = step.pop?;
        let Loc::RootSlot(queue) = e.lir.val_loc[step.output.0 as usize] else {
            return None;
        };
        let b = &h.blocks[p.exit];
        let head = crate::arch::x86_64_ring::forward(&mut live(h, b), b, &[])?;
        let head = &h.blocks[head];
        let body = &h.blocks[bi];
        let Terminator::Branch {
            cond,
            then_bb,
            then_backedge: true,
            ..
        } = head.term
        else {
            return None;
        };
        let ins = live(h, head).collect::<Vec<_>>();
        let [epoch, guard, data, array, len, number, size, cmp] = &ins[..] else {
            return None;
        };
        // No value computed by the queue header, pop or scans may be
        // needed on the next exit, including through a recovery map.
        if !b.params.is_empty()
            || !head.params.is_empty()
            || then_bb.0 as usize != bi
            || live(h, body).count() != 1
            || body.params.iter().any(|v| {
                e.val_inst_deopt_uses[v.0 as usize] != 0 || e.val_term_uses[v.0 as usize] != 0
            })
            || e.lir.block_live_in[p.exit].iter().any(|&v| {
                !e.lir.block_live_in[bi].contains(&v)
                    || (!matches!(e.lir.val_loc[v.0 as usize], Loc::RootSlot(_))
                        && !matches!(h.inst(v).op, ConstI32(_) | ConstF64(_)))
            })
            || !matches!(epoch.op,GuardProtoEpoch{expected,..} if expected==p.epoch)
            || !matches!(guard.op,GuardObjShape{val,shape_id,min_inline_cap,..} if val==step.output && shape_id==pop.field.shape && pop.field.slot.checked_add(1)==Some(min_inline_cap))
            || h.overflow_caps.contains_key(&pop.field.shape)
            || !matches!(data.op,LoadObjSlot{obj,slot} if obj==guard.val && slot==pop.field.slot)
            || !matches!(array.op,GuardPackedValuesArr{val,..} if val==data.val)
            || !matches!(len.op,ArrOrTaLen(val) if val==array.val)
            || !matches!(number.op,I32ToF64(v) if v==len.val)
            || !matches!(size.op, ChargeCallFuel { count: 1, .. })
            || cmp.val != cond
            || !matches!(cmp.op,F64Cmp{op:CmpOp::Gt,a,b} if a==number.val && matches!(h.inst(b).op,ConstF64(0)))
        {
            return None;
        }
        Some(Self { pop, queue })
    }
    pub(super) fn emit(&self, a: &mut X64Asm<'_>, p: &Plan, equal: bool) {
        #[cfg(test)]
        super::DRAIN.set(true);
        // Only the queue changes. Keep the predicate's live right operand
        // in RCX, the queue in R8, its backing in R9 and length in R10.
        let miss = a.buf.new_label();
        let step = a.buf.new_label();
        for r in [R8, R9, R10, Rcx] {
            a.push(r);
        }
        a.mov32_rr(Rcx, SCR3);
        a.mov_rm64(
            SCR0,
            crate::arch::x86_64::R_ROOTS,
            i32::from(self.queue) * 8,
        );
        forward::untag_object(a, miss);
        self.pop.field.read(a, miss);
        forward::loaded_array_prototype(a, miss);
        a.mov32_rr(R8, SCR0);
        a.mov32_rr(SCR0, SCR2);
        self.pop.method.read(a, miss);
        crate::arch::x86_64_call::guard_known_native(a, BuiltinId::ArrayPop as u32, miss);
        let packed = i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16);
        a.cmp32_mi_sib(R_CAGE, R8, 0, packed);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(R10, R_CAGE, R8, 1, 4);
        a.cmp32_ri(R10, 0);
        a.jcc(Cc::Le, miss);
        a.mov_rm32_sib(R9, R_CAGE, R8, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(R9, R9);
        a.jcc(Cc::E, miss);
        a.add_rr(R9, R_CAGE);
        a.cmp_rm32(R10, R9, SVA_OFF_LEN as i32);
        a.jcc(Cc::Ne, miss);
        // @ref LLP 0032.003#2.1 — the singleton proof excludes this
        // backing. No successful step can observe either queue length.
        // On any miss R10 still counts the first unprocessed element.
        let batch = filter_facts();
        let end = if batch { a.buf.new_label() } else { miss };
        if batch {
            a.push(Gpr::Rbx);
            a.mov_rm32(Gpr::Rbx, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        }
        a.buf.bind(step);
        if batch {
            a.cmp32_ri(Gpr::Rbx, 12);
        } else {
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 12);
        }
        a.jcc(Cc::Be, end);
        if batch {
            a.mov_rm32_sib(SCR0, R9, R10, 4, SVA_OFF_DATA as i32 - 4);
        } else {
            a.sub_ri32(R10, 1);
            a.mov_rm32_sib(SCR0, R9, R10, 4, SVA_OFF_DATA as i32);
        }
        object(a, SCR0, end);
        p.singleton(a, end, Some(R9), batch);
        if !batch {
            a.cmp32_rr(SCR2, Rdi);
            a.jcc(Cc::Ne, end);
        }
        a.cmp32_rr(SCR3, Rcx);
        a.jcc(if equal { Cc::Ne } else { Cc::E }, end);
        if batch {
            a.sub_ri32(R10, 1);
        }
        a.mov_ri32(SCR0, SV_EMPTY_BITS as i32);
        a.mov_mr32_sib(R9, R10, 4, SVA_OFF_DATA as i32, SCR0);
        if batch {
            a.sub_ri32(Gpr::Rbx, 12);
            a.test32_rr(R10, R10);
            a.jcc(Cc::Ne, step);
            a.buf.bind(end);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Gpr::Rbx);
            a.pop(Gpr::Rbx);
        }
        a.mov_mr32(R9, SVA_OFF_LEN as i32, R10);
        a.mov_mr32_sib(R_CAGE, R8, 1, 4, R10);
        if !batch {
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.sub_ri32(SCR0, 12);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.test32_rr(R10, R10);
            a.jcc(Cc::Ne, step);
        }
        a.buf.bind(miss);
        for r in [Rcx, R10, R9, R8] {
            a.pop(r);
        }
    }
}
