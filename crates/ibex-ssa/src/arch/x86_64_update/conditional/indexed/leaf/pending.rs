//! @ref LLP 0032.002#2.2 — keep the wrapper stores pending through
//! a nested bit update or a counter fill. No guest frame is published.
use super::*;
use Gpr::{Rbp, Rcx, Rdi};

#[derive(Clone, Copy, Debug)]
pub(in crate::arch) struct Staged {
    pub(in crate::arch) shape: u32,
    pub(in crate::arch) global: (u32, u16),
    pub(in crate::arch) arg: i32,
    pub(in crate::arch) projection: (u16, i32),
    pub(in crate::arch) number: (u16, i32),
}

mod fill;

#[derive(Clone, Debug)]
pub(super) enum Pending {
    Save(Save),
    Fill(fill::Fill),
}

impl Pending {
    pub(super) fn select(
        (vm, h, cfg): (&Vm, &HirFunction, &CompileConfig),
        module: u32,
        path: &[DecodedInst],
        feedback: &FeedbackSnapshot,
        receiver: (u8, u32),
        regs: u16,
        staged: Staged,
    ) -> Option<Self> {
        if let Some(s) = Save::select(vm, module, path, feedback, receiver, regs, staged) {
            return Some(Self::Save(s));
        }
        fill::Fill::select(vm, module, h, feedback, (receiver.1, regs), staged, cfg).map(Self::Fill)
    }

    pub(super) fn include(&self, b: &mut Bounds) {
        match self {
            Self::Save(p) => {
                b.holders += 2;
                b.regs = b.regs.max(p.regs);
            }
            Self::Fill(f) => f.include(b),
        }
    }

    pub(super) fn emit(&self, a: &mut X64Asm<'_>, miss: Label, guards: &mut Guards) {
        match self {
            Self::Save(p) => {
                p.emit(a, miss, guards);
                a.mov_ri32(SCR1, 4);
            }
            Self::Fill(f) => f.emit(a, miss, guards),
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct Save {
    pub(super) staged: Staged,
    store: u16,
    base: u16,
    field: ReceiverField,
    outer: Method,
    inner: Method,
    pub(super) bits: Bits,
    regs: u16,
}

impl Save {
    pub(super) fn select(
        vm: &Vm,
        module: u32,
        path: &[DecodedInst],
        feedback: &FeedbackSnapshot,
        (this, shape): (u8, u32),
        regs: u16,
        staged: Staged,
    ) -> Option<Self> {
        let [write, read, invoke, ret, ..] = path else {
            return None;
        };
        let Op::PutById {
            obj, val: 0, ic, ..
        } = write.op
        else {
            return None;
        };
        let Op::GetById {
            obj: from,
            dst,
            ic: load,
            ..
        } = read.op
        else {
            return None;
        };
        let Op::CallProp0 {
            obj: base,
            dst: out,
            ic: call,
            ..
        } = invoke.op
        else {
            return None;
        };
        if obj != this
            || from != this
            || base != dst
            || ret.op != Op::Ret(out)
            || std::env::var_os("IBEX_JIT_NO_PENDING_LEAVES").is_some()
        {
            return None;
        }
        let store = inline(feedback, shape, ic)?;
        let base = inline(feedback, shape, load)?;
        let epoch = vm.shapes.proto_mutation_epoch;
        let (owner, outer) = method(feedback, module, epoch, call)?;
        // Neither the saved object nor the counter may affect another
        // access. The only overlap allowed is the checked read below.
        if store == base
            || !can_write(vm, shape)
            || [staged.shape, staged.global.0, owner].contains(&shape)
            || [staged.shape, staged.global.0].contains(&owner)
        {
            return None;
        }

        let m = vm.modules.get(module as usize)?;
        let v = m.view();
        let body = |id| {
            let meta = v.function_meta(id)?;
            if !small_method(&meta)
                || m.funcs.get(id as usize)?.code.is_null()
                || !m.jit_despec_pcs[id as usize].is_empty()
            {
                return None;
            }
            let bytes = v.function_code(&meta)?;
            let ops = decode_all(bytes).ok()?;
            distinct_inline_caches(bytes, &ops).then_some((meta.num_regs, ops))
        };
        let (outer_regs, ops) = body(outer.0)?;
        let update = forwarded_update(vm, module, outer.0, owner, &ops)?;
        let field = update.field;
        let result = field.result_slot?;
        if result == staged.number.0
            || result == staged.projection.0
            || update.receiver != staged.shape
        {
            return None;
        }
        let snap = FeedbackSnapshot::capture_with_body(vm, module, outer.0, None, &ops);
        let (_, inner) = method(&snap, module, epoch, update.call_ic)?;
        let (inner_regs, ops) = body(inner.0)?;
        let bits = Bits::select(vm, module, inner.0, &ops, staged)?;
        let regs = regs.checked_add(outer_regs)?.checked_add(inner_regs)?;
        Some(Self {
            staged,
            store,
            base,
            field,
            outer,
            inner,
            bits,
            regs,
        })
    }

    pub(super) fn emit(&self, a: &mut X64Asm<'_>, miss: Label, guards: &mut Guards) {
        let s = self.staged;
        // The enclosing walk has checked the epoch, wrapper shape and
        // flags, and the exact global split. No intervening safepoint.
        if !guards.reserved {
            forward::check_room(a, self.regs, 4, miss);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 4);
            a.jcc(Cc::Be, miss);
        }
        guards.wrapper(a, Rcx);
        a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, 0);
        a.cmp32_ri(SCR0, i32::from(self.base.max(self.store) + 1) << 16);
        a.jcc(Cc::B, miss);
        a.test32_ri(SCR0, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, THIS);
        a.mov_rm32(SCR0, Rbp, s.arg);
        barrier(a, miss);

        let reused = self.load_owner(a, guards, miss);
        if !reused {
            a.mov_rm32_sib(SCR0, R_CAGE, THIS, 1, slot(self.base));
            compact_object(a, miss);
            a.mov32_rr(ARG, SCR0);
            self.field.load_child(a, miss);
            a.cmp32_rr(SCR0, Rcx);
            a.jcc(Cc::Ne, miss);
        }
        guards.check(a, self.outer, ARG, miss);
        guards.check(a, self.inner, Rcx, miss);
        let result = self.field.result_slot.unwrap();
        a.cmp32_mi_sib(R_CAGE, Rcx, 0, i32::from(result + 1) << 16);
        a.jcc(Cc::B, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, Rcx, 1, slot(result));
        compact_object(a, miss);
        a.mov_ri64(Rdi, VAL_PTAG_OBJECT);
        a.or_rr(Rdi, SCR0);

        self.bits.apply(a, s, miss, guards);

        // All guards passed. Fold the two stores to the same numeric
        // slot into the last one. No operation can observe the first.
        a.mov_rm32(SCR1, Rbp, s.projection.1);
        a.mov_mr32_sib(R_CAGE, Rcx, 1, slot(s.projection.0), SCR1);
        a.mov_rm32(SCR1, Rbp, s.arg);
        a.mov_mr32_sib(R_CAGE, THIS, 1, slot(self.store), SCR1);
        if let Some((counter, _)) = self.field.counter {
            if reused {
                a.mov_mr32_sib(R_CAGE, ARG, 1, slot(counter), Gpr::R10);
            } else {
                forward::commit_counter(a, counter);
            }
        }
        a.mov_mr32_sib(R_CAGE, Rcx, 1, slot(s.number.0), SCR0);
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Bits {
    pub(super) mask: u16,
    op: IntBinOp,
}

impl Bits {
    // bit_slots validates the receiver and destination. Also require
    // both actual operands and the same overflow split as the wrapper.
    pub(super) fn select(
        vm: &Vm,
        module: u32,
        id: u32,
        ops: &[DecodedInst],
        staged: Staged,
    ) -> Option<Self> {
        if !bit_method(ops) {
            return None;
        }
        let snap = FeedbackSnapshot::capture_with_body(vm, module, id, None, ops);
        let (read, write) = bit_slots(ops, &snap, staged.shape)?;
        let Op::GetById { dst: old, .. } = ops[1].op else {
            return None;
        };
        let Op::GetGlobalById { dst: key, ic, .. } = ops[2].op else {
            return None;
        };
        let (op, x, y) = match ops[3].op {
            Op::BitAnd { a, b, .. } => (IntBinOp::BitAnd, a, b),
            Op::BitOr { a, b, .. } => (IntBinOp::BitOr, a, b),
            Op::BitXor { a, b, .. } => (IntBinOp::BitXor, a, b),
            _ => return None,
        };
        let IcHint::MonoOwnOverflow {
            shape_id,
            ov_slot: mask,
        } = *snap.ic_hints.get(&ic)?
        else {
            return None;
        };
        let cap = vm
            .modules
            .get(module as usize)?
            .ics_storage
            .get(id as usize)?
            .get(ic as usize)?
            .entries[0]
            .aux_u32;
        if old == key
            || ![(old, key), (key, old)].contains(&(x, y))
            || read != write
            || read != staged.number.0
            || shape_id != staged.global.0
            || cap != u32::from(staged.global.1)
        {
            return None;
        }
        Some(Self { op, mask })
    }

    pub(super) fn apply(self, a: &mut X64Asm<'_>, s: Staged, miss: Label, guards: &Guards) {
        guards.load_staged_input(a, s, self.mask, miss);
        a.mov_rm32(SCR1, Rbp, s.number.1);
        packed_bits(a, self.op);
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static DIRECT_RESUME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

// @ref LLP 0032.003#2.2 — all completed arms have already set RDI
// and SCR1. Skip the local jump when it only jumps to the walk.
pub(super) fn completion(a: &mut X64Asm<'_>, resume: Option<Label>) -> (Label, Label) {
    let done = a.buf.new_label();
    if let Some(target) = resume
        && std::env::var_os("IBEX_JIT_NO_LEAF_JUMP").is_none()
    {
        #[cfg(test)]
        DIRECT_RESUME.set(true);
        return (done, target);
    }
    (done, done)
}

impl Guards {
    // @ref LLP 0032.002#2.2 — on the initial lookup compare the staged
    // argument as usual. On a hit the wrapper has already chosen the arm.
    pub(super) fn object_arm(&mut self, a: &mut X64Asm<'_>) -> Label {
        if let Some((plain, object)) = self.arms.take() {
            #[cfg(test)]
            masks::CHILD_ARMS.set(true);
            a.jcc(Cc::E, plain);
            a.buf.bind(object);
            plain
        } else {
            let plain = a.buf.new_label();
            a.jcc(Cc::E, plain);
            plain
        }
    }

    pub(super) fn literal_only(&mut self, a: &mut X64Asm<'_>, ordinary: Label) {
        if self.arms.is_some() {
            let plain = self.object_arm(a);
            a.jmp(ordinary);
            a.buf.bind(plain);
        } else {
            a.jcc(Cc::Ne, ordinary);
        }
    }

    pub(super) fn save_entry(&self, a: &mut X64Asm<'_>) {
        if self.cursor.is_none() {
            a.push(ARG);
        }
    }

    pub(super) fn restore_entry(&self, a: &mut X64Asm<'_>) {
        if self.cursor.is_none() {
            a.pop(ARG);
            a.lea(SCR2, R_FP, SIZE_CALL_FRAME as i32);
        }
    }

    pub(super) fn wrapper(&self, a: &mut X64Asm<'_>, dst: Gpr) {
        if let Some(root) = self.cursor {
            a.mov_rm32(dst, crate::arch::x86_64::R_ROOTS, root);
        } else {
            a.mov_rm32(dst, SCR2, FP_OFF_THIS_VAL as i32);
        }
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static COUNT_EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Save {
    // @ref LLP 0032.002#2.2 — the walk checked that the owner is writable
    // and distinct from the global object. Keep its tentative counter in
    // R10 across the non-collecting method checks until both writes commit.
    fn load_owner(&self, a: &mut X64Asm<'_>, guards: &Guards, miss: Label) -> bool {
        use crate::arch::x86_64::R_ROOTS;
        use Gpr::R10;
        let Some(r) = guards.records else {
            return false;
        };
        let (shape, cap, owner) = r.roots[0];
        let Some((counter, by)) = self.field.counter else {
            return false;
        };
        if shape != self.field.shape
            || cap <= counter.max(self.field.slot)
            || guards.cursor.is_none()
            || std::env::var_os("IBEX_JIT_NO_CURSOR_UPDATES").is_some()
        {
            return false;
        }
        #[cfg(test)]
        COUNT_EMITTED.set(true);
        a.mov_rm32(ARG, R_ROOTS, i32::from(owner) * 8);
        a.cmp_rm_sib(false, ARG, R_CAGE, THIS, slot(self.base));
        a.jcc(Cc::Ne, miss);
        a.cmp_rm_sib(false, Rcx, R_CAGE, ARG, slot(self.field.slot));
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR0, R_CAGE, ARG, 1, slot(counter));
        check_number(a, miss);
        a.mov_ri32(R10, by * 8);
        a.add32_rr(R10, SCR0);
        a.jcc(Cc::O, miss);
        true
    }
}
