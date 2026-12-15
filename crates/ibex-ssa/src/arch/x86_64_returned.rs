//! Checked small-integer writes to a selected record immediately before return.
#[cfg(test)]
mod tests;

use super::Label;
use super::x86_64::{R_CAGE, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use super::x86_64_call::check_tag;
use super::x86_64_enc::{Cc, X64Asm};
use crate::abi::*;
use crate::hir::{HirFunction, HirOp, Terminator, ValId};
use ibex_heap::{CellHeader, CellKind};
use ibex_vm::Vm;
use ibex_vm::shape::{PROP_ACCESSOR, PROP_DEFAULT, PROP_WRITABLE};

#[derive(Clone, Copy, Debug)]
struct Case {
    from: u32,
    to: u32,
    slot: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    obj: ValId,
    val: ValId,
    atom: u16,
    ic: u8,
    deopt: u32,
    proto: u32,
    epoch: u32,
    cases: Vec<Case>,
}

// @ref LLP 0032.002#2.3 — retain shape IDs and the mutation epoch, never a heap address.
fn prototype_shape(vm: &Vm, mut from: u32, key: u32) -> Option<u32> {
    for _ in 0..=ibex_vm::shape::DICT_PROPERTY_THRESHOLD {
        let parent = vm.shapes.get(from).parent;
        if parent == 0 {
            let ptr = vm.roots.proto_root_shapes.iter().find(|p| p.1 == from)?.0;
            if ptr.is_null() {
                return None;
            }
            // SAFETY: this is a rooted prototype and selection cannot enter JS or collect.
            let h = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<CellHeader>() };
            if h.kind() != Some(CellKind::Object)
                || h.extra == 0
                || !vm.shapes.is_valid_id(h.extra)
                || vm.shapes.is_dict(h.extra)
            {
                return None;
            }
            if h.is_frozen_cell() || vm.shapes.is_frozen(h.extra) {
                return None;
            }
            let prop = vm.shapes.lookup(h.extra, key)?;
            return (prop.attrs & (PROP_WRITABLE | PROP_ACCESSOR) == PROP_WRITABLE)
                .then_some(h.extra);
        }
        from = parent;
    }
    None
}

// @ref LLP 0032.002#2.3 — the live cache samples a transition. Recheck
// the key and both layouts independently, even if a cache index repeats.
pub(super) fn transition(vm: &Vm, key: u32, e: ibex_vm::abi::PicEntry) -> Option<u32> {
    if key == u32::MAX
        || key == vm.wk.proto_key
        || key == vm.wk.length
        || ibex_vm::descriptor::parse_array_index_str(vm.roots.atoms.get_str(key)).is_some()
    {
        return None;
    }
    if e.kind_epoch
        != ibex_vm::abi::PicEntry::pack_kind_epoch(C_PIC_ADD_INLINE, vm.state.proto_epoch)
        || e.shape_id == 0
        || e.aux_u32 == 0
        || e.slot >= u32::from(u16::MAX)
        || !vm.shapes.is_valid_id(e.shape_id)
        || !vm.shapes.is_valid_id(e.aux_u32)
    {
        return None;
    }
    let from = vm.shapes.get(e.shape_id);
    let to = vm.shapes.get(e.aux_u32);
    if from.flags != 0
        || to.flags != 0
        || from.prop_count != e.slot
        || to.parent != e.shape_id
        || to.slot != e.slot
        || to.key != key
        || to.attrs != PROP_DEFAULT
        || to.prop_count != e.slot + 1
        || vm.shapes.lookup(e.shape_id, key).is_some()
    {
        return None;
    }
    prototype_shape(vm, e.shape_id, key)
}

pub(crate) fn select(vm: &Vm, module: u32, h: &HirFunction) -> Option<Plan> {
    if h.entry_bc_pc != 0 || std::env::var_os("IBEX_JIT_NO_RETURNED_SMI_ADD").is_some() {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    for b in &h.blocks {
        let Terminator::Return(returned) = b.term else {
            continue;
        };
        let Some(i) = b
            .insts
            .iter()
            .rev()
            .map(|id| &h.insts[id.0 as usize])
            .find(|i| !i.dead)
        else {
            continue;
        };
        let HirOp::PutById {
            obj,
            val,
            atom,
            ic,
            deopt,
        } = i.op
        else {
            continue;
        };
        if obj != returned || !matches!(h.inst(obj).op, HirOp::BlockParam { .. }) {
            continue;
        }
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let pic = m.ics_storage.get(h.fn_id as usize)?.get(ic as usize)?;
        let mut cases = Vec::new();
        let mut proto = None;
        for e in pic.entries {
            let Some(shape) = transition(vm, key, e) else {
                continue;
            };
            if proto.is_some_and(|p| p != shape) {
                continue;
            }
            proto = Some(shape);
            cases.push(Case {
                from: e.shape_id,
                to: e.aux_u32,
                slot: e.slot as u16,
            });
        }
        if let Some(proto) = proto {
            return Some(Plan {
                obj,
                val,
                atom,
                ic,
                deopt,
                proto,
                epoch: vm.state.proto_mutation_epoch,
                cases,
            });
        }
    }
    None
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn returned_smi_add(
        &mut self,
        obj: ValId,
        val: ValId,
        atom: u16,
        ic: u8,
        deopt: u32,
        done: Label,
    ) {
        // Match the exact store. Distinct writes can share operands and a cache index.
        let Some(plan) = self
            .lir
            .returned_smi_add
            .as_ref()
            .filter(|p| (p.obj, p.val, p.atom, p.ic, p.deopt) == (obj, val, atom, ic, deopt))
        else {
            return;
        };
        let Some(last_slot) = plan.cases.iter().map(|case| case.slot).max() else {
            return;
        };
        let miss = self.buf.new_label();
        self.load_gp(SCR0, obj);
        let mut a = X64Asm::new(&mut self.buf);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        a.movzx_rm16_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.cmp32_ri(SCR1, i32::from(CELL_OBJECT));
        a.jcc(Cc::Ne, miss);
        a.movzx_rm16_sib(SCR1, R_CAGE, SCR2, 1, 2);
        a.cmp32_ri(SCR1, i32::from(last_slot));
        a.jcc(Cc::Be, miss);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, plan.epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, plan.proto as i32);
        a.jcc(Cc::Ne, miss);
        self.load_gp(SCR0, val);
        let mut a = X64Asm::new(&mut self.buf);
        super::x86_64_vm_stubs::pack_number(&mut a, SCR3, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
        for c in &plan.cases {
            let next = a.buf.new_label();
            a.cmp32_ri(SCR1, c.from as i32);
            a.jcc(Cc::Ne, next);
            a.mov_mr32_sib(
                R_CAGE,
                SCR2,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(c.slot),
                SCR3,
            );
            a.mov_ri32(SCR0, c.to as i32);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR0);
            a.jmp(done);
            a.buf.bind(next);
        }
        a.buf.bind(miss);
    }
}
