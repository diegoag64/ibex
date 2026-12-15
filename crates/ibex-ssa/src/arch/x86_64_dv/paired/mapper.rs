//! @ref LLP 0032.002#2.2 — complete a string lookup and projection in the caller.
use super::*;
mod tree;
use crate::arch::x86_64_method::lookup;
pub(in crate::arch) use tree::walk::{emit as enter_tree, inline};

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Debug)]
pub(crate) struct Plan {
    pub(super) module: u32,
    pub(super) bytes: std::sync::Weak<[u8]>,
    pub(super) id: u32,
    roots: u16,
    global: Global,
    instance: InstanceSite,
    lookup: Method,
    function_slot: u16,
    shape: u32,
    tree: Option<Box<tree::Tree>>,
    pub(in crate::arch) early: Option<ValId>,
}

impl Plan {
    pub(crate) fn for_caller(
        vm: &Vm,
        module: u32,
        h: &HirFunction,
        lir: &LirFunction,
    ) -> Option<Box<Self>> {
        let eligible = |id| {
            lir.methods.iter().any(|m| {
                m.shape == 0
                    && m.id == id
                    && matches!(&h.inst(m.result).op, Call { args, .. } if args.len() == 2)
            })
        };
        if lir.methods.is_empty()
            || std::env::var_os("IBEX_JIT_NO_MAP_RETURN").is_some()
            || std::env::var_os("IBEX_JIT_NO_INLINE_LOOKUP").is_some()
        {
            return None;
        }
        // The mapper itself can use the proof immediately. Later callers
        // borrow it only for the same live module image.
        if !lir.instances.is_empty()
            && let Some(mut plan) = Self::select(vm, module, h, lir)
        {
            plan.tree = tree::select(vm, h, lir, &plan).map(Box::new);
            return Some(Box::new(plan));
        }
        if let Some(leaf) = lir.leaf_copy.as_ref()
            && leaf.id == h.fn_id
            && lir.predicate.is_some()
            && std::env::var_os("IBEX_JIT_NO_WALK_RESULT").is_none()
            && let Some(plan) = Self::early(vm, module, h, lir)
        {
            return Some(Box::new(plan));
        }
        let plan = vm
            .jit_engine_state
            .as_ref()?
            .downcast_ref::<JitEngine>()?
            .paired
            .mapper
            .as_ref()?;
        (module == plan.module
            && h.fn_id != plan.id
            && eligible(plan.id)
            && std::sync::Arc::ptr_eq(
                &plan.bytes.upgrade()?,
                &vm.modules.get(module as usize)?.bytes,
            ))
        .then(|| plan.clone())
    }

    // @ref LLP 0032.002#2.4 — the mapper may still be cold when its
    // visitor compiles. Try one small binary global outside the direct
    // plans. Require the complete map and helper, including both arms.
    fn early(vm: &Vm, module: u32, h: &HirFunction, l: &LirFunction) -> Option<Self> {
        use crate::arch::{x86_64_baseline::access::pairs, x86_64_method};
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        for call in h.insts.iter().filter(|i| !i.dead) {
            let Call {
                callee,
                this_val,
                ref args,
                ..
            } = call.op
            else {
                continue;
            };
            if args.len() != 2
                || l.methods.iter().any(|e| e.result == call.val)
                || args
                    .iter()
                    .any(|v| !matches!(l.val_loc[v.0 as usize], crate::lir::Loc::RootSlot(_)))
                || !matches!(h.inst(this_val).op, ConstTagged(VAL_ETAG_UNDEFINED))
            {
                continue;
            }
            let id = pairs::global_id(vm, module, h, callee)?;
            let meta = view.function_meta(id)?;
            if meta.code_len > 256 || m.funcs.get(id as usize)?.aot_fn.is_some() {
                return None;
            }
            let mut cfg = crate::CompileConfig::default();
            cfg.build.skip_profitability = true;
            cfg.build.despec_pcs = m.jit_despec_pcs.get(id as usize)?.clone();
            let snap = crate::snapshot::FeedbackSnapshot::capture_live(vm, module, id);
            let (body, mut lir) = crate::build_and_opt_lir(&view, id, &snap, &cfg).ok()?;
            (lir.pairs, lir.instances) = pairs::select(vm, module, &body, &cfg);
            x86_64_method::add_globals(vm, module, &body, &snap, &cfg, &mut lir.methods);
            let mut plan = Self::select(vm, module, &body, &lir)?;
            plan.tree = Some(Box::new(tree::select(vm, &body, &lir, &plan)?));
            plan.early = Some(call.val);
            return Some(plan);
        }
        None
    }

    fn select(vm: &Vm, module: u32, h: &HirFunction, lir: &LirFunction) -> Option<Self> {
        if h.has_exc_handlers || h.entry_bc_pc != 0 {
            return None;
        }
        let entry = h.blocks.first()?;
        let first = Branch::select(entry)?;
        let instance = *lir.instances.iter().find(|i| i.result == first.cond)?;
        let start = live(h, entry).collect::<Vec<_>>();
        let [list, input, g, guard, ctor, inst] = start.as_slice() else {
            return None;
        };
        let (mut global, lhs) = test(h, [g, guard, ctor, inst], first.cond)?;
        let cap = u16::try_from(*h.overflow_caps.get(&global.shape)?).ok()?;
        if !matches!(list.op, EntryReg(0))
            || !matches!(input.op, EntryReg(1))
            || lhs != input.val
            || !global.overflow
            || cap < global.cap
        {
            return None;
        }
        global.cap = cap;
        // Require the entire primitive arm, including the argument order
        // and the precise false comparison. The object arm is optional.
        let branch = &h.blocks[first.no];
        let outcome = Branch::select(branch)?;
        let ops = live(h, branch).collect::<Vec<_>>();
        let [g, guard, read, undef, call, lit, cmp] = ops.as_slice() else {
            return None;
        };
        let LoadObjOverflowSlot { obj, ov_slot, .. } = read.op else {
            return None;
        };
        if !matches!(g.op, LoadGlobal)
            || !matches!(guard.op, GuardObjShape { val, shape_id, min_inline_cap, .. }
                if val == g.val && shape_id == global.shape && min_inline_cap <= cap)
            || obj != guard.val
            || !matches!(undef.op, ConstTagged(VAL_ETAG_UNDEFINED))
            || !matches!(&call.op, Call { callee, this_val, args, .. }
                if *callee == read.val && *this_val == undef.val && args == &[lhs, list.val])
            || !matches!(lit.op, ConstTagged(VAL_ETAG_FALSE))
            || !matches!(cmp.op, TaggedStrictEq { a, b } if a == call.val && b == lit.val)
            || cmp.val != outcome.cond
        {
            return None;
        }
        let lookup = *lir.methods.iter().find(|m| {
            m.result == call.val
                && m.module == module
                && m.shape == 0
                && m.returns_item()
                && m.false_on_null_second()
        })?;
        let shape = lookup.lookup_shape()?;
        let found = &h.blocks[outcome.no];
        let fail = &h.blocks[outcome.yes];
        let body = live(h, found).collect::<Vec<_>>();
        let [check, field] = body.as_slice() else {
            return None;
        };
        if !matches!(check.op, GuardObjShape { val, shape_id, min_inline_cap: 2, .. }
            if val == call.val && shape_id == shape)
            || !matches!(field.op, LoadObjSlot { obj, slot: 1 } if obj == check.val)
            || h.overflow_caps.contains_key(&shape)
            || !found.params.is_empty()
            || !fail.params.is_empty()
            || live(h, fail).next().is_some()
            || !returns(h, found, field.val)
            || !returns(h, fail, lhs)
        {
            return None;
        }
        let image = vm.modules.get(module as usize)?;
        let view = image.view();
        let meta = view.function_meta(h.fn_id)?;
        let code = view.function_code(&meta)?;
        if meta.num_params != 2
            || meta.exc_count != 0
            || meta.num_upvalues != 0
            || meta.flags != 0
            || !ibex_bc::decode::distinct_inline_caches(
                code,
                &ibex_bc::decode::decode_all(code).ok()?,
            )
        {
            return None;
        }
        Some(Self {
            module,
            bytes: std::sync::Arc::downgrade(&image.bytes),
            id: h.fn_id,
            roots: lir.num_root_slots,
            global,
            instance,
            lookup,
            function_slot: ov_slot,
            shape,
            tree: None,
            early: None,
        })
    }
}

// Follow at most three single-value joins, without any intervening effect.
fn returns<'a>(h: &'a HirFunction, mut b: &'a HirBlock, mut v: ValId) -> bool {
    for _ in 0..4 {
        match &b.term {
            Terminator::Return(id) => return *id == v,
            Terminator::Jump {
                target,
                args,
                is_backedge: false,
            } if args == &[v] => {
                b = &h.blocks[target.0 as usize];
                let [param] = b.params.as_slice() else {
                    return false;
                };
                if live(h, b).next().is_some() {
                    return false;
                }
                v = *param;
            }
            _ => return false,
        }
    }
    false
}

pub(super) fn emit(e: &mut X64Emitter<'_>, p: Method, list: ValId, input: ValId, hit: Label) {
    let Some(plan) = e
        .lir
        .mapper
        .as_deref()
        .filter(|q| q.id == p.id && q.module == p.module)
    else {
        return;
    };
    #[cfg(test)]
    EMITTED.set(true);
    let retry = e.buf.new_label();
    let restore = e.buf.new_label();
    e.load_gp(SCR0, input);
    let mut a = X64Asm::new(&mut e.buf);
    check_tag(&mut a, VAL_PTAG_STRING);
    a.jcc(Cc::Ne, retry);
    a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
    a.jcc(Cc::Ne, retry);
    // @ref LLP 0029#3.3 — the saved closure already passed p.closure.
    // Require both published entries and space for both guest windows.
    a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
    a.jcc(Cc::Ae, retry);
    p.check_entry(&mut a, retry, 1);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_FNS as i32);
    a.mov_rm64(SCR1, SCR1, plan.lookup.id as i32 * 8);
    a.test_rr(SCR1, SCR1);
    a.jcc(Cc::E, retry);
    terminal::frame_space(&mut a, p, 1, plan.lookup.regs, retry);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
    a.lea(SCR0, SCR0, i32::from(plan.roots) * 8);
    a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
    a.jcc(Cc::A, retry);
    // @ref LLP 0032.003#2.3 — same-shape writes can replace either slot.
    // From here on RDI no longer holds the original evaluated closure.
    let g = plan.global;
    global_slots(
        &mut a,
        g.shape,
        g.cap,
        g.slot.max(plan.function_slot),
        restore,
    );
    for (reg, k) in [(SCR2, g.slot), (SCR0, plan.function_slot)] {
        a.mov_rm32_sib(reg, R_CAGE, Gpr::Rdi, 1, slot(k));
        a.test32_ri(reg, SV_TAG_MASK);
        a.jcc(Cc::Ne, restore);
        a.test32_rr(reg, reg);
        a.jcc(Cc::E, restore);
    }
    plan.instance.primitive(&mut a, restore);
    plan.lookup.closure(&mut a, restore);
    e.load_gp(SCR0, list);
    let mut a = X64Asm::new(&mut e.buf);
    check_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, restore);
    a.mov32_rr(SCR2, SCR0);
    e.load_gp(SCR0, input);
    let mut a = X64Asm::new(&mut e.buf);
    a.mov32_rr(SCR0, SCR0);
    lookup::probe(&mut a, plan.shape, lookup::Output::Payload, restore);
    a.jmp(hit);
    a.buf.bind(restore);
    a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT);
    a.buf.bind(retry);
}

#[cfg(test)]
impl Plan {
    pub(in crate::arch) fn has_tree(&self) -> bool {
        self.tree.is_some()
    }
}
