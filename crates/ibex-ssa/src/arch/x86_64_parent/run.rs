//! @ref LLP 0032.002#2.1 — reuse the stable part of a paid constructor visit.
//! The bitset belongs to one native activation. Block zero initializes it,
//! including when the loop executes no iterations. A closed span has one
//! backward edge and no predecessor outside the span except block zero.
//! Select only the ordinary scalar path through those blocks.
use crate::arch::x86_64::{SCR0, SCR1, X64Emitter};
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm};
use crate::hir::{HirOp, ValId};
use ibex_vm::jit_rt::JitHelperId;

// The mixed header ends at +32. The remaining 16 bytes hold the
// mixed member, unsigned suffix payload and full numeric key. Each
// subsequent read uses a word and one mask bit starting at bit 17.
const READS: u8 = 12;
// Bits 29 and 30 guard two ParentProof records below the run mask.
const _: () = assert!(17 + READS <= 29);
fn proof_bytes() -> i32 {
    if super::append_facts() { 48 } else { 32 }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn parent_span(&mut self) {
        use HirOp::*;
        let h = self.hir;
        let Some((header, end)) = h.blocks.iter().skip(1).find_map(|b| {
            if b.preds.len() != 2 || b.preds[0].0 != 0 || b.preds[1].0 < b.id.0 {
                return None;
            }
            Some((b.id.0, b.preds[1].0 as usize))
        }) else {
            return;
        };
        if !(1..=16).contains(&end)
            || h.has_exc_handlers
            || h.entry_bc_pc != 0
            || !h.blocks[0].preds.is_empty()
            || h.guarded_method_update
            || self.lir.predicate.is_some()
            || self.lir.update.is_some()
            || self.lir.selected_stores.is_some()
            || self.lir.direct_step.is_some()
            || self.lir.field_choices.is_some()
            || self.lir.forward.is_some()
            || self.lir.conditional.is_some()
            || !self.lir.loop_methods.is_empty()
            || !self.lir.record_chains.is_empty()
            || self.lir.pairs.iter().any(|p| p.forwards_constructor())
            || std::env::var_os("IBEX_JIT_NO_PARENT_RUN").is_some()
        {
            return;
        }
        // Inline constructors can only initialize fresh objects here. A
        // checked append can only write packed elements and lengths. Every
        // fallback must go through a call that consumes the mask or exits.
        let mut ctor = false;
        for b in &h.blocks[1..=end] {
            if b.preds
                .iter()
                .any(|id| id.0 >= b.id.0 && !(b.id.0 == header && id.0 as usize == end))
            {
                return;
            }
            for id in &b.insts {
                let i = &h.insts[id.0 as usize];
                if i.dead {
                    continue;
                }
                match &i.op {
                    ConstF64(_)
                    | ConstTagged(_)
                    | ConstI32(_)
                    | I32ToF64(_)
                    | I32Cmp { .. }
                    | I32Bin { .. }
                    | BoxF64(_)
                    | F64Cmp { .. }
                    | F64Bin { .. }
                    | TaggedIsNullish(_)
                    | TaggedAdd { .. }
                    | GuardObjShape { .. }
                    | LoadObjSlot { .. }
                    | LoadObjOverflowSlot { .. }
                    | LoadGlobal
                    | FuelCheck { .. } => {}
                    Construct { args, .. } => ctor |= args.len() >= 2,
                    CallProp { args, .. }
                        if args.len() == 1
                            && self
                                .lir
                                .methods
                                .iter()
                                .any(|m| m.result == i.val && m.append.is_some())
                            && self
                                .lir
                                .methods
                                .iter()
                                .all(|m| m.result != i.val || m.append.is_some()) => {}
                    _ => return,
                }
            }
        }
        if ctor {
            self.buf.parent_end = end;
            self.frame_bytes += 16;
            self.buf.parent_entry = std::env::var_os("IBEX_JIT_NO_PARENT_ENTRY").is_none();
            if self.buf.parent_entry {
                self.frame_bytes += proof_bytes();
            }
            // @ref LLP 0032.002#2.1 — the first 16 bytes hold the mask,
            // closure offset and parent prototype. Reserve another two
            // words for the child header, keeping stack alignment.
            if self.buf.chain_lookups && self.lir.pairs.iter().any(|p| p.mixed()) {
                self.frame_bytes += 32;
                if self.buf.loop_records {
                    self.frame_bytes += 8 * i32::from(READS);
                }
            }
        }
    }

    pub(in crate::arch) fn parent_block(&mut self, bi: usize) {
        self.buf.parent_slot = None;
        let end = self.buf.parent_end;
        if end == 0 {
            return;
        }
        // push_frame saves five words below Rbp. Keep the mask and
        // mixed header offsets stable, with the optional proofs below.
        let extra = if self.buf.parent_entry {
            proof_bytes()
        } else {
            0
        };
        let slot = -40 - self.frame_bytes + extra;
        if bi == 0 {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri32(Gpr::R11, 0);
            a.mov_mr32(Gpr::Rbp, slot, Gpr::R11);
            if a.buf.loop_records && a.buf.chain_lookups && self.lir.pairs.iter().any(|p| p.mixed())
            {
                // Initial numeric key +0. The unsigned decimal payload is zero too.
                a.mov_mr32(Gpr::Rbp, slot + 36, Gpr::R11);
                a.mov_mr64(Gpr::Rbp, slot + 40, Gpr::R11);
            }
        } else if bi <= end {
            self.buf.parent_slot = Some(slot);
        }
    }

    pub(in crate::arch) fn parent_construct(&mut self) -> i32 {
        // The helper consumes the mask before doing any work. A completed
        // private visit alone can restore it and add the successful row.
        if let Some(slot) = self.buf.parent_slot.take() {
            self.emit_call_helper(if self.buf.parent_entry {
                JitHelperId::ParentEntry
            } else {
                JitHelperId::ParentRun
            });
            self.buf.parent_slot = Some(slot);
            16
        } else {
            self.emit_call_helper(JitHelperId::CompactConstruct);
            0
        }
    }
}

impl<'a> X64Emitter<'a> {
    // @ref LLP 0032.002#2.1 — reuse a direct global guard or
    // overflow read. The closed span and paid visits cannot change
    // the global layout or write overflow slots. Assign each emitted
    // read a private word and publish it only on the ordinary hit.
    pub(in crate::arch) fn parent_read(
        &mut self,
        dst: ValId,
    ) -> Option<impl FnOnce(&mut Self) + use<'a>> {
        let slot = self.buf.parent_slot?;
        if !self.buf.loop_records
            || !self.buf.chain_lookups
            || !self.lir.pairs.iter().any(|p| p.mixed())
            || self.prefer_record_inputs()
        {
            return None;
        }
        let h = self.hir;
        let global = |val: ValId| matches!(h.inst(val).op, HirOp::LoadGlobal);
        let direct = |op: &HirOp| match *op {
            HirOp::GuardObjShape { val, .. } => global(val),
            HirOp::LoadObjOverflowSlot { obj, .. } => {
                matches!(h.inst(obj).op,HirOp::GuardObjShape{val,..} if global(val))
            }
            _ => false,
        };
        if !direct(&h.inst(dst).op) {
            return None;
        }
        let index = self.buf.parent_reads;
        if index >= READS {
            return None;
        }
        self.buf.parent_reads += 1;
        let bit = 1 << (17 + index);
        let at = slot + 48 + 8 * i32::from(index);
        let a = &mut X64Asm::new(&mut self.buf);
        let read = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm32(SCR1, Gpr::Rbp, slot);
        a.test32_ri(SCR1, bit);
        a.jcc(Cc::E, read);
        a.mov_rm64(SCR0, Gpr::Rbp, at);
        a.jmp(done);
        a.buf.bind(read);
        Some(move |e: &mut Self| {
            let a = &mut X64Asm::new(&mut e.buf);
            a.mov_mr64(Gpr::Rbp, at, SCR0);
            a.mov_rm32(SCR1, Gpr::Rbp, slot);
            a.or32_ri(SCR1, bit);
            a.mov_mr32(Gpr::Rbp, slot, SCR1);
            a.buf.bind(done);
        })
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.1 — only the checked global and its overflow
    // members are stable. Never cross an intervening operation, even one
    // which would invalidate the mask on its own fallback.
    pub(in crate::arch) fn parent_group(
        &mut self,
        ids: &[crate::hir::InstId],
    ) -> Result<Option<usize>, String> {
        use HirOp::*;
        let h = self.hir;
        let index = self.buf.parent_reads;
        if index >= READS
            || !self.buf.loop_records
            || !self.buf.chain_lookups
            || !self.lir.pairs.iter().any(|p| p.mixed())
            || self.prefer_record_inputs()
            || std::env::var_os("IBEX_JIT_NO_LOOP_SIZES").is_some()
        {
            return Ok(None);
        }
        let Some(slot) = self.buf.parent_slot else {
            return Ok(None);
        };
        let first = &h.insts[ids[0].0 as usize];
        let GuardObjShape { val: global, .. } = first.op else {
            return Ok(None);
        };
        if !matches!(h.inst(global).op, LoadGlobal) {
            return Ok(None);
        }
        let mut last = 0;
        let mut values = Vec::new();
        for (i, id) in ids.iter().enumerate().skip(1) {
            let ins = &h.insts[id.0 as usize];
            if ins.dead {
                continue;
            }
            if values.len() == usize::from(READS - index) {
                break;
            }
            match ins.op {
                LoadObjOverflowSlot { obj, .. }
                    if obj == first.val
                        || values.contains(&obj)
                            && matches!(h.inst(obj).op, GuardObjShape { .. }) => {}
                GuardObjShape { val, .. }
                    if values.contains(&val)
                        && matches!(h.inst(val).op, LoadObjOverflowSlot { .. }) => {}
                _ => break,
            }
            values.push(ins.val);
            last = i;
        }
        if values.is_empty() {
            return Ok(None);
        }
        // One bit covers the entire group. The global itself is
        // already live, so it needs no duplicate word on the stack.
        let bit = 1 << (17 + index);
        let at = |i: usize| slot + 48 + 8 * (i32::from(index) + i as i32);
        let a = &mut X64Asm::new(&mut self.buf);
        let read = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_rm32(SCR1, Gpr::Rbp, slot);
        a.test32_ri(SCR1, bit);
        a.jcc(Cc::E, read);
        self.load_gp(SCR0, global);
        self.store_gp(first.val, SCR0);
        for (i, &v) in values.iter().enumerate() {
            X64Asm::new(&mut self.buf).mov_rm64(SCR0, Gpr::Rbp, at(i));
            self.store_gp(v, SCR0);
        }
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(read);
        // Keep the original instructions and their exits on a miss.
        // Suppress individual caches while emitting their shared fill.
        self.buf.parent_reads = READS;
        self.emit_inst(first)?;
        for (i, &v) in values.iter().enumerate() {
            self.emit_inst(h.inst(v))?;
            // Both permitted instructions leave their full result in SCR0.
            X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, at(i), SCR0);
        }
        self.buf.parent_reads = index + values.len() as u8;
        let a = &mut X64Asm::new(&mut self.buf);
        a.mov_rm32(SCR1, Gpr::Rbp, slot);
        a.or32_ri(SCR1, bit);
        a.mov_mr32(Gpr::Rbp, slot, SCR1);
        a.buf.bind(done);
        Ok(Some(1 + last))
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.1 — a closed mixed loop may reuse an append
    // wrapper's prototype lookup and frame reservation on the exact same
    // receiver. Paid visits reject prototype writes. Every guest call,
    // safepoint or publication expires this bit with the ordinary reads.
    pub(in crate::arch) fn repeat_wrapper(
        &mut self,
        p: crate::arch::x86_64_method::Method,
        args: &[ValId],
        miss: crate::arch::Label,
        hit: crate::arch::Label,
    ) -> bool {
        use crate::abi::{VM_OFF_FUEL_BUDGET_LEFT, VM_OFF_PROTO_MUTATION_EPOCH};
        use crate::arch::x86_64::{OFF_TMP_OUT, R_VM};
        let (Some(slot), Some(plan), [arg]) = (self.buf.parent_slot, p.append, args) else {
            return false;
        };
        let i = self.buf.parent_reads;
        if !self.buf.loop_records
            || !self.buf.chain_lookups
            || !self.lir.pairs.iter().any(|p| p.mixed())
            || i >= READS
            || self.buf.active != crate::arch::Section::Hot
            || std::env::var_os("IBEX_JIT_NO_REPEAT_WRAPPER").is_some()
        {
            return false;
        }
        #[cfg(test)]
        super::WRAPPER.set(true);
        self.buf.parent_reads += 1;
        let at = slot + 48 + 8 * i32::from(i);
        let bit = 1 << (17 + i);
        let a = &mut X64Asm::new(&mut self.buf);
        let read = a.buf.new_label();
        let checked = a.buf.new_label();
        a.mov_rm32(SCR1, Gpr::Rbp, slot);
        a.test32_ri(SCR1, bit);
        a.jcc(Cc::E, read);
        a.cmp_rm64(SCR0, Gpr::Rbp, at);
        a.jcc(Cc::Ne, read);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, p.epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);
        a.jmp(checked);
        a.buf.bind(read);
        p.guard(a, miss, true);
        p.prepare(a, miss, None);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_mr64(Gpr::Rbp, at, SCR0);
        a.mov_rm32(SCR1, Gpr::Rbp, slot);
        a.or32_ri(SCR1, bit);
        a.mov_mr32(Gpr::Rbp, slot, SCR1);
        a.buf.bind(checked);
        // Read the live array field, push method and backing every time.
        self.emit_append_call(plan, *arg, p.epoch, miss, hit);
        self.buf.bind(miss);
        true
    }
}
