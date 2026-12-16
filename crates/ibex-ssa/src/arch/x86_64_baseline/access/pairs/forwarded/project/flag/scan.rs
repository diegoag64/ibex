//! @ref LLP 0032.002#2.4 — adjacent false predicates in a packed array scan.
use super::*;
use crate::hir::{IntBinOp, Repr};

// Spare outgoing argument word. Between the checked header and the
// predicate's backedge the six numeric fields end at OFF_TMP_OUT - 56.
// Every path to the call passes the header. A miss clears both words.
const BACKING: i32 = OFF_TMP_OUT - 64;
const LENGTH: i32 = BACKING + 4;

#[derive(Clone, Copy)]
struct Shortcut {
    start: InstId,
    item: ValId,
    call: usize,
    header: usize,
    exit: usize,
    preserve: bool,
}

pub(super) struct Pair {
    pub(super) excluded: Label,
    resume: Label,
    exit: Label,
}

pub(super) struct Scan {
    shortcut: Option<Shortcut>,
    pub(super) reserve_pair: bool,
    owner: ValId,
    slot: ObjectSlot,
    pub(super) excluded: ValId,
    index: ValId,
    // Steps whose scratch slots still hold the right value after
    // substituting the next receiver. Recompute all numeric temporaries.
    pub(super) stable: Vec<bool>,
    receiver: i32,
    resume: Option<Label>,
}

impl Scan {
    pub(super) fn header(&self) -> Option<usize> {
        self.shortcut.map(|s| s.header)
    }

    pub(super) fn unchanged(&self, offset: i32) -> bool {
        self.shortcut.is_some() && self.stable[offset as usize / 8] && offset != self.receiver
    }

    pub(super) fn repeat(&self, e: &mut X64Emitter<'_>, header: usize) {
        e.load_gp(SCR0, self.index);
        X64Asm::new(&mut e.buf).add_ri32(SCR0, 1);
        e.store_gp(self.index, SCR0);
        let mut a = X64Asm::new(&mut e.buf);
        if let Some(resume) = self.resume {
            a.mov_rm32(Rdi, Gpr::Rbp, LENGTH);
            a.test32_rr(Rdi, Rdi);
            a.jcc(Cc::E, e.bb_labels[header]);
            a.mov32_rr(SCR3, SCR0);
            a.mov_rm32(SCR2, Gpr::Rbp, BACKING);
            a.jmp(resume);
        } else {
            a.jmp(e.bb_labels[header]);
        }
    }

    pub(super) fn select(
        e: &X64Emitter<'_>,
        flag: &Flag,
        first: &HirInst,
        arg: ValId,
    ) -> Option<Self> {
        if !flag.optimize || std::env::var_os("IBEX_JIT_NO_FLAG_SCAN").is_some() {
            return None;
        }
        let h = e.hir;
        let latch = &h.blocks[flag.exit];
        let Terminator::Jump {
            target,
            args,
            is_backedge: true,
        } = &latch.term
        else {
            return None;
        };
        let header = &h.blocks[target.0 as usize];
        let (index, carried) = header.params.split_last()?;
        let index = *index;
        let tail = live(h, latch);
        let [increment, poll] = tail.as_slice() else {
            return None;
        };
        if h.val_ty(index).repr != Repr::I32
            || !matches!(increment.op, HirOp::I32Bin { op: IntBinOp::Add, a, b }
                if a == index && matches!(h.inst(b).op, HirOp::ConstI32(1)))
            || !matches!(poll.op, HirOp::FuelCheck { target_pc, .. } if target_pc == header.bc_pc)
            || args.split_last() != Some((&increment.val, latch.params.as_slice()))
        {
            return None;
        }
        let head = live(h, header);
        let [prefix @ .., guard, field, array, len, less] = head.as_slice() else {
            return None;
        };
        let HirOp::GuardObjShape {
            val: owner,
            shape_id: shape,
            min_inline_cap,
            ..
        } = guard.op
        else {
            return None;
        };
        let HirOp::LoadObjSlot { obj, slot } = field.op else {
            return None;
        };
        let Terminator::Branch {
            cond,
            then_bb,
            then_args,
            then_backedge: false,
            else_bb: exit,
            else_args,
            else_backedge,
        } = &header.term
        else {
            return None;
        };
        if prefix
            .iter()
            .any(|i| !matches!(i.op, HirOp::BoxF64(v) if carried.contains(&v)))
            || obj != guard.val
            || slot >= min_inline_cap
            || !matches!(array.op, HirOp::GuardPackedValuesArr { val, .. } if val == field.val)
            || !matches!(len.op, HirOp::ArrOrTaLen(a) if a == array.val)
            || !matches!(less.op, HirOp::I32Cmp { op: CmpOp::Lt, a, b } if (a, b) == (index, len.val))
            || *cond != less.val
            || !then_args.is_empty()
        {
            return None;
        }
        let body = &h.blocks[then_bb.0 as usize];
        let element = live(h, body);
        let [item, test] = element.as_slice() else {
            return None;
        };
        let HirOp::GuardObjectEq {
            a,
            b: excluded,
            neq: true,
            ..
        } = test.op
        else {
            return None;
        };
        let Terminator::Branch {
            cond,
            then_bb,
            then_args,
            then_backedge: false,
            else_bb: skip,
            else_args: unchanged,
            else_backedge: skip_backedge,
        } = &body.term
        else {
            return None;
        };
        if !matches!(item.op, HirOp::LoadPackedValuesElem { arr, idx, .. } if (arr, idx) == (array.val, index))
            || a != item.val
            || *cond != test.val
            || !then_args.is_empty()
            || !body.params.is_empty()
            || body.preds != [header.id]
        {
            return None;
        }
        let call = &h.blocks[then_bb.0 as usize];
        let check = live(h, call);
        let [invoke, _, _] = check.as_slice() else {
            return None;
        };
        if !call.params.is_empty()
            || call.preds != [body.id]
            || invoke.val != first.val
            || !matches!(first.op, HirOp::CallProp { obj, .. } if obj == item.val)
            || !matches!(&call.term, Terminator::Branch { else_args, else_backedge: false, .. } if else_args == carried)
            || ![owner, excluded, arg]
                .iter()
                .all(|&v| matches!(h.inst(v).op, HirOp::EntryReg(_)))
            || ![owner, excluded, index]
                .iter()
                .all(|&v| e.lir.block_live_in[call.id.0 as usize].contains(&v))
        {
            return None;
        }
        // No recovery state or outgoing edge may observe the first
        // receiver in place of the second, even through the latch.
        if head
            .iter()
            .chain(&element)
            .chain(&check)
            .any(|i| e.lir.block_live_in[flag.exit].contains(&i.val))
        {
            return None;
        }
        let mut stable = Vec::new();
        let mut receiver = None;
        for (i, &step) in flag.code.iter().enumerate() {
            let unchanged = match step {
                Step::Global | Step::Argument => true,
                Step::Read(from, ..) => stable[from as usize / 8],
                Step::Construct(ctor) => {
                    if !stable[ctor as usize / 8] {
                        return None;
                    }
                    true
                }
                Step::Receiver => {
                    if receiver.replace(i as i32 * 8).is_some() {
                        return None;
                    }
                    false
                }
                _ => false,
            };
            stable.push(unchanged);
        }
        // The next receiver itself is filled by next(). Its children
        // must always follow fresh guarded reads.
        let receiver = receiver?;
        stable[receiver as usize / 8] = true;
        // The call is first in its block. Its false edge and the latch
        // carry the same values through two sets of edge copies.
        let available = &e.lir.block_live_in[call.id.0 as usize];
        let exit = exit.0 as usize;
        let shortcut = (!else_backedge
            && else_args.is_empty()
            && h.blocks[exit].params.is_empty()
            && !skip_backedge
            && *skip == latch.id
            && unchanged == carried
            && min_inline_cap == slot + 1
            && !h.overflow_caps.contains_key(&shape)
            && e.lir.block_live_in[target.0 as usize]
                .iter()
                .chain(&header.params)
                .all(|v| available.contains(v))
            && [guard.val, field.val, array.val, len.val, less.val, test.val]
                .iter()
                .all(|v| !available.contains(v) && !e.lir.block_live_in[exit].contains(v))
            && std::env::var_os("IBEX_JIT_NO_SCAN_EXCLUDE").is_none())
        .then_some(Shortcut {
            start: guard.id,
            item: item.val,
            call: call.id.0 as usize,
            header: target.0 as usize,
            exit,
            // The private loop writes only the index and item outside
            // scratch. A boxed header value could be dead at the call
            // but still needed by the next guard or the loop exit.
            preserve: prefix.iter().all(|i| {
                let location = e.lir.val_loc[i.val.0 as usize];
                location != e.lir.val_loc[item.val.0 as usize]
                    && location != e.lir.val_loc[index.0 as usize]
            }),
        });
        Some(Scan {
            // With a shortcut, each test includes its own backedge.
            reserve_pair: shortcut.is_some()
                && std::env::var_os("IBEX_JIT_NO_SCAN_RESERVE").is_none(),
            shortcut,
            owner,
            slot: ObjectSlot { shape, slot },
            excluded,
            index,
            stable,
            receiver,
            resume: e
                .scan_factory
                .filter(|key| key.first == flag.first)
                .and_then(|key| key.resume),
        })
    }

    pub(super) fn pair(&self, e: &mut X64Emitter<'_>) -> Option<Pair> {
        let resume = self.resume?;
        let exit = e.bb_labels[self.shortcut?.exit];
        std::env::var_os("IBEX_JIT_NO_SCAN_PAIR")
            .is_none()
            .then(|| Pair {
                excluded: e.buf.new_label(),
                resume,
                exit,
            })
    }

    pub(super) fn next(
        &self,
        e: &mut X64Emitter<'_>,
        flag: &Flag,
        ticks: i32,
        miss: Label,
        excluded: Label,
    ) {
        if !self.reserve_pair {
            let mut a = X64Asm::new(&mut e.buf);
            a.cmp32_mi(
                R_VM,
                VM_OFF_FUEL_BUDGET_LEFT as i32,
                2 * ticks + 1 + i32::from(self.shortcut.is_some()),
            );
            a.jcc(Cc::Be, miss);
            guard_record_space(&mut a, 2 * (128 + 112), miss);
        }
        e.load_gp(SCR3, self.index);
        if self.resume.is_some() {
            let mut a = X64Asm::new(&mut e.buf);
            a.mov32_rr(SCR3, SCR3);
            a.add_ri32(SCR3, 1);
            a.cmp_rm32(SCR3, Gpr::Rbp, LENGTH);
            a.jcc(Cc::Ae, miss);
            a.mov_rm32(SCR1, Gpr::Rbp, BACKING);
        } else {
            e.load_record_object(self.owner, miss);
            let mut a = X64Asm::new(&mut e.buf);
            self.slot.guard(&mut a, miss);
            a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, offset_of(self.slot.slot));
            object(&mut a, SCR2, miss);
            // The array itself was checked on this iteration. No store,
            // safepoint or call separated that check from this own load.
            a.mov32_rr(SCR3, SCR3);
            a.add_ri32(SCR3, 1);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ae, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, SVA_OFF_LEN as i32);
            a.cmp32_rr(SCR3, SCR0);
            a.jcc(Cc::Ae, miss);
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.lea_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
        a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
        object(&mut a, SCR0, miss);
        a.mov_mr32(Gpr::Rsp, self.receiver, SCR0);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        e.load_gp(SCR2, self.excluded);
        let mut a = X64Asm::new(&mut e.buf);
        a.cmp_rr(SCR0, SCR2);
        a.jcc(Cc::E, excluded);
        // The exclusion comparison needed the tag. The array read already checked it.
        a.mov32_rr(SCR0, SCR0);
        if let Some(shortcut) = self.shortcut {
            // The first holder, slot and closure have just been checked.
            // Reuse them only on the very same immediate prototype.
            let (shape, _, _) = flag.receiver;
            a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, miss);
            a.cmp32_mi_sib(R_CAGE, SCR0, 4, shape as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
            e.load_gp(SCR0, shortcut.item);
            let mut a = X64Asm::new(&mut e.buf);
            a.mov32_rr(SCR0, SCR0);
            a.cmp_rm_sib(false, SCR3, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
            a.jcc(Cc::Ne, miss);
            return;
        }
        guard_method_offset(&mut a, miss, flag.receiver, flag.target);
    }

    // @ref LLP 0032.002#2.4 — next proved index + 1 < LENGTH and reserved
    // both complete tests. An excluded second item only owes its backedge.
    pub(super) fn finish_pair(&self, e: &mut X64Emitter<'_>, pair: Pair, charge: i32, size: i32) {
        #[cfg(test)]
        chains::EMITTED_SCAN_PAIR.set(true);
        let mut a = X64Asm::new(&mut e.buf);
        let advance = a.buf.new_label();
        a.debit_record(2 * charge);
        a.jmp(advance);
        a.buf.bind(pair.excluded);
        a.debit_record(charge + 1);
        a.buf.bind(advance);
        a.add_ri32(Gpr::Rsp, size);
        e.load_gp(SCR3, self.index);
        X64Asm::new(&mut e.buf).add_ri32(SCR3, 2);
        e.store_gp(self.index, SCR3);
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_rm32(Rdi, Gpr::Rbp, LENGTH);
        a.cmp32_rr(SCR3, Rdi);
        a.jcc(Cc::Ae, pair.exit);
        a.mov_rm32(SCR2, Gpr::Rbp, BACKING);
        a.jmp(pair.resume);
    }

    // Account for the intervening backedge. The final increment and
    // poll belong to repeat() or the ordinary latch.
    pub(super) fn commit(&self, e: &mut X64Emitter<'_>, ticks: i32) {
        e.load_gp(SCR0, self.index);
        X64Asm::new(&mut e.buf).add_ri32(SCR0, 1);
        e.store_gp(self.index, SCR0);
        let mut a = X64Asm::new(&mut e.buf);
        a.debit_record(ticks + 1);
    }
}

// @ref LLP 0032.002#2.4 — when the exclusion edge preserves all
// carried values, the next iteration can reuse the checked array.
impl X64Emitter<'_> {
    pub(in crate::arch) fn scan_exclusions(&mut self, start: InstId) -> Option<()> {
        let chains::Chain::Flag(flag) = self.lir.record_chains.first()? else {
            return None;
        };
        let first = self.hir.inst(flag.first);
        let HirOp::CallProp { ref args, .. } = first.op else {
            return None;
        };
        let scan = Scan::select(self, flag, first, args[0])?;
        let shortcut = scan.shortcut?;
        if shortcut.start != start {
            return None;
        }
        #[cfg(test)]
        chains::EMITTED_EXCLUSIONS.set(true);
        // The header's carried-value boxes have already been emitted.
        // Only the integer index changes on a skipped iteration. Any
        // unsupported element restarts the guard at the current index.
        let miss = self.buf.new_label();
        let next = self.buf.new_label();
        let matched = self.buf.new_label();
        self.load_record_object(scan.owner, miss);
        let mut a = X64Asm::new(&mut self.buf);
        scan.slot.guard(&mut a, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, offset_of(scan.slot.slot));
        object(&mut a, SCR2, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.and32_ri(SCR1, 0xffff_00ff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        a.cmp32_ri(
            SCR1,
            i32::from(CELL_ARRAY) | ((ibex_heap::ElementsKind::PackedValues as i32) << 16),
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(Rdi, R_CAGE, SCR2, 1, 4);
        a.test32_rr(Rdi, Rdi);
        a.jcc(Cc::L, miss);
        self.load_gp(SCR3, scan.index);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR3, SCR3);
        a.test32_rr(SCR3, SCR3);
        a.jcc(Cc::L, miss);
        if let Some(key) = &mut self.scan_factory
            && key.added
            && key.first == flag.first
            && shortcut.preserve
            && !self.hir.has_exc_handlers
            && record_guards()
        {
            a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(SCR2, SCR2);
            a.jcc(Cc::E, miss);
            a.cmp_rm_sib(false, Rdi, R_CAGE, SCR2, SVA_OFF_LEN as i32);
            a.jcc(Cc::A, miss);
            a.mov_mr32(Gpr::Rbp, BACKING, SCR2);
            a.mov_mr32(Gpr::Rbp, LENGTH, Rdi);
            // @ref LLP 0032.002#2.4 — only direct, charged, effect-free
            // predicate exits can reach this point again. An ordinary call
            // or poll always returns through the full header above.
            #[cfg(test)]
            chains::EMITTED_SCAN_RESUME.set(true);
            key.resume = Some(next);
            a.buf.bind(next);
            a.cmp32_rr(SCR3, Rdi);
            a.jcc(Cc::Ae, self.bb_labels[shortcut.exit]);
            a.lea_sib(SCR1, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
        } else {
            a.buf.bind(next);
            a.cmp32_rr(SCR3, Rdi);
            a.jcc(Cc::Ae, self.bb_labels[shortcut.exit]);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
            a.cmp_rm_sib(false, SCR3, R_CAGE, SCR1, SVA_OFF_LEN as i32);
            a.jcc(Cc::Ae, miss);
            a.lea_sib(SCR1, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
        }
        a.mov_rm32_sib(SCR0, SCR1, SCR3, 4, 0);
        object(&mut a, SCR0, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        self.load_gp(SCR1, scan.excluded);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, matched);
        let ordinary = a.buf.new_label();
        a.mov_rr(SCR3, SCR1);
        a.sar_imm(SCR3, 48);
        a.cmp32_ri(SCR3, ((VAL_PTAG_OBJECT as i64) >> 48) as i32);
        a.jcc(Cc::E, ordinary);
        a.mov_ri64(SCR3, VAL_ETAG_NULL);
        a.cmp_rr(SCR1, SCR3);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(ordinary);
        self.store_gp(shortcut.item, SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(self.bb_labels[shortcut.call]);
        a.buf.bind(matched);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
        a.jcc(Cc::Be, miss);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.add_ri32(SCR3, 1);
        self.store_gp(scan.index, SCR3);
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(next);
        a.buf.bind(miss);
        if let Some(key) = &mut self.scan_factory
            && key.added
            && key.first == flag.first
        {
            if key.resume.is_some() {
                a.xor32_rr(SCR1, SCR1);
                a.mov_mr64(Gpr::Rbp, BACKING, SCR1);
            }
            key.scanned = true;
            self.clear_scan_factory();
        }
        Some(())
    }
}
