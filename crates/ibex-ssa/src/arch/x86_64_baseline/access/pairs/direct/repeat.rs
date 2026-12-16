//! @ref LLP 0032.002#2.2 — reuse a live child on a returned-receiver backedge.
use super::*;
use crate::arch::x86_64_method::{fill_unused, traversal};
use crate::arch::x86_64_ring::live;

#[derive(Debug, Clone)]
pub(in crate::arch) struct Repeat {
    pub(super) argument: ValId,
    pub(super) receiver: ValId,
    parent: i32,
    post: i32,
    dst: u8,
    path: traversal::Path,
}

pub(super) fn select(vm: &Vm, module: u32, h: &HirFunction, l: &LirFunction) -> Option<Repeat> {
    if std::env::var_os("IBEX_JIT_NO_RESULT_CHAIN").is_some()
        || h.has_exc_handlers
        || !h.blocks.first()?.preds.is_empty()
        || l.num_root_slots > 16
        || crate::arch::x86_64_stubs::ta_cache_plan(h, l).reserved()
    {
        return None;
    }
    let mut entry = live(h, h.blocks.first()?);
    let argument = entry.next()?;
    let receiver = entry.next()?;
    let first = entry.next()?;
    if !matches!(argument.op, HirOp::EntryReg(0))
        || !matches!(receiver.op, HirOp::LoadThis)
        || !matches!(&first.op,HirOp::CallProp{obj,args,..} if *obj==receiver.val && args.as_slice()==[argument.val])
        || !matches!(l.val_loc[argument.val.0 as usize], Loc::RootSlot(1))
        || !matches!(l.val_loc[receiver.val.0 as usize], Loc::RootSlot(0))
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let f = v.function_meta(h.fn_id)?;
    if f.flags != 0 || f.num_params != 1 || f.num_upvalues != 0 || f.exc_count != 0 {
        return None;
    }
    // Resolve only the first matching repeated call. Its PIC may be
    // populated even if the child became hot before its caller.
    m.funcs.iter().enumerate().find_map(|(id, exec)| {
        if exec.flags != 0 || exec.aot_fn.is_some() || exec.code.is_null() {
            return None;
        }
        let meta = v.function_meta(id as u32)?;
        if meta.code_len > 64 || meta.exc_count != 0 {
            return None;
        }
        let decoded = decode_all(v.function_code(&meta)?).ok()?;
        let [_, back] = traversal::candidate(&decoded)?;
        let [.., again, branch, _] = &decoded[..] else {
            return None;
        };
        let Op::CallProp1 { atom, dst, .. } = again.op else {
            return None;
        };
        let pic = m.ics_storage.get(id)?.get(back as usize)?;
        let key = *m.mod_str_atoms.get(atom as usize)?;
        let path = traversal::plan(vm, module, first.val, key, pic, true, 1)?;
        if path.method.id != h.fn_id {
            return None;
        }
        let parent = i32::try_from(id.checked_mul(SIZE_FUNC_EXEC_META)?).ok()?;
        parent.checked_add(SIZE_FUNC_EXEC_META as i32)?;
        Some(Repeat {
            argument: argument.val,
            receiver: receiver.val,
            parent,
            post: branch.pc as i32,
            dst,
            path,
        })
    })
}

impl Repeat {
    pub(super) fn stable(&self, first_call: ValId, shapes: [u32; 2]) -> bool {
        first_call == self.path.method.result && self.path.stable_slot(shapes)
    }

    pub(super) fn emit(&self, e: &mut X64Emitter<'_>, old: ValId, again: Label) {
        #[cfg(test)]
        super::EMITTED_REPEAT.set(true);
        let miss = e.buf.new_label();
        e.load_gp(SCR0, old);
        let mut a = X64Asm::new(&mut e.buf);
        // Return paths other than a live one-argument repeat call stand alone.
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        let p = &self.path.method;
        let fast = a.buf.new_label();
        a.mov_rm32(SCR1, Gpr::Rbp, PROTOTYPE);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 10);
        a.jcc(Cc::Be, miss);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, OBJ_OFF_PROTO as i32);
        // Zero cannot be a holder, and one denotes the fresh-entry path.
        a.cmp32_ri(SCR3, 1);
        a.jcc(Cc::Be, miss);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::E, fast);
        // The holder could change on a different direct prototype. Recheck
        // the complete path and caller before installing a fresh proof.
        let section = a.buf.active;
        let cold = a.buf.new_label();
        a.jmp(cold);
        a.buf.set_section(crate::arch::Section::Far);
        a.buf.bind(cold);
        a.cmp_rm64(R_FP, R_VM, VM_OFF_FP as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        p.check_entry(&mut a, miss, 0);
        a.lea_rip_label(SCR2, e.repeat_entry.unwrap());
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR2, R_VM, VM_OFF_FUNCS as i32);
        a.mov_rm64(SCR1, SCR2, self.parent + FM_OFF_CODE as i32);
        a.lea(SCR1, SCR1, self.post);
        a.cmp_rm64(SCR1, R_FP, FP_OFF_SAVED_IP as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR1, SCR2, self.parent + FM_OFF_ICS as i32);
        a.cmp_rm64(SCR1, R_FP, FP_OFF_SAVED_ICS as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp_rm64(
            R_FP,
            R_VM,
            core::mem::offset_of!(ibex_vm::abi::VmState, entry_fp) as i32,
        );
        a.jcc(Cc::Be, miss);
        for (off, value) in [
            (FP_OFF_ARGC, 1),
            (FP_OFF_MOD_ID, p.module as i32),
            (
                FP_OFF_NUM_REGS,
                i32::from(p.regs) | (i32::from(self.dst) << 16),
            ),
        ] {
            a.cmp32_mi(R_FP, off as i32, value);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_mr32(Gpr::Rbp, PROTOTYPE, SCR3);
        self.path.guard(&mut a, miss);
        a.cmp_rm64(Gpr::Rdi, R_FP, FP_OFF_CLOSURE as i32);
        a.jcc(Cc::Ne, miss);
        a.jmp(fast);
        a.buf.set_section(section);
        a.buf.bind(fast);
        // The current activation and argument are still live. The call site,
        // frame sizes, root count, closure and continuation are identical.
        // Restore the entry state before any new exit becomes possible.
        e.load_gp(SCR0, old);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_mr64(R_FP, FP_OFF_THIS_VAL as i32, SCR0);
        // No guest register was written on this path. Clear only the
        // transient roots, as at ordinary entry.
        a.mov_rr(SCR3, crate::arch::x86_64::R_ROOTS);
        fill_unused(&mut a, 2, e.lir.num_root_slots, SCR1);
        e.store_gp(self.receiver, SCR0);
        let mut a = X64Asm::new(&mut e.buf);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_rm32(Gpr::Rdi, Gpr::Rbp, PACKED);
        a.jmp(again);
        a.buf.bind(miss);
    }
}
