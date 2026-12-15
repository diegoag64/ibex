//! @ref LLP 0032.002#2.2 — enter small prototype methods with a normal guest frame.
mod base_case;
pub(crate) mod named_self;
pub(super) mod lookup;
pub(crate) mod choices;
mod fields;
mod prepare;
pub(crate) mod packed_loop;
pub(crate) mod reads;
pub(crate) mod traversal;
use super::x86_64_update::conditional::indexed::leaf;
mod overflow;
use super::x86_64_baseline::access::{append::Append, excluded::Excluded};
pub(crate) mod short_leaf;
use super::x86_64::{F_SCR0, OFF_FM_PTR, OFF_TMP_OUT, R_CAGE, R_FP, R_ROOTS, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter};
use super::x86_64_enc::{Cc, Gpr, X64Asm};
use super::{Label, x86_64_products::ProductCall};
use crate::CompileConfig;
use crate::abi::*;
use crate::hir::{HirFunction, HirOp, ValId};
use crate::snapshot::{FeedbackSnapshot, IcHint, classify_live_pic};
use ibex_vm::Vm;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Method {
    pub(super) result: ValId,
    pub(super) module: u32,
    pub(super) id: u32,
    // Zero denotes a saved global closure with no receiver lookup.
    pub(super) shape: u32,
    pub(super) epoch: u32,
    slot: u16,
    overflow: bool,
    pub(super) regs: u16,
    cache: Option<i32>,
    pub(in crate::arch) append: Option<Append>,
    pub(in crate::arch) excluded: Option<Excluded>,
    base_case: Option<base_case::Return>,
    pub(super) product: Option<ProductCall>,
}

pub(crate) fn select(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    snap: &FeedbackSnapshot,
    cfg: &CompileConfig,
    predicate: bool,
) -> Vec<Method> {
    let mut plans = vec![];
    if !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || !snap.live_realm
        || module != vm.state.cur_module_id
        || !cfg.build.despec_pcs.is_empty()
        || std::env::var_os("IBEX_JIT_NO_DIRECT_METHOD").is_some()
    {
        return plans;
    }
    let Some(m) = vm.modules.get(module as usize) else {
        return plans;
    };
    let Some(pics) = m.ics_storage.get(hir.fn_id as usize) else {
        return plans;
    };
    let loaded = std::env::var_os("IBEX_JIT_NO_LOADED_METHOD").is_none();
    let wide = std::env::var_os("IBEX_JIT_NO_MORE_ARGS").is_none();
    let chain = crate::driver_jit::method_chain::member(vm, module, hir.fn_id);
    for i in hir.insts.iter().filter(|i| !i.dead) {
        let (ic, args) = match &i.op {
            HirOp::CallProp { ic, args, .. } => (*ic, args),
            HirOp::Call {
                callee,
                this_val,
                args,
                ..
            } if loaded => {
                let HirOp::GetById { ic, obj, .. } = hir.inst(*callee).op else {
                    continue;
                };
                if obj != *this_val {
                    continue;
                }
                (ic, args)
            }
            _ => continue,
        };
        // @ref LLP 0032.002#2.2 — cap unrolled argument copies and frame fill.
        let max_regs = match args.len() {
            1 if predicate => 16,
            0..=2 => 12,
            3..=8 if wide => 32,
            _ => continue,
        };
        let max_regs = if chain { 48 } else { max_regs };
        let Some(pic) = pics.get(ic as usize) else {
            continue;
        };
        let start = plans.len();
        collect_methods(vm, module, pic, i.val, args.len(), max_regs, &mut plans);
        if matches!(i.op, HirOp::Call { .. }) {
            let (earlier, added) = plans.split_at_mut(start);
            for p in added {
                let proof = earlier.iter().filter(|q| q.id == p.id).find_map(|q| q.product);
                p.product = ProductCall::select(vm, module, p.id, hir, args, cfg, proof);
                if args.len() == 2 && p.product.is_none() {
                    p.excluded = Excluded::select(vm, module, p.id);
                }
            }
        }
        if matches!(i.op, HirOp::CallProp { .. }) && args.len() == 1 {
            for p in &mut plans[start..] {
                p.append = Append::select(vm, module, p.id, p.shape);
            }
        }
        if plans.len() == 4 {
            return plans;
        }
    }
    plans
}

pub(crate) use base_case::add_globals;
pub(crate) use prepare::add_flag_methods;

pub(crate) fn conditional_update(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    methods: &[Method],
    cfg: &CompileConfig,
) -> Option<Box<super::x86_64_update::conditional::Plan>> {
    use super::x86_64_update::conditional;
    methods.iter().find_map(|p| {
        let plan = match &hir.inst(p.result).op {
            HirOp::Call { args, .. } if args.len() == 2 =>
                conditional::select(vm, module, hir, p.result, p.id, p.shape, cfg),
            HirOp::CallProp { args, .. } if args.len() == 1 =>
                conditional::indexed::select(vm, module, p.id, p.shape, cfg),
            _ => None,
        };
        plan.map(Box::new)
    })
}

pub(super) fn collect_methods(
    vm: &Vm,
    module: u32,
    pic: &ibex_vm::abi::Pic4,
    result: ValId,
    argc: usize,
    max_regs: u16,
    plans: &mut Vec<Method>,
) {
    let Some(m) = vm.modules.get(module as usize) else {
        return;
    };
    for e in pic.entries {
        if e.shape_id == 0 {
            break;
        }
        let mut one = ibex_vm::abi::Pic4::default();
        one.entries[0] = e;
        let Some(IcHint::ProtoJsMethod {
            recv_shape_id,
            proto_mutation_epoch,
            fn_id,
            holder_slot,
            holder_is_overflow,
            proto_hops: 1,
        }) = classify_live_pic(
            vm,
            &one,
            vm.shapes.proto_epoch & 0x00ff_ffff,
            vm.shapes.proto_mutation_epoch,
        )
        else {
            continue;
        };
        let Some(f) = m.funcs.get(fn_id as usize) else {
            continue;
        };
        if f.code.is_null()
            || f.flags & ibex_bc::FUNC_FLAG_CLASS_CTOR != 0
            || f.aot_fn.is_some()
            || f.num_regs > max_regs
            || fn_id > i32::MAX as u32 / 8
        {
            continue;
        }
        let regs = f.num_regs.max(argc as u16);
        plans.push(Method {
            result,
            module,
            id: fn_id,
            shape: recv_shape_id,
            epoch: proto_mutation_epoch,
            slot: holder_slot,
            overflow: holder_is_overflow,
            regs,
            cache: None,
            append: None,
            excluded: None,
            base_case: None,
            product: None,
        });
        if plans.len() == 4 {
            return;
        }
    }
}

// SCR3 points to the reserved guest registers.
pub(super) fn fill_unused(a: &mut X64Asm<'_>, start: i32, regs: u16, temp: Gpr) {
    let end = i32::from(regs);
    if start < end {
        a.mov_ri64(temp, VAL_ETAG_UNDEFINED);
        if end - start >= 2 {
            a.movq_xmm_gpr(F_SCR0, temp);
            a.punpcklqdq(F_SCR0, F_SCR0);
            for i in (start..end - 1).step_by(2) {
                a.movdqu_mr(SCR3, i * 8, F_SCR0);
            }
        }
        if (end - start) & 1 != 0 {
            a.mov_mr64(SCR3, (end - 1) * 8, temp);
        }
    }
}

// SCR0 points to the caller metadata and SCR2 to the new guest frame.
pub(super) fn continuation(a: &mut X64Asm<'_>, parent: Gpr, post: u32) {
    a.mov_rm64(SCR3, SCR0, FM_OFF_ICS as i32);
    a.mov_mr64(SCR2, FP_OFF_SAVED_ICS as i32, SCR3);
    a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
    a.add_ri32(SCR0, post as i32);
    a.mov_mr64(SCR2, FP_OFF_SAVED_IP as i32, SCR0);
    a.mov_rm64(SCR0, parent, FP_OFF_REGS as i32);
    a.mov_mr64(SCR2, FP_OFF_SAVED_REGS as i32, SCR0);
}

// @ref LLP 0032.002#2.2 — shorten the native call chain, but keep
// both guest frames if the final call pauses, throws or collects.
#[derive(Clone, Debug)]
pub(crate) struct Forward {
    result: ValId,
    test: u16,
    global: (u32, u16, Option<u16>),
    equal: bool,
    target: u16,
    constant: u64,
    out: u8,
    post: u32,
    children: Vec<Method>,
    // First root of the traced child pairs, reserved only after proving
    // the walk has checked this receiver field and overflow layout.
    pub(in crate::arch) walk_cache: Option<i32>,
    fields: Option<Box<fields::Fields>>,
    extra_inputs: bool,
    input_offset: Option<i32>,
    pub(in crate::arch) dispatch: Option<super::x86_64_update::predicate::Dispatch>,
    pub(in crate::arch) leaves: Vec<Option<Box<leaf::Leaf>>>,
}

pub(crate) fn select_forward(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    lir: &mut crate::lir::LirFunction,
    cfg: &CompileConfig,
) -> Option<Forward> {
    use ibex_bc::decode::{DecodedOp as Op, decode_all, distinct_inline_caches};
    let p = lir.methods.iter().find(|p| p.cache.is_some())?;
    if !matches!(&hir.inst(p.result).op, HirOp::CallProp { args, .. } if args.is_empty())
        || std::env::var_os("IBEX_JIT_NO_FORWARD_CALL").is_some()
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(p.id)?;
    if meta.num_params != 0
        || meta.exc_count != 0
        || meta.flags != 0
        || meta.num_upvalues != 0
        || meta.code_len > 128
        || p.id >= i32::MAX as u32 / SIZE_FUNC_EXEC_META as u32
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let code = decode_all(bytes).ok()?;
    if !distinct_inline_caches(bytes, &code) {
        return None;
    }
    // Follow just the taken edge of a numeric comparison. The other
    // arm keeps the normal entry and can include arbitrary effects.
    let [start, get, global, cmp, branch, ..] = code.as_slice() else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: x,
        ic: left,
        ..
    } = get.op
    else {
        return None;
    };
    let Op::GetGlobalById {
        dst: y, ic: right, ..
    } = global.op
    else {
        return None;
    };
    let (a, b, dst, eq) = match cmp.op {
        Op::Eq { a, b, dst } => (a, b, dst, true),
        Op::Neq { a, b, dst } => (a, b, dst, false),
        _ => return None,
    };
    let (pc, equal) = match branch.op {
        Op::JFalse { cond, target } if cond == dst => (target, !eq),
        Op::JTrue { cond, target } if cond == dst => (target, eq),
        _ => return None,
    };
    if obj != this || [x, y, dst].contains(&this) || x == y || (x, y) != (a, b) || pc <= branch.pc {
        return None;
    }
    let idx = code.iter().position(|d| d.pc == pc)?;
    let [literal, load, call, ret, ..] = &code[idx..] else {
        return None;
    };
    let (arg, constant) = match literal.op {
        Op::LoadNull(r) => (r, VAL_ETAG_NULL),
        Op::LoadUndef(r) => (r, VAL_ETAG_UNDEFINED),
        Op::LoadTrue(r) => (r, VAL_ETAG_TRUE),
        Op::LoadFalse(r) => (r, VAL_ETAG_FALSE),
        Op::LoadZero(r) => (r, 0),
        Op::LoadI8 { dst, imm } => (dst, f64::from(imm).to_bits()),
        Op::LoadI32 { dst, imm } => (dst, f64::from(imm).to_bits()),
        _ => return None,
    };
    let Op::GetById {
        obj,
        dst: child,
        ic: field,
        ..
    } = load.op
    else {
        return None;
    };
    let Op::CallProp1 {
        dst: out,
        obj: base,
        a0,
        ic: site,
        ..
    } = call.op
    else {
        return None;
    };
    if obj != this
        || [this, child].contains(&arg)
        || child != base
        || a0 != arg
        || ret.op != Op::Ret(out)
    {
        return None;
    }
    let pics = m.ics_storage.get(p.id as usize)?;
    let lookup = |ic: u8| {
        let pic = pics.get(ic as usize)?;
        classify_live_pic(vm, pic, vm.shapes.proto_epoch & 0x00ff_ffff, p.epoch)
    };
    let slot = |ic| match lookup(ic)? {
        IcHint::MonoOwnInline { shape_id, slot } if shape_id == p.shape => Some(slot),
        _ => None,
    };
    let global = match lookup(right)? {
        IcHint::MonoOwnInline { shape_id, slot } => (shape_id, slot, None),
        IcHint::MonoOwnOverflow { shape_id, ov_slot } => (
            shape_id,
            ov_slot,
            Some(u16::try_from(pics[right as usize].entries[0].aux_u32).ok()?),
        ),
        _ => return None,
    };
    let mut children = vec![];
    collect_methods(
        vm,
        module,
        pics.get(site as usize)?,
        p.result,
        1,
        12,
        &mut children,
    );
    children.retain(|child| m.funcs[child.id as usize].flags == 0);
    if children.is_empty() {
        return None;
    }
    let mut plan = Forward {
        result: p.result,
        test: slot(left)?,
        target: slot(field)?,
        global,
        equal,
        constant,
        out,
        post: ret.pc as u32,
        children,
        walk_cache: None,
        fields: None,
        extra_inputs: false,
        input_offset: None,
        dispatch: None,
        leaves: vec![],
    };
    if super::x86_64_update::can_write(vm, p.shape)
        && std::env::var_os("IBEX_JIT_NO_FORWARD_FIELDS").is_none()
    {
        // Every overflow global must use the exact same inline/overflow
        // split as the tested global. Shape alone does not establish it.
        let compatible = |ic| {
            let hint = lookup(ic)?;
            if matches!(hint, IcHint::MonoOwnOverflow { .. })
                && Some(pics[ic as usize].entries[0].aux_u32) != global.2.map(u32::from)
            {
                return None;
            }
            Some(hint)
        };
        plan.fields =
            fields::select(&plan, p.shape, &code[5..=idx + 1], this, arg, compatible).map(Box::new);
    }
    if std::env::var_os("IBEX_JIT_NO_WALK_CALL").is_none()
        && let Some(end) = lir
            .num_root_slots
            .checked_add(2 * plan.children.len() as u16)
        && let Some(proof) = super::x86_64_update::predicate::walk_proves(
            hir,
            lir,
            p.result,
            (p.shape, p.epoch),
            plan.test,
            plan.target,
            plan.global,
        )
    {
        plan.walk_cache = Some(i32::from(lir.num_root_slots) * 8);
        lir.num_root_slots = end;
        if matches!(constant, VAL_ETAG_NULL | VAL_ETAG_UNDEFINED)
            && std::env::var_os("IBEX_JIT_NO_FORWARD_LEAVES").is_none()
        {
            let staged = plan.fields.as_deref().and_then(|f| f.staged(p.shape, global));
            plan.leaves = plan.children.iter()
                .map(|child| leaf::select(vm, module, child.id, child.shape, (p.regs, staged), cfg))
                .collect();
        }
        if let Some(mut d) = proof.dispatch
            && plan.leaves.iter().flatten().all(|l| d.bounds.include(l, p.epoch))
        {
            d.reserve(lir, plan.leaves.iter().any(Option::is_some));
            if plan.leaves.iter().all(Option::is_some) {
                d.reserve_children(lir, plan.leaves.len(), plan.fields.is_some());
            }
            plan.extra_inputs = d.reserved() && std::env::var_os("IBEX_JIT_NO_WALK_INPUT").is_none();
            plan.dispatch = Some(d);
            plan.input_offset = plan.reserve_inputs(lir);
        }
    }
    Some(plan)
}

#[cfg(test)]
thread_local! {
    pub(super) static CHILD_JUMP: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    pub(super) static OMITTED_CHILD_FRAME: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl Forward {
    fn child_regs(&self) -> i32 {
        self.children
            .iter()
            .map(|p| i32::from(p.regs))
            .max()
            .unwrap()
    }

    fn emit(
        &self,
        a: &mut X64Asm<'_>,
        wrapper: Method,
        early: bool,
        pending: Option<fields::Deferred>,
    ) -> Option<Label> {
        let checked = self.walk_cache.is_some();
        let late = pending.and_then(|frame| frame.late);
        use Gpr::{R8, R9, R10, Rcx, Rdi};
        let skip = a.buf.new_label();
        // A late frame reads the checked receiver and closures only on fallback.
        // Publish the frame only after finishing any deferred setup.
        // The caller has saved its live caller-saved registers, so
        // R8–R10 and RCX are free until the ordinary invoke/restore.
        let (_, slot, capacity) = self.global;
        self.comparison_inputs(a, skip, early);
        if self.fields.is_some() {
            a.mov32_rr(SCR3, SCR0);
        }
        let base = if capacity.is_some() {
            SVA_OFF_DATA
        } else {
            OBJ_OFF_SLOTS
        };
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, base as i32 + 4 * i32::from(slot));
        // The raw comparison can reject a case early. Both tags must
        // still validate before the result can select a branch.
        let other = if self.equal { Cc::Ne } else { Cc::E };
        if self.fields.is_none() {
            a.cmp32_rr(SCR0, R8);
            a.jcc(other, skip);
        }
        for r in [R8, SCR0] {
            if checked && (r == R8 || self.checked_globals()) {
                continue;
            }
            a.mov32_rr(SCR1, r);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, skip);
        }
        if let Some(fields) = &self.fields {
            fields.stage(a, skip, self, other, base as i32, late);
        }
        if early {
            a.mov32_rr(R8, Rcx);
        } else {
            a.mov_rm32_sib(
                R8,
                R_CAGE,
                R10,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.target),
            );
        }
        let hits = self.probe_child(a, late, skip);
        a.cmp8_mi_sib(R_CAGE, R8, 0, CELL_OBJECT);
        a.jcc(Cc::Ne, skip);
        a.mov_rm32_sib(Rcx, R_CAGE, R8, 1, 4);
        a.mov_rm32_sib(SCR0, R_CAGE, R8, 1, OBJ_OFF_PROTO as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, skip);
        if self.dispatch.is_none() {
            a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
            a.jcc(Cc::Ne, skip);
        }
        if early {
            if late.is_none() {
                a.mov_rm64(SCR3, SCR2, FP_OFF_REGS as i32);
            }
        } else {
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
            a.jcc(Cc::Be, skip);
            a.lea(SCR3, SCR2, SIZE_CALL_FRAME as i32);
            a.cmp_rm64(SCR3, R_VM, VM_OFF_FRAMES_END as i32);
            a.jcc(Cc::Ae, skip);
            a.mov_rm64(SCR3, SCR2, FP_OFF_REGS as i32);
            a.lea(Rdi, SCR3, 8 * (i32::from(wrapper.regs) + self.child_regs()));
            a.cmp_rm64(Rdi, R_VM, VM_OFF_REG_STACK_END as i32);
            a.jcc(Cc::A, skip);
        }
        if late.is_none() {
            a.add_ri32(SCR3, 8 * i32::from(wrapper.regs));
        }
        // The outer method guard checked the shared mutation epoch.
        // No helper or safepoint separates it from this live lookup.
        let mut found = None;
        let mut guards = leaf::Guards::new(self.dispatch.map(|d| d.bounds));
        for (i, p) in self.children.iter().enumerate() {
            let next = a.buf.new_label();
            a.cmp32_ri(Rcx, p.shape as i32);
            a.jcc(Cc::Ne, next);
            let pair = self.walk_cache.map(|off| off + i as i32 * 16);
            if let Some(off) = pair {
                let dst = late.is_none().then_some(SCR0);
                p.cached(a, skip, off, Rdi, dst, self.dispatch.is_some());
            } else {
                guard_slot(a, skip, p.slot, p.overflow);
                p.closure(a, skip);
            }
            a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
            a.mov_rm64(SCR1, SCR1, 8 * p.id as i32);
            a.test_rr(SCR1, SCR1);
            a.jcc(Cc::E, skip);
            if let Some(frame) = pending {
                if let Some(hit) = hits.get(i) {
                    hit.remember(a, &mut guards);
                    frame.try_leaf(a, self, i, skip, &mut guards);
                    // An older receiver need not own the last cached closure.
                    a.jmp(skip);
                    a.buf.bind(next);
                    continue;
                }
                frame.try_leaf(a, self, i, skip, &mut guards);
                if let Some(frame) = late {
                    frame.child(a, wrapper, pair.unwrap() + 8);
                }
            }
            a.mov_ri64(
                R10,
                u64::from(p.id) | (u64::from(p.regs) << 32) | (u64::from(self.out) << 48),
            );
            fill_unused(a, 1, p.regs, Rdi);
            let target = *found.get_or_insert_with(|| a.buf.new_label());
            a.jmp(target);
            a.buf.bind(next);
        }
        a.buf.bind(skip);
        if let Some(frame) = late {
            frame.wrapper(a, wrapper);
        } else {
            a.mov_rr(SCR1, R9);
        }
        if let Some(frame) = pending {
            frame.complete(a, wrapper);
        }
        // @ref LLP 0032.002#2.2 — when every child either finishes inline
        // or retries the wrapper, no branch can publish a child frame.
        if found.is_none() && early && std::env::var_os("IBEX_JIT_NO_OMIT_FRAME").is_none() {
            #[cfg(test)]
            OMITTED_CHILD_FRAME.set(true);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, SCR2);
            return guards.forwarded;
        }
        let done = a.buf.new_label();
        a.jmp(done);
        // Only the return instruction remains in the wrapper. A pause
        // resumes the child and writes its result into the wrapper's
        // destination. The caller still owns the outer call's exit map.
        if let Some(found) = found {
            a.buf.bind(found);
        }
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        if let Some(fields) = &self.fields {
            fields.commit(a);
        } else {
            a.mov_ri64(Rdi, self.constant);
            a.mov_mr64(SCR3, 0, Rdi);
        }
        a.mov_ri64(Rdi, VAL_PTAG_OBJECT);
        if !checked {
            a.or_rr(SCR0, Rdi);
        }
        a.or_rr(R8, Rdi);
        let off = SIZE_CALL_FRAME as i32;
        a.mov_mr64(SCR2, off + FP_OFF_CLOSURE as i32, SCR0);
        a.mov_mr64(SCR2, off + FP_OFF_THIS_VAL as i32, R8);
        a.mov_mr64(SCR2, off + FP_OFF_FN_ID as i32, R10);
        a.mov_mr64(SCR2, off + FP_OFF_REGS as i32, SCR3);
        a.mov_ri64(SCR0, 1 | (u64::from(wrapper.module) << 32));
        a.mov_mr64(SCR2, off + FP_OFF_ARGC as i32, SCR0);
        if let Some(frame) = pending {
            frame.complete(a, wrapper);
        }
        a.mov_rr(R8, SCR2);
        a.add_ri32(SCR2, off);
        a.mov_rm64(SCR0, R_VM, VM_OFF_FUNCS as i32);
        a.add_ri32(SCR0, wrapper.id as i32 * SIZE_FUNC_EXEC_META as i32);
        continuation(a, R8, self.post);
        if early {
            a.buf.bind(done);
        }
        a.mov_mr64(R_VM, VM_OFF_FP as i32, SCR2);
        if !early {
            a.buf.bind(done);
        }
        guards.forwarded
    }
}

// @ref LLP 0032.002#2.2 — reserve two traced roots only in a loop with
// a monomorphic direct call. They start as undefined in the prologue.
pub(crate) fn cache_loop_method(h: &HirFunction, l: &mut crate::lir::LirFunction) {
    use crate::hir::Terminator::*;
    if l.methods.is_empty()
        || !h.blocks.iter().any(|b| {
            matches!(
                b.term,
                Branch {
                    then_backedge: true,
                    ..
                } | Branch {
                    else_backedge: true,
                    ..
                } | Jump {
                    is_backedge: true,
                    ..
                }
            )
        })
        || std::env::var_os("IBEX_JIT_NO_LOOP_METHOD").is_some()
    {
        return;
    }
    let Some(roots) = l.num_root_slots.checked_add(2) else {
        return;
    };
    for i in 0..l.methods.len() {
        let m = l.methods[i];
        if matches!(h.inst(m.result).op, HirOp::CallProp { .. })
            && m.overflow
            && l.methods.iter().filter(|p| p.result == m.result).count() == 1
        {
            l.methods[i].cache = Some(i32::from(l.num_root_slots) * 8);
            l.num_root_slots = roots;
            break;
        }
    }
}

// @ref LLP 0029#3.4 — read the live direct prototype and leave the compact object in SCR0.
pub(super) fn guard_method_slot(
    a: &mut X64Asm<'_>,
    miss: Label,
    shape: u32,
    epoch: u32,
    slot: u16,
    overflow: bool,
    call: bool,
) {
    guard_receiver(a, miss, shape, epoch, call);
    guard_holder(a, miss);
    guard_slot(a, miss, slot, overflow);
}

fn guard_receiver(a: &mut X64Asm<'_>, miss: Label, shape: u32, epoch: u32, call: bool) {
    super::x86_64_call::check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, miss);
    if call {
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);
    }
    a.mov32_rr(SCR0, SCR0);
    guard_receiver_offset(a, miss, shape, epoch);
}

// SCR0 holds a checked, zero-extended object offset. Validate the live header and epoch.
pub(super) fn guard_receiver_offset(a: &mut X64Asm<'_>, miss: Label, shape: u32, epoch: u32) {
    a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi_sib(R_CAGE, SCR0, 4, shape as i32);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, epoch as i32);
    a.jcc(Cc::Ne, miss);
}

pub(super) fn guard_holder(a: &mut X64Asm<'_>, miss: Label) {
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_OBJECT);
    a.jcc(Cc::Ne, miss);
}

pub(super) fn guard_slot(a: &mut X64Asm<'_>, miss: Label, slot: u16, overflow: bool) {
    let base = if overflow {
        a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
        SVA_OFF_DATA
    } else {
        a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
        OBJ_OFF_SLOTS
    };
    a.cmp32_ri(SCR1, i32::from(slot));
    a.jcc(Cc::Be, miss);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, (base + 4 * slot as usize) as i32);
    const { assert!(SV_TAG_OBJECT == 0) }
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
}

impl Method {
    pub(super) fn identity(&self, a: &mut X64Asm<'_>, out: u8, argc: u64) {
        // Two little-endian word stores include the zero call_len byte.
        const {
            assert!(FP_OFF_NUM_REGS == FP_OFF_FN_ID + 4);
            assert!(FP_OFF_DST_REG == FP_OFF_FN_ID + 6);
            assert!(FP_OFF_CALL_LEN == FP_OFF_FN_ID + 7);
            assert!(FP_OFF_MOD_ID == FP_OFF_ARGC + 4);
        }
        a.mov_ri64(
            SCR0,
            u64::from(self.id) | (u64::from(self.regs) << 32) | (u64::from(out) << 48),
        );
        a.mov_mr64(SCR2, FP_OFF_FN_ID as i32, SCR0);
        a.mov_ri64(SCR0, argc | (u64::from(self.module) << 32));
        a.mov_mr64(SCR2, FP_OFF_ARGC as i32, SCR0);
    }

    // @ref LLP 0029#3.4 — read the closure from the current direct prototype.
    pub(super) fn guard(&self, a: &mut X64Asm<'_>, miss: Label, call: bool) {
        guard_receiver(a, miss, self.shape, self.epoch, call);
        if call && let Some(off) = self.cache {
            guard_holder(a, miss);
            self.cached(a, miss, off, SCR3, Some(Gpr::Rdi), false);
            return;
        }
        self.load_closure(a, miss);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        if call {
            a.mov_rr(Gpr::Rdi, SCR0);
        }
    }

    // @ref LLP 0032.002#2.2 — reserve RDI for the actual tagged closure.
    // Leave the entry in SCR1, next frame in SCR2 and its register base in SCR3.
}

impl X64Emitter<'_> {
    // @ref LLP 0032.002#2.2 — probe the prototype before evaluating arguments.
    // The usual lookup handles every miss and materializes any getter result.
    pub(super) fn lookup_method(&mut self, dst: ValId, obj: ValId, done: Label) {
        let Some(p) = self.lir.methods.iter().find(|p| {
            p.shape != 0
                && matches!(self.hir.inst(p.result).op, HirOp::Call { callee, .. } if callee == dst)
        }) else {
            return;
        };
        if std::env::var_os("IBEX_JIT_NO_EARLY_LOOKUP").is_some() {
            return;
        }
        self.try_direct_step(*p, obj);
        let mut a = X64Asm::new(&mut self.buf);
        let miss = a.buf.new_label();
        p.guard(&mut a, miss, false);
        a.jmp(done);
        self.buf.set_section(super::Section::Far);
        self.buf.bind(miss);
        self.load_gp(SCR0, obj);
    }

    // @ref LLP 0032.001#2.2 — an immediate return has no live continuation.
    // Only the paused caller can consume registers. The suspended child
    // will provide the destination, which the exit table also omits.
    fn return_mask(&self, dst: ValId, out: u8) -> Option<(u8, u16)> {
        let (HirOp::Call { deopt, .. } | HirOp::CallProp { deopt, .. }) = self.hir.inst(dst).op
        else {
            return None;
        };
        let regs = &self.hir.deopts[deopt as usize].reg_map;
        if regs
            .iter()
            .any(|&(_, v)| matches!(self.hir.inst(v).op, HirOp::VirtualObj { .. }))
            || std::env::var_os("IBEX_JIT_NO_RETURN_MASK").is_some()
        {
            return None;
        }
        let locs = regs
            .iter()
            .filter_map(|&(r, v)| (r != out).then_some(self.lir.val_loc[v.0 as usize]));
        Some(crate::lir::caller_save_masks(locs))
    }

    pub(super) fn emit_method(
        &mut self,
        dst: ValId,
        obj: ValId,
        args: &[ValId],
        out: u8,
        post: u32,
        carry: Option<super::x86_64_products::Carry>,
    ) -> Option<Label> {
        // A shared inherited call cannot supply a single shape to indexed updates.
        let inherited = self.lir.traversal.iter().find(|t| t.method.result == dst);
        let mut choices = self
            .lir
            .methods
            .iter()
            .copied()
            .filter(|p| p.result == dst)
            .chain(inherited.map(|path| path.method))
            .peekable();
        choices.peek()?;
        // Rematerializing captures can clobber the entry and frame during argument copies.
        if post > i32::MAX as u32
            || args.iter().any(|v| {
                matches!(
                    self.lir.val_loc[v.0 as usize],
                    crate::lir::Loc::RematUpval(_)
                )
            })
        {
            return None;
        }
        // @ref LLP 0032.002#2.2 — forward the result slot on an immediate return.
        let forward = !self.hir.has_exc_handlers
            && self.hir.blocks.iter().any(|b| {
                matches!(b.term, crate::hir::Terminator::Return(v) if v == dst)
                    && b.insts.last() == Some(&self.hir.inst(dst).id)
            })
            && std::env::var_os("IBEX_JIT_NO_RETURN_FORWARD").is_none();
        let mask = forward.then(|| self.return_mask(dst, out)).flatten();
        let saved = mask.unwrap_or_else(|| self.lir.caller_mask(dst));
        let hit = self.buf.new_label();
        let nested = self
            .lir
            .forward
            .as_ref()
            .filter(|n| !forward && n.result == dst);
        let early = nested.filter(|n| {
            n.walk_cache.is_some() && std::env::var_os("IBEX_JIT_NO_EARLY_WALK").is_none()
        });
        let dispatch = early.filter(|n| n.dispatch.is_some());
        for p in choices {
            let miss = self.buf.new_label();
            if matches!(self.hir.inst(dst).op, HirOp::Call { .. }) {
                // Argument evaluation can rebind the method. Use the saved closure and receiver.
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
                a.mov_rr(SCR0, Gpr::Rdi);
                super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
                a.jcc(Cc::Ne, miss);
                a.mov32_rr(SCR0, SCR0);
                p.closure(&mut a, miss);
                if let Some(scan) = p.excluded {
                    self.emit_excluded(scan, args, p.module, p.epoch, hit);
                }
                self.emit_mismatch(p, args, miss, hit);
                self.emit_short_leaf(p, args, miss, hit);
                self.emit_conditional_update(p.result, p.id, p.shape, args, hit);
            } else if let Some(path) = inherited {
                self.load_gp(SCR0, obj);
                path.guard(&mut X64Asm::new(&mut self.buf), miss);
            } else {
                self.load_gp(SCR0, obj);
                if let Some(n) = dispatch {
                    let entry = self.buf.new_label();
                    self.walk_entry = Some(super::x86_64_update::predicate::Entry::new(entry, p));
                    n.walk_lookup(&mut X64Asm::new(&mut self.buf), p, miss, entry);
                } else if self.repeat_wrapper(p, args, miss, hit) {
                    continue;
                } else {
                    p.guard(&mut X64Asm::new(&mut self.buf), miss, true);
                }
                self.emit_indexed_update(p.id, p.shape, args, hit);
            }
            let reserved = self.prepare_walk(p, miss, early);
            if let Some(ret) = p.base_case {
                self.emit_base_case(ret, args, hit);
                if matches!(ret, base_case::Return::Type(_)) {
                    self.buf.bind(miss);
                    continue;
                }
            }
            if let Some(plan) = p.append {
                self.emit_append_call(plan, args[0], p.epoch, miss, hit);
                self.buf.bind(miss);
                continue;
            }
            if let Some(product) = p.product {
                self.emit_product_call(product, args, miss, hit, carry);
                self.buf.bind(miss);
                continue;
            }
            // @ref LLP 0032.002#2.2 — no effects between the checked walk
            // and the wrapper. Start the field reads before frame initialization.
            if let Some(n) = early {
                debug_assert!(args.is_empty() && n.global.2.is_some());
                self.emit_save_caller_regs(saved.0, saved.1);
                if dispatch.is_none() {
                    n.preload(&mut X64Asm::new(&mut self.buf));
                }
            }
            let pending = early
                .filter(|n| n.leaves.iter().any(Option::is_some))
                .map(|n| self.defer_walk(n, post, out));
            let mut a = X64Asm::new(&mut self.buf);
            if pending.is_none() {
                a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            }
            for (i, &v) in args.iter().enumerate() {
                let src = if let crate::lir::Loc::GpReg(r) = self.lir.val_loc[v.0 as usize] {
                    super::x86_64::ALLOC_GP[r as usize]
                } else {
                    self.load_gp(SCR0, v);
                    SCR0
                };
                X64Asm::new(&mut self.buf).mov_mr64(SCR3, i as i32 * 8, src);
            }
            let mut a = X64Asm::new(&mut self.buf);
            if pending.is_none() {
                fill_unused(&mut a, args.len() as i32, p.regs, SCR0);
            }
            if !reserved { a.mov_mr64(SCR2, FP_OFF_REGS as i32, SCR3); }
            if pending.is_none() {
                a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
                continuation(&mut a, R_FP, post);
            }
            if pending.and_then(|f| f.late).is_none() {
                a.mov_mr64(SCR2, FP_OFF_CLOSURE as i32, Gpr::Rdi);
                a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
                a.mov_mr64(SCR2, FP_OFF_THIS_VAL as i32, SCR0);
            }
            if pending.is_none() {
                p.identity(&mut a, out, args.len() as u64);
            }
            if early.is_none() {
                a.mov_mr64(R_VM, VM_OFF_FP as i32, SCR2);
                self.emit_save_caller_regs(saved.0, saved.1);
            }
            if let Some(n) = nested
                && let Some(label) = n.emit(&mut X64Asm::new(&mut self.buf), p, early.is_some(), pending)
            {
                self.walk_entry.as_mut().unwrap().forwarded = Some(label);
            }
            let mut a = X64Asm::new(&mut self.buf);
            let joined = if forward && p.id == self.hir.fn_id && p.shape == 0 { a.forward_walk() } else { None };
            Self::invoke_direct(&mut a, forward);
            if let Some(done) = joined { a.buf.bind(done); }
            if let Some(frame) = pending {
                self.buf.bind(frame.returned);
            }
            if forward {
                // A suspended callee still needs the exact caller snapshot.
                let pause = self.buf.new_label();
                let mut a = X64Asm::new(&mut self.buf);
                a.cmp32_ri(Gpr::Rax, STATUS_BUDGET);
                a.jcc(Cc::E, pause);
                a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
                self.emit_epilogue_return_eax();
                self.buf.bind(pause);
            }
            if let Some((gp, fp)) = mask {
                self.emit_restore_caller_regs(gp, fp);
                X64Asm::new(&mut self.buf).mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
            } else {
                self.restore_direct_caller(saved);
            }
            X64Asm::new(&mut self.buf).jmp(hit);
            self.buf.bind(miss);
        }
        Some(hit)
    }
}

#[cfg(test)]
mod tests;
