//! @ref LLP 0032.002#2.4 — inline terminal items and preserve a helper frame for nested visits.
pub(super) mod prefix;
pub(super) mod frame;
use super::*;
use crate::snapshot::{FeedbackSnapshot, IcHint};
use ibex_bc::decode::{DecodedOp, decode_all, distinct_inline_caches};

#[derive(Clone, Copy, Debug)]
pub(super) struct List {
    pub(super) id: u32,
    pub(super) cap: u16,
    pub(super) visitor: Method,
    pub(super) visit_slot: u16,
    pub(super) recur_slot: u16,
    count: u16,
    pub(super) frame: Option<frame::Slots>,
}

pub(super) fn select(vm: &Vm, h: &HirFunction, l: &LirFunction, plan: &Plan) -> Option<List> {
    let count = plan.count?;
    if std::env::var_os("IBEX_JIT_NO_COPY_LIST").is_some() {
        return None;
    }
    let unary = |m: &Method| {
        m.shape == 0 && matches!(&h.inst(m.result).op, Call { args, .. } if args.len() == 1)
    };
    let visitor = *l.methods.iter().find(|m| m.id == plan.id && unary(m))?;
    let id = l.methods.iter().find(|m| m.id != plan.id && unary(m))?.id;
    let module = plan.module;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(id)?;
    if meta.flags != 0
        || meta.exc_count != 0
        || meta.num_params != 1
        || meta.num_upvalues != 0
        || meta.code_len > 192
    {
        return None;
    }
    let bytes = view.function_code(&meta)?;
    let ops = decode_all(bytes).ok()?;
    if !distinct_inline_caches(bytes, &ops) {
        return None;
    }
    // A cold second element may have no feedback. Resolve the names on
    // the visitor's guarded shapes in this private copy of the snapshot.
    let snap = feedback(vm, module, id, plan.global, plan.shape, &ops)?;
    let mut cfg = crate::CompileConfig::default();
    cfg.build.skip_profitability = true;
    cfg.build.despec_pcs = m.jit_despec_pcs.get(id as usize)?.clone();
    let (body, mut lir) = crate::build_and_opt_lir(&view, id, &snap, &cfg).ok()?;
    crate::arch::x86_64_method::add_globals(vm, module, &body, &snap, &cfg, &mut lir.methods);
    let tail = tail::select(&body, &lir, visitor, plan, None)?;
    Some(List {
        frame: tail.frame,
        id,
        cap: tail.cap,
        visitor,
        visit_slot: tail.visitor,
        recur_slot: tail.binding,
        count,
    })
}

pub(in super::super) fn feedback(
    vm: &Vm,
    module: u32,
    id: u32,
    global: Global,
    shape: u32,
    ops: &[ibex_bc::decode::DecodedInst],
) -> Option<FeedbackSnapshot> {
    let m = vm.modules.get(module as usize)?;
    let mut snap = FeedbackSnapshot::capture_live(vm, module, id);
    snap.discard_stale_global_reads(vm, ops);
    snap.overflow_caps
        .entry(global.shape)
        .or_insert(u32::from(global.cap));
    for op in ops {
        let (atom, ic, shape_id) = match op.op {
            DecodedOp::GetGlobalById { atom, ic, .. } => (atom, ic, global.shape),
            DecodedOp::GetById { atom, ic, .. } => (atom, ic, shape),
            _ => continue,
        };
        if snap.ic_hints.contains_key(&ic) {
            continue;
        }
        let key = *m.mod_str_atoms.get(atom as usize)?;
        if key == u32::MAX || !vm.shapes.is_valid_id(shape_id) || vm.shapes.is_dict(shape_id) {
            return None;
        }
        let prop = vm.shapes.lookup(shape_id, key)?;
        if prop.attrs & ibex_vm::shape::PROP_ACCESSOR != 0 || prop.slot >= 512 {
            return None;
        }
        let slot = prop.slot as u16;
        let hint = if shape_id == global.shape {
            IcHint::MonoOwnOverflow {
                shape_id,
                ov_slot: slot.checked_sub(global.cap)?,
            }
        } else {
            IcHint::MonoOwnInline { shape_id, slot }
        };
        snap.ic_hints.insert(ic, hint);
    }
    Some(snap)
}

impl List {
    pub(super) fn emit(
        self,
        e: &mut X64Emitter<'_>,
        plan: &Plan,
        p: Method,
        input: ValId,
        hit: Label,
    ) {
        let Loc::RootSlot(root) = e.lir.val_loc[input.0 as usize] else {
            return;
        };
        #[cfg(test)]
        EMITTED_COPY_LIST.set(true);
        let list = i32::from(root) * 8;
        let wrapped = self.wrappers(e, plan, p);
        let mut a = X64Asm::new(&mut e.buf);
        let miss = a.buf.new_label();
        let restore = a.buf.new_label();
        let single = a.buf.new_label();
        a.mov_rm64(SCR0, R_ROOTS, list);
        check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(SCR2, SCR0);
        plan.record(&mut a, self.cap, miss);
        // The helper sees a singleton string as a primitive return. Keep
        // it in its original slot until both the instance and constructor
        // guards have run. Every other non-object retries the actual call.
        let strings = wrapped.filter(|_| std::env::var_os("IBEX_JIT_NO_STRING_LIST").is_none());
        let primitive = strings.as_ref().map(|_| a.buf.new_label());
        child(&mut a, plan.head, primitive.unwrap_or(miss));
        plan.record(&mut a, plan.cap, miss);
        let nonempty = self.frame.map(|_| a.buf.new_label());
        plan.payload_or(&mut a, miss, nonempty.unwrap_or(miss));

        if let Some(text) = primitive {
            let ready = a.buf.new_label();
            a.jmp(ready);
            a.buf.bind(text);
            a.and32_ri(SCR2, SV_TAG_MASK);
            a.cmp32_ri(SCR2, SV_TAG_STRING as i32);
            a.jcc(Cc::Ne, miss);
            a.buf.bind(ready);
        }
        // Reserve through list -> visitor -> constructor. The recursive
        // null call fits within the visitor's register and root budgets.
        p.prepare(&mut a, miss, None);
        a.lea(SCR0, SCR2, 2 * SIZE_CALL_FRAME as i32);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_FRAMES_END as i32);
        a.jcc(Cc::Ae, miss);
        a.lea(
            SCR0,
            SCR3,
            8 * (i32::from(p.regs) + i32::from(self.visitor.regs) + i32::from(plan.regs)),
        );
        a.cmp_rm64(SCR0, R_VM, VM_OFF_REG_STACK_END as i32);
        a.jcc(Cc::A, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, 16 * i32::from(plan.roots));
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        a.cmp32_mi(R_VM, VM_OFF_JIT_DEPTH as i32, C_AOT_MAX_DEPTH as i32 - 2);
        a.jcc(Cc::Ae, miss);
        a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
        a.mov_rm64(SCR0, SCR1, 8 * plan.id as i32);
        a.test_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);

        plan.globals(&mut a, restore);
        a.cmp32_mi_sib(
            R_CAGE,
            Gpr::Rdi,
            SVA_OFF_LEN as i32,
            i32::from(self.visit_slot.max(self.recur_slot)),
        );
        a.jcc(Cc::Be, restore);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(self.visit_slot));
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, restore);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, restore);
        self.visitor.closure(&mut a, restore);
        a.mov_rm32_sib(SCR0, R_CAGE, Gpr::Rdi, 1, slot(self.recur_slot));
        a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT);
        a.cmp32_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, restore);
        a.mov_rm32(SCR0, R_ROOTS, list);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, field(plan.head));
        let singleton = strings.as_ref().map(|_| a.buf.new_label());
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        if singleton.is_some() {
            let tagged = a.buf.new_label();
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::E, tagged);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.and32_ri(SCR0, !SV_TAG_MASK);
            a.buf.bind(tagged);
        }
        a.or_rr(SCR0, SCR1);
        let invalid = InstanceSite::emit(
            &[plan.instance],
            &mut a,
            plan.instance.result,
            singleton.unwrap_or(restore),
            restore,
        )
        .unwrap();
        plan.guard_constructor(&mut a, restore);
        a.mov_rm32(SCR2, R_ROOTS, list);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, field(plan.tail));
        a.cmp32_ri(SCR2, SmallValue::NULL.0 as i32);
        a.jcc(Cc::E, single);
        plan.second(&mut a, self.cap, restore);
        // Keep the first payload private across the second terminal test.
        let unwind = a.buf.new_label();
        a.movq_gpr_xmm(SCR0, F_SCR0);
        a.push(SCR0);
        plan.payload(&mut a, unwind);
        self.publish(&mut a, true, unwind, hit);
        if let Some((entry, wrap)) = singleton.zip(strings) {
            a.buf.bind(entry);
            self.string_list(&mut a, plan, list, wrap, restore);
        }
        if let Some((frame, target)) = self.frame.zip(nonempty) {
            a.buf.bind(target);
            frame.emit(e, plan, self, p, list, hit);
            X64Asm::new(&mut e.buf).jmp(restore);
        }
        let mut a = X64Asm::new(&mut e.buf);
        a.buf.bind(single);
        self.publish(&mut a, false, restore, hit);
        a.buf.bind(unwind);
        a.pop(SCR0);
        a.buf.bind(invalid);
        a.buf.bind(restore);
        a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
        a.buf.bind(miss);
    }

    fn wrappers(
        self,
        e: &X64Emitter<'_>,
        plan: &Plan,
        p: Method,
    ) -> Option<(prefix::Prefix, i32, Label)> {
        let (result, done) = e.wrap_pair?;
        let t = prefix::select(e, self.visitor, plan)?;
        let Loc::RootSlot(first) = e.lir.val_loc[t.first.0 as usize] else {
            return None;
        };
        (t.method.result == p.result && result == t.result).then_some((
            t,
            i32::from(first) * 8,
            done,
        ))
    }

    // @ref LLP 0032.002#2.4 — a primitive visit constructs nothing.
    // The helper and both wrappers still allocate in source order. The
    // earlier visit could have changed the binding of the saved constructor.
    fn string_list(
        self,
        a: &mut X64Asm<'_>,
        plan: &Plan,
        list: i32,
        (t, first, done): (prefix::Prefix, i32, Label),
        miss: Label,
    ) {
        #[cfg(test)]
        EMITTED_STRING_LIST.set(true);
        a.mov_rm32(SCR0, R_ROOTS, list);
        a.cmp32_mi_sib(R_CAGE, SCR0, field(plan.tail), SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR0, R_ROOTS, first);
        crate::arch::x86_64_baseline::access::pairs::pack(a, miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR0);
        a.mov_rm64(SCR0, R_ROOTS, t.head);
        check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov_rm64(SCR0, R_ROOTS, t.ctor);
        check_tag(a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.cmp_rm_sib(false, SCR0, R_CAGE, Gpr::Rdi, slot(plan.global.slot));
        a.jcc(Cc::Ne, miss);
        plan.guard_constructor(a, miss);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 5);
        a.jcc(Cc::Be, miss);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR2, 128);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        // F_SCR1 holds the checked counter update and its storage.
        // No call, collection or guard separates it from the final debit.
        a.movq_gpr_xmm(SCR0, F_SCR1);
        a.mov32_rr(SCR1, SCR0);
        a.sar_imm(SCR0, 32);
        a.mov_mr32_sib(R_CAGE, SCR1, 1, slot(self.count), SCR0);
        a.mov_ri64(SCR1, u64::from(SV_EMPTY_BITS) * 0x100000001);
        for off in [0, 32, 64] {
            frame::header(a, off);
        }
        a.mov_rm32(SCR0, R_ROOTS, list);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, field(plan.head));
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 16, SCR0);
        a.mov_ri32(SCR0, SmallValue::NULL.0 as i32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 20, SCR0);
        frame::Slots::finish(a, t.head, t.param, 5);
        a.jmp(done);
    }

    fn publish(self, a: &mut X64Asm<'_>, two: bool, miss: Label, hit: Label) {
        let bytes = if two { 128 } else { 64 };
        // Entry, visitor and its constructor, and the list constructor.
        // Two items also make a recursive call on the null suffix.
        let ticks = if two { 8 } else { 4 };
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
        a.jcc(Cc::Be, miss);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR1, SCR2, bytes + 32);
        a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR1, SCR0);
        a.jcc(Cc::A, miss);
        a.movq_gpr_xmm(SCR0, F_SCR1);
        a.mov32_rr(SCR1, SCR0);
        a.sar_imm(SCR0, 32);
        if two {
            a.mov_ri32(SCR2, 8);
            a.add32_rr(SCR0, SCR2);
            a.jcc(Cc::O, miss);
            a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        }
        // Every remaining store initializes newly reserved records. No
        // helper or poll can observe the staged counter or the list.
        a.mov_mr32_sib(R_CAGE, SCR1, 1, slot(self.count), SCR0);
        a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
        for off in (0..bytes).step_by(32) {
            a.mov_mr64_sib(R_CAGE, SCR2, 1, off, Gpr::Rdi);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 8, SCR3);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, off + 24, SCR0);
        }
        if two {
            a.pop(SCR1);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, 16, SCR1);
            a.lea(SCR1, SCR2, 64);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 112, SCR2);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, 116, SCR1);
        }
        a.movq_gpr_xmm(SCR1, F_SCR0);
        let start = if two { 32 } else { 0 };
        a.mov_mr64_sib(R_CAGE, SCR2, 1, start + 16, SCR1);
        a.lea(SCR1, SCR2, start);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, start + 48, SCR1);
        a.mov_ri32(SCR1, SmallValue::NULL.0 as i32);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, start + 52, SCR1);
        a.lea(SCR1, SCR2, bytes);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, ticks);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.lea(SCR0, SCR2, bytes - 32);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(hit);
    }
}
