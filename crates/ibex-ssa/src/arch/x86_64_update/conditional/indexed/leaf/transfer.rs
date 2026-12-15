//! @ref LLP 0032.002#2.2 — forward a record to either of two lists.
//! A checked append can reach a nested bit update or remove a record
//! and copy an array element into it before an indexed update.
use super::*;
use crate::arch::x86_64_ring::live;
use crate::hir::HirOp::*;

#[cfg(test)]
thread_local! {
    static RETAINED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static SELECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Transfer {
    source: u16,
    index: u16,
    array: u16,
    other: u16,
    link: u16,
    dest: u16,
    site: u8,
    field: u16,
    pub(super) key: u16,
    lookup: u8,
    shape: u32,
    pub(super) staged: Staged,
    first_lookup: Option<u8>,
    pub(super) retained: Option<pending::Bits>,
}

// The last eight bytes lie below the indexed update's scratch.
// A zero wrapper denotes the literal route with no pending stores.
const WRAPPER: i32 = OFF_TMP_OUT - 72;
const NEXT: i32 = WRAPPER + 4;
const READ_ONLY: u32 =
    C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_OBJ_NON_CONFIG;

#[derive(Clone, Copy)]
pub(super) struct Drain {
    pub(super) retain: Label,
    pub(super) literal: Label,
    incoming: Label,
}

impl Drain {
    pub(super) fn new(a: &mut X64Asm<'_>) -> Self {
        Self {
            retain: a.buf.new_label(),
            literal: a.buf.new_label(),
            incoming: a.buf.new_label(),
        }
    }
}

impl Transfer {
    pub(super) fn select(
        h: &HirFunction,
        block: usize,
        (owner, source): (ValId, u16),
        (node, count, shape, index): (ValId, ValId, u32, u16),
        (item, other): (ValId, u16),
        clear: Clear,
        (head, staged): (usize, Staged),
    ) -> Option<Self> {
        if std::env::var_os("IBEX_JIT_NO_LEAF_TRANSFER").is_some()
            || source == other
            || clear.base == other
        {
            return None;
        }
        let GuardObjShape {
            val: this,
            shape_id: outer,
            ..
        } = h.inst(owner).op
        else {
            return None;
        };
        let block = &h.blocks[block];
        let mut it = live(h, block);
        // A successful short append returns the input itself. The
        // subsequent removal must project its freshly cleared link.
        let arg = it.next()?;
        let read = it.next()?;
        let LoadObjSlot { obj, slot: link } = read.op else {
            return None;
        };
        if !matches!(arg.op, GuardObjShape { val, shape_id, .. } if val == item && shape_id == shape)
            || obj != arg.val
            || !matches!(it.next()?.op, StoreObjSlot { obj, slot, val, .. }
                if obj == owner && slot == other && val == read.val)
        {
            return None;
        }

        let data = it.next()?;
        let element = it.next()?;
        let target = it.next()?;
        let LoadObjSlot { obj, slot: array } = data.op else {
            return None;
        };
        let StoreObjSlot {
            obj: recv,
            slot: dest,
            val,
            ..
        } = it.next()?.op
        else {
            return None;
        };
        if obj != node
            || !matches!(element.op, LoadArrayRef { arr, idx, .. } if arr == data.val && idx == count)
            || !matches!(target.op, GuardObjShape { val, shape_id, .. } if val == item && shape_id == shape)
            || recv != target.val
            || val != element.val
            || [array, link, dest].contains(&u16::MAX)
        {
            return None;
        }

        // Match the source reload and exact step, including the
        // destination of the write and the value passed to the call.
        let root = it.next()?;
        let loaded = it.next()?;
        let one = it.next()?;
        let sum = it.next()?;
        let cursor = it.next()?;
        if !matches!(root.op, GuardObjShape { val, shape_id, .. } if val == this && shape_id == outer)
            || !matches!(loaded.op, LoadObjSlot { obj, slot } if obj == root.val && slot == source)
            || !matches!(one.op, ConstI32(1))
            || !matches!(sum.op, I32Bin { op: IntBinOp::Add, a, b } if a == count && b == one.val)
            || !matches!(cursor.op, GuardObjShape { val, shape_id, .. } if val == loaded.val && shape_id == shape)
            || !matches!(it.next()?.op, StoreObjSlotI32 { obj, slot, val, .. }
                if obj == cursor.val && slot == index && val == sum.val)
        {
            return None;
        }
        let callee = it.next()?;
        let call = it.next()?;
        let CallProp {
            obj, ic, ref args, ..
        } = call.op
        else {
            return None;
        };
        if !matches!(callee.op, LoadObjSlot { obj, slot } if obj == root.val && slot == clear.base)
            || obj != callee.val
            || args.as_slice() != [item]
            || it.next().is_some()
            || !matches!(block.term, Terminator::Return(v) if v == call.val)
        {
            return None;
        }
        let (field, key, lookup, first_lookup) =
            Self::prefix(h, head, shape, outer, [source, other], staged)?;
        Some(Self {
            source,
            first_lookup,
            retained: None,
            field,
            key,
            lookup,
            shape: outer,
            staged,
            index,
            array,
            other,
            link,
            dest,
            site: ic,
        })
    }

    // The projected clear established the argument shape and the nested
    // body. Neither the copied field nor the temporary link can feed that
    // body. It clears the same link again before its own append.
    pub(super) fn compatible(&self, t: &Take, vm: &Vm, feedback: &FeedbackSnapshot) -> bool {
        let q = t.update.indexed.as_ref().unwrap();
        let s = self.staged;
        let p = &t.update;
        // The wrapper may be the peer, but cannot supply a pending
        // comparison field. Its identity is excluded from the indexed
        // receiver separately at run time.
        let pending = [Field(ARG, self.dest), Field(ARG, self.link)];
        let Some(chain) = q.chain else { return false };
        let method_at = |ic| method(feedback, p.module, p.update.epoch, ic);
        let legal = method_at(self.site) == Some((q.shape, t.method))
            && method_at(self.lookup) == Some((q.arg_shape, chain.method))
            && chain.link == self.link
            && ![self.dest, self.index].contains(&self.link)
            && ![q.array, q.index, q.peer]
                .iter()
                .any(|f| pending.contains(f))
            && !q.stores.iter().any(|&(f, w)| {
                f == pending[0] || matches!(w, Write::Number(src, ..) if pending.contains(&src))
            })
            && ![q.arg_shape, q.shape, self.shape].contains(&s.shape)
            && ![s.number.0, s.projection.0].contains(&p.right);
        legal && self.empty_append(vm, chain.method, q.arg_shape).is_some()
    }

    // chain::select verified the method, metadata and caches, including
    // its frame bounds. Also check the short path on an empty list.
    fn empty_append(&self, vm: &Vm, m: Method, shape: u32) -> Option<()> {
        let v = vm.modules.get(m.1 as usize)?.view();
        let body = decode_all(v.function_code(&v.function_meta(m.0)?)?).ok()?;
        let [first, null, store, rest @ ..] = body.as_slice() else {
            return None;
        };
        let Op::LoadThis(this) = first.op else {
            return None;
        };
        let Op::LoadNull(lit) = null.op else {
            return None;
        };
        let Op::PutById { obj, val, ic, .. } = store.op else {
            return None;
        };
        let (empty, _) = null_path(rest, 0)?;
        let snap = FeedbackSnapshot::capture_with_body(vm, m.1, m.0, None, &body);
        (this != 0
            && lit != 0
            && this != lit
            && obj == this
            && val == lit
            && inline(&snap, shape, ic)? == self.link
            && empty.first()?.op == Op::Ret(this))
        .then_some(())
    }

    // Match the object edge from entry through its exact join with
    // the nullish path. Only an overflow global with the wrapper's
    // already checked shape and inline split can use this guard.
    fn prefix(
        h: &HirFunction,
        join: usize,
        shape: u32,
        outer: u32,
        [source, other]: [u16; 2],
        s: Staged,
    ) -> Option<(u16, u16, u8, Option<u8>)> {
        use crate::arch::x86_64_ring::{branch, forward};
        let head = &h.blocks[0];
        let mut it = live(h, head);
        let arg = it.next()?;
        let owner = it.next()?;
        let test = it.next()?;
        let (empty, full) = branch(h, head, test)?;
        if it.next().is_some()
            || !matches!(arg.op, EntryReg(0))
            || !matches!(owner.op, LoadThis)
            || !matches!(test.op, TaggedIsNullish(v) if v == arg.val)
            || empty != join
        {
            return None;
        }
        let b = &h.blocks[full];
        let mut it = live(h, b);
        let g = it.next()?;
        let lhs = it.next()?;
        let root = it.next()?;
        let base = it.next()?;
        let rhs = it.next()?;
        let (LoadObjSlotI32 {
            obj,
            slot: field,
            overflow: false,
            ..
        }
        | LoadObjSlotF64 {
            obj, slot: field, ..
        }) = lhs.op
        else {
            return None;
        };
        let (global, key, right) = match rhs.op {
            LoadObjSlotI32 {
                obj,
                slot,
                overflow: true,
                ..
            } => (obj, slot, rhs.val),
            LoadObjOverflowSlot { obj, ov_slot, .. } => {
                let number = it.next()?;
                if !matches!(number.op, GuardNum { val, .. } if val == rhs.val) {
                    return None;
                }
                (obj, ov_slot, number.val)
            }
            _ => return None,
        };
        let cmp = it.next()?;
        if it.next().is_some()
            || !matches!(g.op, GuardObjShape { val, shape_id, .. } if val == arg.val && shape_id == shape)
            || obj != g.val
            || field == u16::MAX
            || !matches!(root.op, LoadGlobal)
            || !matches!(base.op, GuardObjShape { val, shape_id, .. } if val == root.val && shape_id == s.global.0)
            || *h.overflow_caps.get(&s.global.0)? != u32::from(s.global.1)
            || global != base.val
            || !matches!(cmp.op, I32Cmp { op: CmpOp::Eq, a, b } | F64Cmp { op: CmpOp::Eq, a, b }
                if a == lhs.val && b == right)
        {
            return None;
        }
        let (equal, different) = branch(h, b, cmp)?;
        let append = |block: usize, slot_id| {
            let b = &h.blocks[block];
            let mut it = live(h, b);
            let get = it.next()?;
            let guard = it.next()?;
            let read = it.next()?;
            let call = it.next()?;
            let store = it.next()?;
            let write = it.next()?;
            let GetById { obj, ic, .. } = get.op else {
                return None;
            };
            let GuardObjShape { val, shape_id, .. } = guard.op else {
                return None;
            };
            if obj != arg.val
                || val != owner.val
                || shape_id != outer
                || !matches!(read.op, LoadObjSlot { obj, slot } if obj == guard.val && slot == slot_id)
                || !matches!(&call.op, Call { callee, this_val, args, .. }
                if *callee == get.val && *this_val == arg.val && args.as_slice() == [read.val])
                || !matches!(store.op, GuardObjShape { val, shape_id: id, .. } if val == owner.val && id == shape_id)
                || !matches!(write.op, StoreObjSlot { obj, slot, val, .. }
                if obj == store.val && slot == slot_id && val == call.val)
                || forward(&mut it, b, &[])? != join
            {
                return None;
            }
            Some(ic)
        };
        Some((field, key, append(different, other)?, append(equal, source)))
    }

    pub(super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        alt: &Alternate,
        t: &Take,
        miss: Label,
        guards: &mut Guards,
        drain: Option<Drain>,
    ) {
        use Gpr::{R10, Rbp, Rcx, Rdi};
        #[cfg(test)]
        SELECTED.set(true);
        let reuse = std::env::var_os("IBEX_JIT_NO_TRANSFER_CHECKS").is_none();
        let retain = drain.map(|d| d.retain);
        let p = &t.update;
        let q = p.indexed.as_ref().unwrap();
        let s = self.staged;
        if !guards.reserved {
            check_entries(a, &p.update, 5, miss);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 7);
            a.jcc(Cc::Be, miss);
        }
        // Capture the original wrapper receiver before reusing SCR2.
        guards.wrapper(a, SCR0);
        a.mov_mr32(Rbp, WRAPPER, SCR0);
        if !guards.records.is_some_and(|r| r.writable) {
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.test32_ri(SCR1, ibex_heap::FLAG_OBJ_NON_CONFIG);
            a.jcc(Cc::Ne, miss);
        }
        let cap = t.base.max(self.source).max(self.other) + 1;
        a.cmp32_mi_sib(R_CAGE, THIS, 0, i32::from(cap) << 16);
        a.jcc(Cc::B, miss);
        a.cmp32_mi_sib(R_CAGE, THIS, slot(self.other), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, retain.unwrap_or(miss));
        a.mov_rm32_sib(R10, R_CAGE, THIS, 1, slot(self.source));
        if let Some(label) = retain {
            a.cmp32_ri(R10, SmallValue::NULL.0 as i32);
            a.jcc(Cc::E, label);
        }
        alt.compare(a, miss, miss, guards);
        a.mov_rm32_sib(Rcx, R_CAGE, THIS, 1, slot(self.source));
        a.cmp32_mi_sib(R_CAGE, Rcx, 0, i32::from(self.array + 1) << 16);
        a.jcc(Cc::B, miss);
        // The projected clear ties the alternate's checked source
        // layout to q.arg_shape. No write can change the reload.
        for (r, shape) in [(THIS, self.shape), (Rcx, q.arg_shape)] {
            a.mov_rm32_sib(SCR0, R_CAGE, r, 1, 0);
            a.test32_ri(
                SCR0,
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_OBJ_NON_CONFIG,
            );
            a.jcc(Cc::Ne, miss);
            if !reuse || guards.may_be_global(shape) {
                a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
                a.cmp32_rr(SCR0, r);
                a.jcc(Cc::E, miss);
            }
        }
        a.mov_rm32(SCR0, Rbp, s.arg);
        a.cmp32_rr(SCR0, Rcx);
        a.jcc(Cc::E, miss);
        let cap = 1 + self.field.max(self.link).max(self.dest);
        check_shape(a, q.arg_shape, q.cap[1].max(cap), None, miss);
        a.mov32_rr(ARG, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, ARG, 1, 0);
        a.test32_ri(
            SCR1,
            if reuse {
                READ_ONLY
            } else {
                ibex_heap::FLAG_OBJ_NON_CONFIG
            },
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, ARG, 1, slot(self.field));
        check_number(a, miss);
        let checked = guards.load_checked_input(a, s.global, self.key, Rdi);
        if !checked {
            a.mov_rm32(SCR1, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, OBJ_OFF_OVERFLOW as i32);
            a.cmp32_mi_sib(R_CAGE, SCR1, SVA_OFF_LEN as i32, i32::from(self.key));
            a.jcc(Cc::Be, miss);
            a.mov_rm32_sib(
                Rdi,
                R_CAGE,
                SCR1,
                1,
                SVA_OFF_DATA as i32 + 4 * i32::from(self.key),
            );
        }
        a.cmp32_rr(SCR0, Rdi);
        a.jcc(Cc::E, retain.unwrap_or(miss));
        if !checked {
            a.mov32_rr(SCR0, Rdi);
            check_number(a, miss);
        }
        let method = q.chain.unwrap().method;
        if !reuse {
            guards.check(a, method, ARG, miss);
        }
        if let Some(paths) = drain {
            let ready = a.buf.new_label();
            a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
            a.mov_mr32(Rbp, NEXT, SCR0);
            a.jmp(ready);
            self.drain(a, t, guards, miss, paths);
            a.buf.bind(ready);
        }
        // @ref LLP 0032.002#2.2 — all incoming arms have checked ARG
        // for writes. The drain can replace ARG, so check the method here.
        if reuse {
            guards.check(a, method, ARG, miss);
        }
        // Reject negative indices and reserve room for the increment.
        a.cmp32_ri(R10, i32::MAX & !7);
        a.jcc(Cc::Ae, miss);
        a.mov32_rr(SCR3, R10);
        a.sar32_imm(SCR3, 3);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, slot(self.array));
        checked_read(a, miss);
        check_number(a, miss);
        if drain.is_some() {
            a.mov32_rr(R10, Rcx);
        }
        a.mov32_rr(Rcx, SCR0);
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(t.base));
        // @ref LLP 0032.002#2.2 — the walk stored an integer in this
        // exact owner. The staged writes target distinct shapes, and
        // there has been no call or observable store since the copy.
        let known = guards.records.and_then(|r| {
            let (shape, cap, root) = r.roots[0];
            let field = Field(THIS, r.copied?);
            (shape == q.shape
                && cap >= q.cap[0]
                && q.stores
                    .iter()
                    .any(|&(_, w)| matches!(w, Write::Number(src, 0, _) if src == field))
                && std::env::var_os("IBEX_JIT_NO_OWNER_COPY").is_none())
            .then_some((root, field))
        });
        if let Some((root, _)) = known {
            #[cfg(test)]
            OWNER_COPY.set(true);
            #[cfg(test)]
            TRANSFER_CHECKS.set(reuse);
            a.mov_rm32(SCR1, crate::arch::x86_64::R_ROOTS, i32::from(root) * 8);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
        } else {
            guards.object(a, q.shape, q.cap[0], miss);
        }
        // The nested update owns the entire argument scratch region.
        // No collection or guest call is possible while these are saved.
        let unwind = a.buf.new_label();
        let done = a.buf.new_label();
        if drain.is_some() {
            a.push(R10);
        }
        a.push(THIS);
        a.push(Rcx);
        for off in [s.projection.1, s.number.1] {
            a.mov_rm32(SCR1, Rbp, off);
            a.push(SCR1);
        }
        a.mov32_rr(THIS, SCR0);
        guards.check(a, t.method, THIS, unwind);
        commit_indexed(
            a,
            p,
            q,
            unwind,
            guards,
            (Some(WRAPPER), None),
            TransferFacts {
                copied: known.map(|(_, f)| f),
                append: reuse.then_some(method),
            },
        );
        // A literal has no staged wrapper writes. All remaining stores
        // commute with the indexed update.
        a.mov_rm32(SCR0, Rbp, WRAPPER);
        let skip_stores = drain.map(|_| {
            let write = a.buf.new_label();
            let skip = a.buf.new_label();
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::Ne, write);
            a.add_ri32(Gpr::Rsp, 16);
            a.jmp(skip);
            a.buf.bind(write);
            skip
        });
        for n in [s.number.0, s.projection.0] {
            a.pop(SCR1);
            a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(n), SCR1);
        }
        if let Some(end) = skip_stores {
            a.buf.bind(end);
        }
        a.pop(Rcx);
        a.pop(THIS);
        a.mov_mr32_sib(R_CAGE, ARG, 1, slot(self.dest), Rcx);
        if drain.is_some() {
            a.pop(SCR0);
            a.mov_rm32(SCR1, Rbp, NEXT);
            a.mov_mr32_sib(R_CAGE, THIS, 1, slot(self.other), SCR1);
            let keep = a.buf.new_label();
            a.cmp32_mi_sib(R_CAGE, THIS, slot(self.source), SmallValue::NULL.0 as i32);
            a.jcc(Cc::Ne, keep);
            a.mov_mr32_sib(R_CAGE, THIS, 1, slot(self.source), SCR0);
            a.buf.bind(keep);
        } else {
            a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(self.source));
        }
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, slot(self.index));
        a.add_ri32(SCR1, 8);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, slot(self.index), SCR1);
        a.jmp(done);
        a.buf.bind(unwind);
        a.add_ri32(Gpr::Rsp, if drain.is_some() { 40 } else { 32 });
        a.jmp(miss);
        a.buf.bind(done);
        a.mov_ri32(SCR1, 6);
        if drain.is_some() {
            a.cmp32_mi(Rbp, WRAPPER, 0);
            a.mov_ri32(SCR0, 5);
            a.cmov32(Cc::E, SCR1, SCR0);
        }
    }

    fn drain(&self, a: &mut X64Asm<'_>, t: &Take, guards: &Guards, miss: Label, paths: Drain) {
        use Gpr::{Rbp, Rcx};
        let q = t.update.indexed.as_ref().unwrap();
        let s = self.staged;
        let shared = a.buf.new_label();
        // Both entries have tested the source cursor against the global
        // limit. A forwarded literal has no staged stores and no append.
        a.buf.bind(paths.literal);
        guards.save_entry(a);
        if !guards.reserved {
            check_entries(a, &t.update.update, 5, miss);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 6);
            a.jcc(Cc::Be, miss);
        }
        a.xor32_rr(SCR0, SCR0);
        for off in [WRAPPER, s.projection.1, s.number.1] {
            a.mov_mr32(Rbp, off, SCR0);
        }
        a.cmp32_mi_sib(R_CAGE, THIS, 0, i32::from(t.base + 1) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(Rcx, R_CAGE, THIS, 1, slot(self.source));
        a.jmp(shared);

        // A freshly appended source must have had a null link already,
        // so the nested update sees exactly the current heap contents.
        a.buf.bind(paths.incoming);
        a.cmp32_mi_sib(R_CAGE, THIS, slot(self.source), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, ARG, slot(self.link), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, THIS);
        a.mov32_rr(SCR0, ARG);
        barrier(a, miss);
        a.mov32_rr(Rcx, ARG);
        a.buf.bind(shared);
        a.cmp32_mi_sib(R_CAGE, Rcx, 0, i32::from(self.array + 1) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(self.other));
        compact_object(a, miss);
        a.cmp32_rr(SCR0, Rcx);
        a.jcc(Cc::E, miss);
        check_shape(
            a,
            q.arg_shape,
            q.cap[1].max(1 + self.link.max(self.dest)),
            None,
            miss,
        );
        a.mov32_rr(ARG, SCR0);
        for obj in [THIS, Rcx, ARG] {
            a.mov_rm32_sib(SCR0, R_CAGE, obj, 1, 0);
            a.test32_ri(SCR0, READ_ONLY);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm32_sib(SCR0, R_CAGE, ARG, 1, slot(self.link));
        a.mov_mr32(Rbp, NEXT, SCR0);
        let end = a.buf.new_label();
        a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, end);
        compact_object(a, miss);
        a.mov32_rr(SCR2, THIS);
        barrier(a, miss);
        a.buf.bind(end);
    }
}

// @ref LLP 0032.002#2.2 — either append can leave its input on the
// list and reach the original nullish return. The nested update in that
// return must apply to the wrapper's pending integer, not its old value.
impl Transfer {
    pub(super) fn retain(
        &self,
        vm: &Vm,
        t: &Take,
        empty: &ReturnField,
        feedback: &FeedbackSnapshot,
        body: &[DecodedInst],
    ) -> Option<pending::Bits> {
        let q = t.update.indexed.as_ref()?;
        let chain = q.chain?;
        let s = self.staged;
        if std::env::var_os("IBEX_JIT_NO_LEAF_RETAIN").is_some()
            || method(
                feedback,
                t.update.module,
                t.update.update.epoch,
                self.first_lookup?,
            ) != Some((q.arg_shape, chain.method))
            || empty.base != t.base
            || empty.shape != q.shape
            || empty.inner_shape != s.shape
            || [s.shape, self.shape, q.shape, q.arg_shape].contains(&s.global.0)
            || empty.update.epoch != t.update.update.epoch
        {
            return None;
        }
        let Method(id, module, ..) = empty.inner;
        pending::Bits::select(vm, module, id, body, s)
    }

    pub(super) fn emit_retained(
        &self,
        a: &mut X64Asm<'_>,
        alt: &Alternate,
        t: &Take,
        empty: &ReturnField,
        (miss, paths): (Label, Drain),
        guards: &mut Guards,
    ) {
        use Gpr::{R10, Rbp, Rcx, Rdi};
        let s = self.staged;
        let q = t.update.indexed.as_ref().unwrap();
        let chain = q.chain.unwrap();
        #[cfg(test)]
        RETAINED.set(true);
        // The transfer prefix checked all three child slots and the
        // indexed path's stack and tick requirements, including the append.
        if !guards.reserved {
            check_entries(a, &empty.update, 4, miss);
        }
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, 0);
        a.test32_ri(SCR0, READ_ONLY);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(ARG, Rbp, s.arg);
        a.mov32_rr(SCR0, ARG);
        check_shape(a, q.arg_shape, self.link.max(self.field) + 1, None, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, ARG, 1, 0);
        a.test32_ri(SCR0, READ_ONLY);
        a.jcc(Cc::Ne, miss);
        guards.check(a, chain.method, ARG, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, ARG, 1, slot(self.field));
        check_number(a, miss);
        a.mov32_rr(Rcx, SCR0);
        guards.load_staged_input(a, s, self.key, miss);
        let second = a.buf.new_label();
        let head = a.buf.new_label();
        a.cmp32_rr(SCR0, Rcx);
        a.jcc(Cc::Ne, second);

        // A nonempty first list keeps its original head. An empty one
        // tests the new input. The index cannot be the cleared link.
        a.mov_rm32_sib(R10, R_CAGE, THIS, 1, slot(self.source));
        a.cmp32_ri(R10, SmallValue::NULL.0 as i32);
        a.cmov32(Cc::E, R10, ARG);
        alt.compare(a, miss, miss, guards);
        a.cmp32_mi_sib(R_CAGE, THIS, slot(self.other), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, paths.incoming);
        a.lea_sib(R10, R_CAGE, THIS, 1, slot(self.source));
        a.jmp(head);

        // Appending to the second list reaches this return only if the
        // first list is still empty.
        a.buf.bind(second);
        a.cmp32_mi_sib(R_CAGE, THIS, slot(self.source), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        a.lea_sib(R10, R_CAGE, THIS, 1, slot(self.other));
        a.buf.bind(head);

        // R10 identifies the sole changed link. SCR2 is its owner.
        // Follow at most the number of nodes verified by chain::select.
        let ready = a.buf.new_label();
        let node = a.buf.new_label();
        a.mov_ri32(SCR3, 5);
        a.mov32_rr(SCR2, THIS);
        a.mov_rm32(SCR0, R10, 0);
        a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, ready);
        a.buf.bind(node);
        compact_object(a, miss);
        a.cmp32_rr(SCR0, ARG);
        a.jcc(Cc::E, miss);
        check_shape(a, q.arg_shape, self.link + 1, None, miss);
        a.mov32_rr(SCR2, SCR0);
        a.lea_sib(R10, R_CAGE, SCR2, 1, slot(self.link));
        a.mov_rm32(SCR0, R10, 0);
        a.cmp32_ri(SCR0, SmallValue::NULL.0 as i32);
        if chain.pair {
            a.jcc(Cc::E, ready);
            a.cmp32_ri(SCR3, 5);
            a.jcc(Cc::Ne, miss);
            a.mov_ri32(SCR3, 6);
            a.jmp(node);
        } else {
            a.jcc(Cc::Ne, miss);
        }
        a.buf.bind(ready);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR0, READ_ONLY);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR0, ARG);
        barrier(a, miss);

        // The nested receiver must be exactly the original wrapper.
        // No callback, allocation or safepoint between validation and commit.
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(empty.base));
        guards.object(a, empty.shape, empty.field + 1, miss);
        a.mov32_rr(SCR2, SCR0);
        guards.check(a, empty.method, SCR2, miss);
        a.mov_rm32(Rcx, Rbp, WRAPPER);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, slot(empty.field));
        a.cmp32_rr(SCR0, Rcx);
        a.jcc(Cc::Ne, miss);
        guards.check(a, empty.inner, Rcx, miss);
        self.retained.unwrap().apply(a, s, miss, guards);
        a.mov_rm32(SCR1, Rbp, s.projection.1);
        a.mov_mr32_sib(R_CAGE, Rcx, 1, slot(s.projection.0), SCR1);
        a.mov_ri32(SCR1, SmallValue::NULL.0 as i32);
        a.mov_mr32_sib(R_CAGE, ARG, 1, slot(self.link), SCR1);
        a.mov_mr32(R10, 0, ARG);
        a.mov_mr32_sib(R_CAGE, Rcx, 1, slot(s.number.0), SCR0);
        a.mov_ri64(Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Rdi, Rcx);
        a.mov32_rr(SCR1, SCR3);
    }
}

#[test]
fn retained_lists_preserve_links_wrapper_bits_and_late_exits() {
    use crate::arch::x86_64_update::tests::run_source;
    if [
        "CONDITIONAL_UPDATE",
        "WALK_CALL",
        "FORWARD_LEAVES",
        "PACKED_WALK",
        "FORWARD_CALL",
        "INDEXED_UPDATE",
        "LEAF_RECHECK",
        "FORWARD_FIELDS",
        "LEAF_TRANSFER",
    ]
    .iter()
    .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    let source = super::tests::transfer_setup()
        .replace("this.flags=this.flags^toggle", "this.x=this.x|toggle")
        .replace("toggle=8", "toggle=1")
        .replace("new Holder(target,peer)", "new Holder(target,head)");
    let body = r#"
a.kind=zzKind;
for(var i=0;i<16;++i){
    head.x=2;wait.pending=null;wait.other=null;head.visit();
    head.x=zzGate;head.first=a;a.value=0;head.visit();
    head.x=zzGate;head.first=b;target.first=null;head.visit();
    head.x=2;a.value=2;target.first=null;head.visit();
}
var d=new Item(),e=new Item();
function run(arg,first,other){
    head.x=arg==null?2:zzGate;head.first=arg;
    wait.pending=first;wait.other=other;target.first=null;
    try{list.walk()}catch(e){print(e,hits)}
    print(head.x,head.first===c,wait.pending===a,wait.pending===b,wait.other===b,wait.other===c,
          target.first===b,a.next===b,b.next===c,c.next===d,d.next===b,a.value,b.value,h.count);
}
for(var i=0;i<16;++i){
    a.value=0;b.next=c;c.next=null;run(b,null,null);
    a.next=null;run(a,null,null);
    a.value=0;b.next=c;run(a,null,b);
    a.value=0;b.next=c;run(null,a,b);
    a.value=2;a.next=b;run(null,a,null);
    a.next=null;a.value=0;b.kind=zzKind;run(b,a,null);b.kind=1;
    c.next=d;d.next=null;b.next=e;run(b,null,c);
}
c.next=d;d.next=e;e.next=null;run(b,null,c);
b.next=null;run(b,null,b);b.next=null;
var frozen=new Item();Object.freeze(frozen);
run(b,null,frozen);run(frozen,null,null);
h.peer=peer;run(b,null,null);h.peer=head;
a.value=0;b.next=c;h.count=268435455;run(null,a,b);
h.count=0;h.slots=[];b.next=c;run(a,null,b);h.slots=[target];
a.value=0;a.next=null;b.next=null;
toggle={valueOf(){print(head.x,wait.other===b,++hits);return 1;}};
run(b,null,null);toggle=1;
Object.defineProperty(e,'next',{get(){++hits;throw 73;}});
run(b,null,e);
Node.prototype.mark=function(){++hits;print(head.x,wait.pending===a);throw 29;};
run(a,null,null);
Item.prototype.join=function(list){++hits;print(head.x,head.first===c);throw 31;};
b.next=c;run(b,null,null);
"#;
    RETAINED.set(false);
    for step in [u64::MAX, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 23, 101] {
        let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_LEAF_RECHECK");
        assert_eq!(run(true), run(false), "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_LEAF_RETAIN").is_none() {
        assert!(RETAINED.get());
    }
}

#[test]
fn repeated_indices_recheck_the_array_after_a_callback() {
    use crate::arch::x86_64_update::tests::run_source;
    if super::tests::reentry_disabled()
        || [
            "CONDITIONAL_UPDATE",
            "INDEXED_UPDATE",
            "LEAF_REENTER",
            "WALK_ROOM",
            "WALK_ROOTS",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    use super::super::{REUSED_METHODS, ROTATED_INDEX};
    REUSED_METHODS.set(false);
    ROTATED_INDEX.set(false);
    // A send returns the current node. Its next visit marks it for
    // skipping, so several sends can share the same reservation.
    let source = super::tests::clear_setup()
        .replace("this.flags=this.flags^toggle", "this.x=this.x|mask")
        .replace(
            "this.peer=peer;",
            "this.head=head;this.item=head;this.last=null;",
        )
        .replace("this.peer", "this.item");
    let body = r#"
Holder.prototype.walk=List.prototype.walk;
var h=new Holder(target,peer),mid=new Node(null,2),end=new Node(null,2);
head.next=mid;mid.next=end;target.key=0;peer.key=0;
head.task=new Task(h);mid.task=new Task(h);end.task=new Task(h);
var a=new Item(),b=new Item(),c=new Item();
function run(key){
    a.key=b.key=c.key=key;
    a.next=b.next=c.next=target.first=peer.first=null;
    head.x=mid.x=end.x=2;
    head.task.pending=a;mid.task.pending=b;end.task.pending=c;
    try{h.walk()}catch(e){print(e,h.item===end)}
    print(h.count,hits,target.first===a,peer.first===c,a.next===b,b.next===c);
}
for(var i=0;i<16;++i){
    // Exercise both wrapper branches so the live entry is published.
    head.x=zzGate;head.visit();head.x=2;head.key=2;head.visit();
    target.first=null;head.task.pending=a;head.task.route(null);
    head.task.pending=b;head.task.route(null);head.task.route(null);
}
for(var i=0;i<16;++i)run(0);
h.slots[7]=target;h.slots[8]=target;run(7);run(8);
// A different tag can have the same low index bits. Each wrong tag
// or negative key must still observe the ordinary property lookup.
run(-1);run(268435455);run(-268435456);
run("0");run("8");run(0.25);run(null);run(true);
var conversions=0;
run({toString(){++conversions;return "0"}});
print(conversions);
run(0);
// Same index and receiver layout, different owner and array.
var other=new Holder(peer,peer);other.item=mid;mid.task.holder=other;
run(0);print(other.count,peer.first===b,a.next===c);
mid.task.holder=h;
// A real callback ends the reservation even if the table entry is identical.
var mark=Node.prototype.mark,insert=Node.prototype.insert;
mid.task.route=function(){
    target.first=null;
    Node.prototype.mark=function(){++hits;throw 81;};
    return end;
};
run(0);
Node.prototype.mark=mark;
mid.task.route=function(){
    Node.prototype.insert=function(){++hits;throw 82;};
    return end;
};
run(0);
Node.prototype.insert=insert;
mid.task.route=function(){++hits;h.slots[0]=peer;return end;};
run(0);
mid.task.route=function(){
    Object.defineProperty(h.slots,"0",{get(){++hits;throw 99;}});
    return end;
};
run(0);
"#;
    for step in [4, 8, 9, 23, 101, u64::MAX] {
        let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_WALK_TABLE");
        assert_eq!(run(true), run(false), "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_WALK_TABLE").is_none()
        && std::env::var_os("IBEX_JIT_NO_TABLE_METHODS").is_none()
    {
        assert!(REUSED_METHODS.get());
        if std::env::var_os("IBEX_JIT_NO_PARALLEL_INDEX").is_none() {
            assert!(ROTATED_INDEX.get());
        }
    }
}

#[cfg(test)]
thread_local! {
    static TRANSFER_CHECKS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static OWNER_COPY: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[test]
fn copied_owner_field_requires_the_actual_owner() {
    use crate::arch::x86_64_update::tests::run_source;
    if super::tests::reentry_disabled()
        || [
            "CONDITIONAL_UPDATE",
            "INDEXED_UPDATE",
            "LEAF_RECHECK",
            "FORWARD_FIELDS",
            "LEAF_TRANSFER",
            "LEAF_REENTER",
            "WALK_ROOTS",
            "WALK_ROOM",
            "LATE_FRAME",
        ]
        .iter()
        .any(|k| std::env::var_os(format!("IBEX_JIT_NO_{k}")).is_some())
    {
        return;
    }
    OWNER_COPY.set(false);
    TRANSFER_CHECKS.set(false);
    let source = super::tests::transfer_setup()
        .replace("this.last=this.item.key", "this.key=this.item.key")
        .replace(
            "this.peer=peer;",
            "this.head=head;this.item=head;this.peer=peer;",
        )
        .replace(
            "var h=new Holder",
            "Holder.prototype.walk=List.prototype.walk;var h=new Holder",
        );
    let body = r#"
for(var i=0;i<16;++i){
    wait.pending=null;head.visit();
    wait.pending=a;a.value=0;wait.other=null;head.visit();
    target.first=null;head.x=zzGate;head.first=b;head.visit();
    target.first=null;a.value=2;head.visit();
}
function run(arg,prior){
    b.key=0;target.first=prior==null?null:prior;wait.pending=a;wait.other=null;head.x=zzGate;head.first=arg;
    try{h.walk()}catch(e){print(e,hits)}
    print(h.key,b.key,head.x,head.first===c,wait.other===null,target.first===arg,h.count,a.value,b.value,target.flags);
}
for(var i=0;i<16;++i){a.value=0;b.next=c;run(b);run(b);}
var other=new Holder(target,peer);
other.key=1.5;wait.holder=other;a.value=0;run(b);a.value=0;run(b,c);
wait.holder=h;h.slots[0]=globalThis;a.value=0;run(b);h.slots[0]=target;
for(var j=0;j<90;j++)globalThis["raised"+j]=j;
a.value=0;b.next=c;run(b,c);
wait.holder=h;a.value=0;run(b);
head.key=3.25;a.value=0;run(b,c);head.key=7;
var frozen=new Item();Object.freeze(frozen);
a.value=0;run(frozen);a.value=0;run(frozen,c);
var sealed=new Item();Object.seal(sealed);
a.value=0;run(sealed);a.value=0;run(sealed,c);
Object.defineProperty(other,'key',{get(){++hits;print(h.key);throw 73;}});
wait.holder=other;a.value=0;run(b);
"#;
    for step in (1..=16).chain([23, 101, u64::MAX]) {
        let run = |jit| run_source(&source, body, step, jit, true, "IBEX_JIT_NO_LEAF_RECHECK");
        assert_eq!(run(true), run(false), "step {step}");
    }
    if std::env::var_os("IBEX_JIT_NO_OWNER_COPY").is_none() {
        assert!(OWNER_COPY.get());
        assert_eq!(
            TRANSFER_CHECKS.get(),
            std::env::var_os("IBEX_JIT_NO_TRANSFER_CHECKS").is_none()
        );
    }
}
