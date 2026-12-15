//! @ref LLP 0032.002#2.4 — short calls of the descending argument fold.
use super::*;
pub(in crate::arch) mod terminal;
use ibex_vm::abi::VmState;
use std::mem::offset_of;

// Only a cost estimate. The caller still evaluates both arguments and
// guards the actual saved closure at each site, even when the IDs agree.
pub(crate) fn nested(vm: &Vm, module: u32, code: &[DecodedInst]) -> bool {
    if code.len() > 48 || !code.iter().any(|d| matches!(d.op, Op::GetByVal { .. })) {
        return false;
    }
    code.windows(4).any(|p| {
        let Op::GetGlobalById {
            atom, dst: outer, ..
        } = p[0].op
        else {
            return false;
        };
        let Op::GetGlobalById {
            atom: other,
            dst: inner,
            ..
        } = p[1].op
        else {
            return false;
        };
        let (callee, dst) = match p[2].op {
            Op::Call1 { callee, dst, .. } | Op::Call2 { callee, dst, .. } => (callee, dst),
            _ => return false,
        };
        atom == other
            && outer != inner
            && callee == inner
            && dst != outer
            && matches!(p[3].op,Op::Call1 { callee,a0,.. } if callee == outer && a0 == dst)
            && global_value(vm, module, atom)
                .and_then(|v| forward::closure(vm, module, v))
                .and_then(|cl| {
                    vm.modules[module as usize]
                        .funcs
                        .get(cl.header.extra as usize)
                })
                .is_some_and(|f| f.pad0 == 5)
    }) && std::env::var_os("IBEX_JIT_NO_INLINE_FOLD").is_none()
        && std::env::var_os("IBEX_JIT_NO_NESTED_FOLD").is_none()
}

pub(super) fn add(vm: &Vm, module: u32, h: &HirFunction, sites: &mut Vec<Site>) {
    if sites.len() < 4 && std::env::var_os("IBEX_JIT_NO_INLINE_FOLD").is_none() {
        for i in h.insts.iter().filter(|i| !i.dead) {
            if let HirOp::Call {
                callee,
                args,
                this_val,
                ..
            } = &i.op
                && (1..=2).contains(&args.len())
                && matches!(h.inst(*this_val).op, HirOp::ConstTagged(VAL_ETAG_UNDEFINED))
                && let Some(site) = select(vm, module, h, *callee, i.val)
            {
                sites.push(site);
                if sites.len() == 4 {
                    break;
                }
            }
        }
    }
}

fn select(vm: &Vm, module: u32, h: &HirFunction, callee: ValId, result: ValId) -> Option<Site> {
    let fold = global_id(vm, module, h, callee)?;
    fold_site(vm, module, fold, result)
}
fn fold_site(vm: &Vm, module: u32, fold: u32, result: ValId) -> Option<Site> {
    let m = vm.modules.get(module as usize)?;
    let f = m.funcs.get(fold as usize)?;
    // @ref LLP 0007.019#2.2 — handler-free verified argument loop.
    if f.pad0 != 5
        || f.code.is_null()
        || f.aot_fn.is_some()
        || f.num_regs < 2
        || f.num_params != 0
        || f.num_ics != 1
    {
        return None;
    }
    let view = m.view();
    let code = decode_all(view.function_code(&view.function_meta(fold)?)?).ok()?;
    let atom = code.iter().find_map(|d| match d.op {
        Op::GetGlobalById { atom, ic: 0, .. } => Some(atom),
        _ => None,
    })?;
    let constructor = Global::hint(vm, module, fold, 0)?;
    constructor.check_key(vm, module, atom)?;
    let cl = forward::closure(vm, module, global_value(vm, module, atom)?)?;
    let ctor = m.funcs.get(cl.header.extra as usize)?;
    if ctor.pad0 != 3
        || ctor.num_params != 2
        || ctor.num_regs < 2
        || ctor.num_ics != 2
        || ctor.flags != 0
        || ctor.code.is_null()
        || ctor.aot_fn.is_some()
    {
        return None;
    }
    Some(Site {
        result,
        module,
        regs: f.num_regs.checked_add(ctor.num_regs)?,
        layout: Layout::sample(vm, cl)?,
        kind: Kind::Arguments { fold, constructor },
    })
}

#[cfg(test)]
thread_local! {
    pub(super) static NESTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl X64Emitter<'_> {
    fn pack_fold_inputs(&mut self, args: &[ValId], miss: Label) {
        // Scratch belongs to the ordinary call and is reloaded on failure.
        for (i, &v) in args.iter().rev().enumerate() {
            self.load_gp(SCR0, v);
            let mut a = X64Asm::new(&mut self.buf);
            pack(&mut a, miss);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16 + i as i32 * 4, SCR0);
        }
    }

    pub(in crate::arch) fn emit_argument_fold(
        &mut self,
        dst: ValId,
        args: &[ValId],
    ) -> Option<Label> {
        let &site = self.lir.pairs.iter().find(|p| p.result == dst)?;
        let Kind::Arguments { .. } = site.kind else {
            return None;
        };
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        const {
            assert!(ibex_heap::object_size(12) == 64);
        }
        self.pack_fold_inputs(args, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        records(&mut a, site, args.len() as i32, false, None, miss);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        a.xor32_rr(SCR0, SCR0);
        a.jmp(done);
        a.buf.bind(miss);
        Some(done)
    }
}

fn records(
    a: &mut X64Asm<'_>,
    site: Site,
    n: i32,
    nested: bool,
    prefix: Option<(u16, usize)>,
    miss: Label,
) {
    let Kind::Arguments { fold, constructor } = site.kind else {
        unreachable!()
    };
    // Sequential calls share a maximum depth, but charge both entries
    // and both loops. The unary call also needs its own arguments shape.
    let count = n + i32::from(nested);
    // A terminal caller additionally needs a frame, one call tick and
    // the same fresh, unreachable cells before either fold allocates.
    let more = i32::from(prefix.is_some());
    let (slots, cells) = prefix.unwrap_or_default();
    let extra = 16 * cells as i32;
    let ticks = 1 + 2 * n + 3 * i32::from(nested) + more;
    guard_closure(a, fold, miss);
    a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, site.module as i32);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
    a.jcc(Cc::Ne, miss);
    for at in [VM_OFF_AOT_DEPTH, VM_OFF_JIT_DEPTH] {
        a.cmp32_mi(R_VM, at as i32, C_AOT_MAX_DEPTH as i32 - 1 - more);
        a.jcc(Cc::Ae, miss);
    }
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
    a.jcc(Cc::Be, miss);
    a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
    guard_frames(
        a,
        miss,
        2 + more,
        i32::from(site.regs) + i32::from(slots),
        SCR3,
    );
    a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.mov_rm32(SCR1, R_VM, offset_of!(VmState, args_cache_epoch) as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi(R_VM, offset_of!(VmState, args_shapes) as i32 + 4 * n, 0);
    a.jcc(Cc::E, miss);
    if nested && n != 1 {
        a.cmp32_mi(R_VM, offset_of!(VmState, args_shapes) as i32 + 4, 0);
        a.jcc(Cc::E, miss);
    }
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_FNS as i32);
    a.test_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    for id in [fold, site.layout.id] {
        a.mov_rm64(SCR1, SCR0, id as i32 * 8);
        a.test_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, miss);
    }
    if prefix.is_some() {
        terminal::global(a, constructor, fold, 0, miss);
    } else {
        constructor.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
    }
    crate::arch::x86_64_call::guard_known_closure(a, site.layout.id, miss);
    site.layout.guard(a, miss, 12);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR0, SCR2, 64 * count + extra);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);

    // No guard or safepoint separates initialization and publication.
    if cells > 0 {
        const {
            assert!(std::mem::size_of::<ibex_heap::UpvalCell>() == 16);
        }
        a.mov_ri32(SCR0, CELL_UPVAL_CELL as i32);
        a.mov_ri32(SCR1, SV_UNDEFINED_BITS as i32);
        for j in 0..cells as i32 {
            a.mov_mr64_sib(R_CAGE, SCR2, 1, j * 16, SCR0);
            a.mov_mr64_sib(R_CAGE, SCR2, 1, j * 16 + UPVAL_OFF_VALUE as i32, SCR1);
        }
        a.add_ri32(SCR2, extra);
    }
    let empty = crate::arch::x86_64::F_SCR0;
    let bits = u64::from(SV_EMPTY_BITS) * 0x100000001;
    if nested {
        a.mov_ri64(SCR0, bits);
        a.movq_xmm_gpr(empty, SCR0);
        a.punpcklqdq(empty, empty);
    }
    a.mov_ri32(SCR1, SmallValue::NULL.0 as i32);
    for i in 0..count {
        if i > 0 {
            a.mov32_rr(SCR1, SCR2);
            a.add_ri32(SCR2, 64);
        }
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 0, Rdi);
        a.mov_mr64_sib(R_CAGE, SCR2, 1, 8, SCR3);
        if i == n {
            // Outer unary call wraps the inner result in a new list.
            a.mov32_rr(SCR0, SCR1);
            a.mov_ri32(SCR1, SmallValue::NULL.0 as i32);
        } else {
            a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16 + 4 * i);
        }
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 16, SCR0);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 20, SCR1);
        if nested {
            // Cover the last ten slots with three stores. The final two
            // stores overlap by two slots, both holding the empty sentinel.
            for off in [24, 40, 48] {
                a.movdqu_mr_sib(R_CAGE, SCR2, 1, off, empty);
            }
        } else {
            a.mov_ri64(SCR0, bits);
            for off in (24..64).step_by(8) {
                a.mov_mr64_sib(R_CAGE, SCR2, 1, off, SCR0);
            }
        }
    }
    a.lea(SCR1, SCR2, 64);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub_ri32(SCR1, ticks);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR1);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR2);
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.4 — two saved references to the same fold.
    // The undefined receiver is the only live intervening instruction.
    // Any miss retries the inner call with its original snapshot.
    pub(in crate::arch) fn double_fold(
        &mut self,
        first: &crate::hir::HirInst,
        rest: &[crate::hir::InstId],
    ) -> Option<usize> {
        let HirOp::Call {
            callee,
            args,
            deopt,
            ..
        } = &first.op
        else {
            return None;
        };
        let &site = self.lir.pairs.iter().find(|p| p.result == first.val)?;
        let Kind::Arguments { fold, .. } = site.kind else {
            return None;
        };
        let mut live = rest
            .iter()
            .enumerate()
            .map(|(i, id)| (i, &self.hir.insts[id.0 as usize]))
            .filter(|(_, i)| !i.dead);
        let (_, undef) = live.next()?;
        let (end, outer) = live.next()?;
        let HirOp::Call {
            callee: second,
            args: one,
            this_val,
            ..
        } = &outer.op
        else {
            return None;
        };
        if *second != *callee
            || one.as_slice() != [first.val]
            || *this_val != undef.val
            || !matches!(undef.op, HirOp::ConstTagged(VAL_ETAG_UNDEFINED))
            || !self.lir.pairs.iter().any(|p| {
                p.result == outer.val
                    && matches!(p.kind, Kind::Arguments { fold: id, .. } if id == fold)
            })
            || std::env::var_os("IBEX_JIT_NO_DOUBLE_FOLD").is_some()
        {
            return None;
        }
        let miss =
            self.alloc_deopt_stub_with_reason(*deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP);
        #[cfg(test)]
        NESTED.set(true);
        self.pack_fold_inputs(args, miss);
        self.load_gp(SCR0, *callee);
        records(
            &mut X64Asm::new(&mut self.buf),
            site,
            args.len() as i32,
            true,
            None,
            miss,
        );
        X64Asm::new(&mut self.buf).sub_ri32(SCR0, 64);
        self.store_gp(first.val, SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
        self.store_gp(undef.val, SCR1);
        X64Asm::new(&mut self.buf).add_ri32(SCR0, 64);
        self.store_gp(outer.val, SCR0);
        Some(1 + end)
    }
}
