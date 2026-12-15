//! @ref LLP 0032.003#2.1 — inline guarded field methods in call-heavy callers.
use super::*;
mod comparison;
mod decision;
mod filtered;
mod join;
pub(super) mod reset;
mod scan;
mod setter;
pub(crate) mod stores;
mod transfer;
use crate::hir::{HirFunction, HirOp, ValId};
use ibex_bc::decode::distinct_inline_caches;
use ibex_vm::abi::Pic4;

#[derive(Clone, Copy, Debug)]
enum Leaf {
    Field,
    Access(Read),
    Pop(ObjectSlot),
    Store(Global, ObjectSlot),
    Transfer(transfer::Transfer),
    Compare(comparison::Compare),
    Decision(usize),
}

#[derive(Clone, Copy, Debug)]
struct Arm {
    first: ObjectSlot,
    limit: u16,
    leaf: Leaf,
    regs: u16,
}

#[derive(Clone, Debug)]
pub(crate) struct Site {
    result: ValId,
    epoch: u32,
    arms: Vec<Arm>,
    updates: Vec<stores::Update>,
    write: Option<ObjectSlot>,
    forwarded: Option<Box<setter::Forward>>,
    decisions: Vec<decision::Plan>,
    empty: Option<(u32, u16)>,
    argument: Option<ValId>,
    filtered: Option<Box<filtered::Plan>>,
    step: Option<Box<scan::Step>>,
}

impl Site {
    pub(super) fn queue_method(
        &self, result: ValId, field: ObjectSlot, epoch: u32,
    ) -> Option<(u16, Option<ObjectSlot>)> {
        if result != self.result || self.epoch != epoch || self.argument.is_some() {
            return None;
        }
        let arm = self.arms.iter().find(|a| a.first == field)?;
        match arm.leaf {
            Leaf::Access(Read::Length) => Some((arm.regs, None)),
            Leaf::Pop(slot) => Some((arm.regs, Some(slot))),
            _ => None,
        }
    }

    pub(crate) fn has_decisions(&self) -> bool {
        !self.decisions.is_empty()
    }

    pub(crate) fn is_predicate(&self) -> bool {
        self.arms.iter().all(|a| matches!(a.leaf, Leaf::Access(Read::NotObject)))
    }
}

pub(super) fn receiver_field(vm: &Vm, module: u32, shape: u32, atom: u16) -> Option<ObjectSlot> {
    let m = vm.modules.get(module as usize)?;
    let key = *m.mod_str_atoms.get(atom as usize)?;
    if key == u32::MAX {
        return None;
    }
    let prop = vm.shapes.lookup(shape, key)?;
    (prop.attrs & ibex_vm::shape::PROP_ACCESSOR == 0 && prop.slot < 512).then_some(ObjectSlot {
        shape,
        slot: prop.slot as u16,
    })
}

fn method_for_shape(vm: &Vm, module: u32, id: u32, ic: u8, shape: u32) -> Option<u32> {
    let m = vm.modules.get(module as usize)?;
    let pic = m.ics_storage.get(id as usize)?.get(ic as usize)?;
    let mut one = Pic4::default();
    one.entries[0] = *pic.entries.iter().find(|p| p.shape_id == shape)?;
    let IcHint::ProtoJsMethod { fn_id, .. } = classify_live_pic(
        vm,
        &one,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    Some(fn_id)
}

fn arm(vm: &Vm, module: u32, id: u32, shape: u32) -> Option<Arm> {
    let m = vm.modules.get(module as usize)?;
    let v = m.view();
    let meta = v.function_meta(id)?;
    if meta.num_params != 0
        || meta.exc_count != 0
        || meta.num_upvalues != 0
        || meta.flags != 0
        || meta.code_len > 80
        || m.funcs.get(id as usize)?.aot_fn.is_some()
        || m.funcs.get(id as usize)?.code.is_null()
    {
        return None;
    }
    let bytes = v.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    if !distinct_inline_caches(bytes, &body) {
        return None;
    }
    let [start, read, tail @ .., last] = body.as_slice() else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let own_slot = |atom| receiver_field(vm, module, shape, atom);
    // @ref LLP 0032.003#2.1 — receiver reset to an integer from a live binding.
    if let Op::GetGlobalById {
        dst: owner, ic: gi, ..
    } = read.op
        && let [get, put] = tail
        && let Op::GetById {
            obj: base,
            dst,
            ic: fi,
            ..
        } = get.op
        && let Op::PutById { obj, val, atom, .. } = put.op
        && last.op == Op::RetUndef
        && (obj, val, base) == (this, dst, owner)
        && this != dst
        && this != owner
    {
        let first = own_slot(atom)?;
        if !crate::arch::x86_64_update::can_write(vm, shape) {
            return None;
        }
        let leaf = Leaf::Store(
            Global::hint(vm, module, id, gi)?,
            ObjectSlot::own(vm, module, id, fi)?,
        );
        return Some(Arm {
            first,
            limit: first.slot,
            leaf,
            regs: meta.num_regs,
        });
    }
    let Op::GetById { obj, dst, atom, .. } = read.op else {
        return None;
    };
    if obj != this {
        return None;
    }
    // The method may serve several shapes or have a cold arm. Resolve the
    // data slot separately for each caller shape, even for the first read.
    let first = own_slot(atom)?;
    let (leaf, limit) = match tail {
        [] if last.op == Op::Ret(dst) => (Leaf::Field, first.slot),
        [call] if matches!(call.op, Op::CallProp0 { .. }) => {
            let Op::CallProp0 {
                dst: out,
                obj,
                atom,
                ic,
            } = call.op
            else {
                return None;
            };
            if dst != obj
                || last.op != Op::Ret(out)
                || v.string_to_rust(u32::from(atom))? != "pop"
                || std::env::var_os("IBEX_JIT_NO_POP").is_some()
            {
                return None;
            }
            let method = ObjectSlot::prototype(vm, module, id, ic, BuiltinId::ArrayPop)?;
            (Leaf::Pop(method), first.slot)
        }
        _ => {
            let (kind, limit) = describe(vm, module, id, &body, first)?;
            if !matches!(kind, Read::Length | Read::Compare { .. } | Read::NotObject) {
                return None;
            }
            (Leaf::Access(kind), limit)
        }
    };
    Some(Arm {
        first,
        limit,
        leaf,
        regs: meta.num_regs,
    })
}

// @ref LLP 0032.002#2.4 — a wide method can process an indexed
// argument and produce an element. Credit a compiled target inside the
// loop even when calls in the setup and cleanup dominate the static count.
pub(crate) fn indexed_call(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> bool {
    use Op::*;
    if code.len() > 80 || module != vm.state.cur_module_id {
        return false;
    }
    let m = &vm.modules[module as usize];
    let view = m.view();
    let candidate = |pos: usize| -> Option<()> {
        let Call {
            base,
            argc: argc @ 3..=8,
            dst,
        } = code[pos].op
        else {
            return None;
        };
        if !matches!(code.get(pos + 1)?.op, PutByVal { val, .. } if val == dst) {
            return None;
        }
        let receiver = base.checked_add(1)?;
        let end = receiver.checked_add(argc)?;
        let (start, ic) = code[..pos]
            .iter()
            .rev()
            .take(12)
            .find_map(|op| match op.op {
                GetById { dst, obj, ic, .. } if dst == base && obj == receiver => Some((op.pc, ic)),
                _ => None,
            })?;
        if !code[..pos]
            .iter()
            .rev()
            .take_while(|d| d.pc > start)
            .any(|d| matches!(d.op, GetByVal {dst,..} if dst > receiver && dst <= end))
            || !code[pos + 2..]
                .iter()
                .any(|d| d.op.jump_target().is_some_and(|target| target <= start))
        {
            return None;
        }
        let IcHint::ProtoJsMethod {
            fn_id,
            proto_hops: 1,
            ..
        } = ObjectSlot::hint(vm, module, id, ic)?
        else {
            return None;
        };
        m.jit_fns.get(fn_id as usize)?.as_ref()?;
        let callee = view.function_meta(fn_id)?;
        let caller = view.function_meta(id)?;
        (callee.flags == 0
            && callee.num_params == u16::from(argc)
            && callee.num_regs <= 32
            && caller.exc_count == 0
            && distinct_inline_caches(view.function_code(&caller)?, code))
        .then_some(())
    };
    (0..code.len()).any(|pos| candidate(pos).is_some())
        && [
            "INDEXED_CALL",
            "DIRECT_METHOD",
            "LOADED_METHOD",
            "MORE_ARGS",
        ]
        .iter()
        .all(|name| std::env::var_os(format!("IBEX_JIT_NO_{name}")).is_none())
}

// A single call per entry needs more traffic to repay full compilation.
pub(crate) const SELECTOR_WARMUP: u16 = 2048;

// @ref LLP 0032.003#2.1 — the first method guards a more expensive
// operation on the same receiver. Its callee may still be warming up.
fn guarded_call(code: &[DecodedInst], pics: &[Pic4]) -> Option<()> {
    let [load, call, branch, ..] = code else {
        return None;
    };
    let Op::LoadThis(this) = load.op else {
        return None;
    };
    let Op::CallProp0 { obj, dst, ic, .. } = call.op else {
        return None;
    };
    let Op::JFalse { cond, target } = branch.op else {
        return None;
    };
    if dst != cond || dst == this || obj != this || target <= branch.pc {
        return None;
    }
    let next = code.get(code.binary_search_by_key(&target, |d| d.pc).ok()?)?;
    let Op::CallProp1 {
        obj, ic: second, ..
    } = next.op
    else {
        return None;
    };
    if obj != this {
        return None;
    }
    let shape = pics.get(ic as usize)?.entries[0].shape_id;
    let next_shape = pics.get(second as usize)?.entries[0].shape_id;
    (shape != 0 && next_shape != 0).then_some(())
}

// Distinct ICs tie the observed prototype to this named lookup. Return
// the extra samples requested before admission (zero for a ready loop).
pub(crate) fn candidate(
    pics: &[Pic4],
    bytes: &[u8],
    code: &[DecodedInst],
    passed_precheck: bool,
) -> Option<u16> {
    if code.len() <= 56
        && guarded_call(code, pics).is_some()
        && !code
            .iter()
            .any(|d| d.op.jump_target().is_some_and(|t| t <= d.pc))
        && distinct_inline_caches(bytes, code)
        && std::env::var_os("IBEX_JIT_NO_GUARDED_CALL").is_none()
    {
        return Some(SELECTOR_WARMUP);
    }
    if passed_precheck || code.len() > 48 {
        return None;
    }
    if !code
        .iter()
        .any(|d| d.op.jump_target().is_some_and(|t| t < d.pc))
    {
        let Op::LoadThis(this) = code.first()?.op else {
            return None;
        };
        if crate::build_inline_helpers::repeated_methods(code)
            && distinct_inline_caches(bytes, code)
        {
            return Some(SELECTOR_WARMUP);
        }
        let Op::CallProp0 { obj, dst, ic, .. } = code.get(1)?.op else {
            return None;
        };
        if this != obj
            || !matches!(code.get(2)?.op, Op::GetById {obj,..} | Op::PutById {obj,..} if obj==dst)
            || pics.get(ic as usize)?.entries[0].shape_id == 0
        {
            return None;
        }
        return (code.len() <= 12
            && distinct_inline_caches(bytes, code)
            && std::env::var_os("IBEX_JIT_NO_BRANCH_READS").is_none())
        .then_some(SELECTOR_WARMUP);
    }
    let mut mono = true;
    let mut count = 0;
    for d in code {
        if let Op::CallProp0 { ic, .. } = d.op {
            let pic = pics.get(ic as usize)?;
            if pic.entries[0].shape_id != 0 {
                count += 1;
                mono &= pic.entries[1].shape_id == 0;
            }
        }
    }
    (count >= 3
        && distinct_inline_caches(bytes, code)
        && std::env::var_os("IBEX_JIT_NO_LOOP_METHODS").is_none())
    .then_some(if mono { 384 } else { 0 })
}

// A conditional call on an element may still have no feedback when
// the enclosing loop is hot. Give the filtered path one chance to run.
pub(crate) fn sample_more(code: &[DecodedInst], pics: &[Pic4]) -> bool {
    use Op::*;
    // Give large call chains time to observe more than the first record shape.
    if pics.len() > 32 && crate::build_calls::factory_loop(code) {
        return true;
    }
    if code.len() > 64 || pics.len() > 32 {
        return false;
    }
    code.windows(4).any(|p| {
        let (GetByVal { dst: item, .. } | CallProp1 { dst: item, .. }) = p[0].op else {
            return false;
        };
        let (Eq { a, dst, .. } | Neq { a, dst, .. }) = p[1].op else {
            return false;
        };
        a == item
            && item != dst
            && matches!(p[2].op, JTrue { cond, .. } | JFalse { cond, .. } if cond == dst)
            && matches!(p[3].op, CallProp0 { obj, ic, .. } if obj == item
                && pics.get(ic as usize).is_some_and(|pic| pic.entries[1].shape_id == 0))
            && code
                .iter()
                .any(|d| d.pc > p[3].pc && d.op.jump_target().is_some_and(|t| t <= p[0].pc))
    }) && std::env::var_os("IBEX_JIT_NO_INDEX_METHODS").is_none()
}

// A previously declined loop must inline at least half the calls.
// Already profitable indexed loops require a separate proof for writes.
pub(crate) fn select(
    vm: &Vm,
    module: u32,
    hir: &HirFunction,
    cfg: &crate::CompileConfig,
) -> Option<Vec<Site>> {
    if module != vm.state.cur_module_id
        || !cfg.optimize
        || !cfg.build.specialize_pic_shapes
        || hir.has_exc_handlers
        || hir.guarded_method_update
        || !cfg.build.despec_pcs.is_empty()
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let indexed = !cfg.build.method_loop;
    let guarded_calls = !indexed && std::env::var_os("IBEX_JIT_NO_GUARDED_CALL").is_none();
    // @ref LLP 0032.003#2.1 — at most one entry predicate guards the whole loop.
    let entry_test = if indexed
        && hir.num_ics <= 64
        && let crate::hir::Terminator::Branch { cond, .. } = hir.blocks.first()?.term
        && let HirOp::ToTruthy(value) = hir.inst(cond).op
        && let HirOp::CallProp { obj, .. } = hir.inst(value).op
        && matches!(hir.inst(obj).op, HirOp::LoadThis)
        && std::env::var_os("IBEX_JIT_NO_LOOP_PREDICATE").is_none()
    {
        Some(value)
    } else {
        None
    };
    if indexed && hir.num_ics > 32 && entry_test.is_none() {
        return None;
    }
    let epoch = vm.shapes.proto_mutation_epoch;
    let pics = m.ics_storage.get(hir.fn_id as usize)?;
    let repeated = !indexed && !hir.insts.iter().any(|i| matches!(i.op, HirOp::FuelCheck { .. })) && {
        let v = m.view();
        let bytes = v.function_code(&v.function_meta(hir.fn_id)?)?;
        let code = decode_all(bytes).ok()?;
        crate::build_inline_helpers::repeated_methods(&code) && distinct_inline_caches(bytes, &code)
    };
    use crate::hir::Terminator;
    let loop_writes = !indexed
        && !repeated
        && hir.blocks.iter().any(|b| {
            matches!(
                b.term,
                Terminator::Branch {
                    then_backedge: true,
                    ..
                } | Terminator::Branch {
                    else_backedge: true,
                    ..
                } | Terminator::Jump {
                    is_backedge: true,
                    ..
                }
            )
        });
    let transfers = loop_writes && std::env::var_os("IBEX_JIT_NO_CHILD_TRANSFER").is_none();
    let mut remaining = if loop_writes && stores::updates_enabled() {
        2
    } else {
        0
    };
    let mut sites = Vec::new();
    let mut calls = 0;
    let mut cases = 0;
    let mut loop_seen = false;
    for i in hir.insts.iter().filter(|i| !i.dead) {
        let entry_predicate = entry_test == Some(i.val);
        let mut arg = None;
        let mut write = None;
        let mut forwarded = None;
        let mut decisions = Vec::new();
        let mut empty = None;
        let ic = match &i.op {
            HirOp::CallProp { ic, args, obj, .. } if args.is_empty() => {
                if indexed
                    && !entry_predicate
                    && (hir.num_ics > 32
                        || !matches!(hir.inst(*obj).op, HirOp::LoadPackedValuesElem { .. }))
                {
                    continue;
                }
                *ic
            }
            HirOp::CallProp { ic, args, .. } if repeated && args.len() == 1 => {
                arg = Some(args[0]);
                *ic
            }
            HirOp::CallProp { .. } | HirOp::Call { .. } => {
                calls += 1;
                continue;
            }
            HirOp::FuelCheck { .. } => {
                loop_seen = true;
                continue;
            }
            _ => continue,
        };
        calls += 1;
        let mut arms = Vec::new();
        let mut updates = Vec::new();
        for entry in pics.get(ic as usize)?.entries {
            if entry.shape_id == 0 {
                break;
            }
            let mut one = Pic4::default();
            one.entries[0] = entry;
            let Some(IcHint::ProtoJsMethod { recv_shape_id, fn_id, .. }) =
                classify_live_pic(vm, &one, vm.shapes.proto_epoch & 0x00ff_ffff, epoch)
            else {
                continue;
            };
            let plan = if arg.is_some() {
                if let Some((read, target, extra)) =
                    setter::select(vm, module, fn_id, recv_shape_id, arms.len())
                {
                    if !arms.is_empty() && write != Some(target) {
                        continue;
                    }
                    if let Some(extra) = extra {
                        if forwarded.is_some() {
                            continue;
                        }
                        forwarded = Some(Box::new(extra));
                    }
                    write = Some(target);
                    read
                } else if write.is_none()
                    && let Some(read) = comparison::select(vm, module, fn_id, recv_shape_id)
                {
                    read
                } else if write.is_none() && decisions.len() < 2
                    && let Some((arm, plan)) =
                        decision::select(vm, module, fn_id, recv_shape_id, decisions.len())
                {
                    decisions.push(plan);
                    arm
                } else {
                    if empty.is_none() && let Some(n) = join::empty(vm, module, fn_id) {
                        empty = Some((recv_shape_id, n));
                    }
                    continue;
                }
            } else {
                let Some(read) = arm(vm, module, fn_id, recv_shape_id).or_else(|| {
                    if !transfers {
                        return None;
                    }
                    transfer::select(vm, module, fn_id, recv_shape_id)
                }) else {
                    if updates.len() < remaining
                        && let Some(update) = stores::update(vm, module, fn_id, recv_shape_id)
                    {
                        updates.push(update);
                    }
                    continue;
                };
                match read.leaf {
                    Leaf::Access(Read::NotObject) if guarded_calls || entry_predicate => {}
                    Leaf::Access(Read::NotObject) => continue,
                    _ if entry_predicate => continue,
                    Leaf::Pop(_) if indexed => continue,
                    Leaf::Store(..) if !repeated => continue,
                    _ => {}
                }
                read
            };
            cases += 1;
            if cases > 16 {
                return None;
            }
            arms.push(plan);
        }
        if !arms.is_empty() {
            // Only extend sites with an existing arm. Keep the case cap.
            remaining -= updates.len();
            cases += updates.len();
            if cases > 16 {
                return None;
            }
            sites.push(Site {
                updates,
                result: i.val,
                epoch,
                arms,
                write,
                forwarded,
                decisions,
                empty,
                argument: arg,
                filtered: None,
                step: None,
            });
        }
    }
    if loop_writes { filtered::attach(vm, module, hir, &mut sites); }
    if indexed {
        if !loop_seen
            || !(1..=6).contains(&sites.len())
            || std::env::var_os("IBEX_JIT_NO_INDEX_METHODS").is_some()
        {
            return None;
        }
        scan::attach(vm, module, hir, &mut sites);
        let view = m.view();
        let code = view.function_code(&view.function_meta(hir.fn_id)?)?;
        return distinct_inline_caches(code, &decode_all(code).ok()?).then_some(sites);
    }
    if repeated {
        let limit = 4 + usize::from(
            sites
                .iter()
                .any(|s| s.argument.is_some() && s.write.is_none()),
        );
        return ((2..=limit).contains(&sites.len())
            && calls <= 10
            && sites
                .iter()
                .all(|s| s.arms.iter().all(|a| !matches!(a.leaf, Leaf::Pop(_)))))
        .then_some(sites);
    }
    if sites.len() == 1
        && (calls == 1 || (calls <= 5 && sites[0].is_predicate()))
        && !loop_seen
        && !sites[0].arms.iter().any(|a| matches!(a.leaf, Leaf::Pop(_)))
    {
        return Some(sites);
    }
    ((3..=6).contains(&sites.len()) && calls <= 2 * sites.len()).then_some(sites)
}

pub(super) fn tagged_int(a: &mut X64Asm<'_>, value: Gpr, miss: Label) {
    a.mov32_rr(SCR1, value);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
}

impl Arm {
    // Use only SSA scratch registers. A failed guard reaches the ordinary
    // property lookup without changing guest registers or consuming fuel.
    fn emit(self, a: &mut X64Asm<'_>, miss: Label, retain: bool, test: Option<stores::Test>) {
        ObjectSlot {
            slot: self.limit,
            ..self.first
        }
        .guard(a, miss);
        let offset = offset_of(self.first.slot);
        match self.leaf {
            Leaf::Transfer(plan) => plan.emit(a, offset, miss, retain, test),
            Leaf::Compare(plan) => plan.emit(a, offset, miss, false),
            Leaf::Store(global, field) => {
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
                a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
                a.jcc(Cc::Ne, miss);
                a.mov32_rr(SCR2, SCR0);
                global.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
                field.guard(a, miss);
                a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset_of(field.slot));
                tagged_int(a, SCR3, miss);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, offset, SCR3);
                a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
            }
            Leaf::Field => {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset);
                call_vm_stub(a, JitStubId::UnpackSv, SCR1);
            }
            Leaf::Access(Read::NotObject) => {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset);
                object(a, SCR0, miss);
                a.mov_ri64(SCR0, VAL_ETAG_FALSE);
            }
            Leaf::Access(Read::Length) => {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset);
                object(a, SCR0, miss);
                a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_ARRAY);
                a.jcc(Cc::Ne, miss);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
                a.cvtsi2sd_r64(F_SCR0, SCR0);
                a.movq_gpr_xmm(SCR0, F_SCR0);
            }
            Leaf::Access(Read::Compare {
                global,
                rhs,
                equal,
                arms,
            }) => {
                a.mov32_rr(SCR2, SCR0);
                a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, offset);
                tagged_int(a, SCR3, miss);
                global.load(a, R_VM, R_CAGE, SCR0, SCR1, miss);
                rhs.guard(a, miss);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(rhs.slot));
                tagged_int(a, SCR0, miss);
                let cc = if equal { Cc::E } else { Cc::Ne };
                a.cmp32_rr(SCR3, SCR0);
                if let Some([l, r]) = arms {
                    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, offset_of(l));
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, offset_of(r));
                    if retain {
                        filtered::retain_both(a, cc, miss);
                    } else {
                        a.cmov32(cc, SCR0, SCR1);
                        call_vm_stub(a, JitStubId::UnpackSv, SCR1);
                    }
                } else {
                    a.setcc(cc, SCR0);
                    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
                    a.or_rr(SCR0, SCR1);
                }
            }
            Leaf::Pop(method) => {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset);
                object(a, SCR0, miss);
                method.pop_array(a, miss);
            }
            _ => unreachable!(),
        }
    }
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_loop_method(&mut self, dst: ValId, obj: ValId) -> Option<Label> {
        let site = self.lir.loop_methods.iter().find(|s| s.result == dst)?;
        if let Some((v, label)) = self.early_update && v == dst { return Some(label); }
        if let [arm] = &site.arms[..]
            && matches!(arm.leaf, Leaf::Access(Read::Length))
            && let Some(skip) = self.repeat_pop(dst, obj, arm.first, site.epoch)
        {
            return Some(skip);
        }
        self.try_early_update(site, obj);
        if let Some(plan) = site.filtered.as_deref() { self.try_filtered(site, obj, plan); }
        // Updates use R8–R10 and RCX. Check the receiver separately from the live-across mask.
        let updates = !site.updates.is_empty()
            && self.lir.caller_mask(dst).0 == 0
            && matches!(self.lir.val_loc[obj.0 as usize], crate::lir::Loc::RootSlot(_));
        let opposite = self.opposite(site, obj);
        let join = join::Join::select(self, site, obj);
        let follow = updates.then(|| self.after_update(site, obj)).flatten();
        let mut regs = site.arms.iter().map(|a| a.regs).max()?;
        let transfer = |a: &Arm| matches!(a.leaf, Leaf::Transfer(_));
        let depth = if updates {
            regs = regs.max(site.updates.iter().map(|u| u.regs).max()?);
            3
        } else if site.forwarded.is_some() || !site.decisions.is_empty() {
            3
        } else if site.argument.is_some() || site.arms.iter().any(transfer) {
            2
        } else {
            1
        };
        let miss = self.buf.new_label();
        let done = match self.forwarded_result {
            Some((v, label)) if v == dst => label,
            _ => self.buf.new_label(),
        };
        let commit = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            // Up to four outer calls, two comparisons, a selector and a forwarded setter.
            let ticks = if join.is_some() { 8 } else { depth + i32::from(opposite.is_some()) };
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, ticks);
            a.jcc(Cc::Be, miss);
            a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, site.epoch as i32);
            a.jcc(Cc::Ne, miss);
            a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
            let regs = regs.max(opposite.map_or(0, |(_, r)| r));
            let regs = regs.max(join.as_ref().map_or(0, |j| j.regs));
            let slots = i32::from(regs).max(follow.map_or(0, |f| f.slots));
            guard_frames(&mut a, miss, depth, slots, SCR2);
        }
        // A setter's selector keeps the argument in Rdi through unpacking.
        if let Some(arg) = site.argument {
            self.load_gp(SCR0, arg);
            let mut a = X64Asm::new(&mut self.buf);
            crate::arch::x86_64_vm_stubs::pack_number(&mut a, Rdi, miss);
            if let Some(j) = &join {
                j.resume(&mut a);
            }
        }
        self.load_gp(SCR0, obj);
        let mut a = X64Asm::new(&mut self.buf);
        forward::untag_object(&mut a, miss);
        if updates {
            for update in &site.updates {
                update.emit(&mut a, miss, commit, None, stores::Checked::default());
            }
        }
        let charged = a.buf.new_label();
        for (i, &arm) in site.arms.iter().enumerate() {
            let next = (i + 1 < site.arms.len()).then(|| a.buf.new_label());
            if let Some(next) = next {
                a.cmp32_mi_sib(R_CAGE, SCR0, 4, arm.first.shape as i32);
                a.jcc(Cc::Ne, next);
            }
            if let Some(extra) = &site.forwarded
                && extra.arm_index == i
            {
                extra.emit(&mut a, arm, site.write.unwrap(), miss, opposite.is_some());
                a.jmp(charged);
            } else {
                if let Leaf::Decision(index) = arm.leaf {
                    let branch = join.as_ref().map(|j| (i, j, commit));
                    site.decisions[index].emit(&mut a, arm, miss, branch);
                } else {
                    if let Some(j) = &join { j.before_compare(&mut a, arm); }
                    arm.emit(&mut a, miss, follow.is_some() || opposite.is_some(), None);
                }
                if let Some(join) = &join {
                    join.emit(&mut a, i, None);
                }
                if next.is_some() {
                    a.jmp(commit);
                }
            }
            if let Some(next) = next {
                a.buf.bind(next);
            }
        }
        // The setter reaches this label only from a pure read. The
        // other arms may have committed and must publish without more guards.
        a.buf.bind(commit);
        if let Some(target) = site.write {
            if opposite.is_none() {
                forward::untag_object(&mut a, miss);
            }
            setter::guard_target(&mut a, target, SCR0, miss);
            a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(target.slot), Rdi);
            a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
            a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        }
        a.buf.bind(charged);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        self.store_gp(dst, SCR0);
        if let Some(f) = follow {
            f.emit(&mut X64Asm::new(&mut self.buf), done, None);
        }
        let target = if let Some((result, _)) = opposite {
            let label = self.read_continuation(result);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            self.store_gp(result, SCR0);
            label
        } else if site.is_predicate() {
            self.predicate_exit(dst).unwrap_or(done)
        } else {
            done
        };
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(target);
        if let Some(join) = join {
            join.finish(self);
        }
        self.buf.bind(miss);
        Some(done)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    fn check(change: &str) {
        let src = r#"
            var modes={selected:1}, calls=0, hook=0, seen=0;
            function Stack(){ this.items=[]; }
            Stack.prototype.size=function(){ return this.items.length };
            Stack.prototype.take=function(){ return this.items.pop() };
            function Pair(){ this.flag=1; this.left={value:7}; this.right={value:11}; }
            Pair.prototype.read=function(){
                return this.flag==modes.selected ? this.left : this.right;
            };
            function Single(){ this.single={value:13}; }
            Single.prototype.read=function(){ return this.single; };
            function visit(x){ if(hook && ++calls==1){ CHANGE } }
            function record(v){ if(v) seen+=v.value; }
            function drain(q){
                record(); var sum=0;
                while(q.size()>0){
                    var x=q.take();
                    if (x.read().value==0) return visit(x);
                    visit(x);
                    sum+=x.read().value;
                    record(x.read());
                }
                record(); return sum;
            }
            var q=new Stack(), a=new Pair(), b=new Single(), n=0;
            for(var i=0;i<18;++i){ q.items.push(a,b); n+=drain(q); }
            hook=1;
            q.items.push(a,b,a);
            try { print(n,drain(q)); }catch(e){print("throw",e)}
            print(calls,q.items.length,seen);
        "#
        .replace("CHANGE", change);
        check_source(&src, "drain", "IBEX_JIT_NO_LOOP_METHODS");
    }

    pub(in super::super) fn check_source(src: &str, name: &'static str, disable: &str) {
        check_with_heap(src, name, disable, VmConfig::default().max_heap_bytes);
    }

    pub(in super::super) fn check_with_heap(
        src: &str, name: &'static str, disable: &str, max_heap_bytes: usize,
    ) {
        let bc = compile_source(
            src,
            &CompileOptions { is_script: true, ..Default::default() },
        )
        .unwrap();
        let run = |jit, step, stress| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                max_heap_bytes,
                ..Default::default()
            })
            .unwrap();
            vm.heap.gc_stress = stress;
            vm.state.gc_stress = u32::from(stress);
            let output = Arc::new(Mutex::new(Vec::new()));
            let log = output.clone();
            vm.print_sink = Some(Box::new(move |line| {
                log.lock().unwrap().push(line.to_owned())
            }));
            let expect_fast = jit
                && step == u64::MAX
                && !stress
                && std::env::var_os(disable).is_none()
                && (name != "walk" || std::env::var_os("IBEX_JIT_NO_LOOP_METHODS").is_none())
                // Packed-index scans require the object identity hint for admission.
                && (!matches!(disable, "IBEX_JIT_NO_SHORT_SCAN" | "IBEX_JIT_NO_FILTER_RUN" | "IBEX_JIT_NO_SCAN_STEP")
                    || std::env::var_os("IBEX_JIT_NO_INDEX_EQ").is_none())
                && (disable != "IBEX_JIT_NO_RECORD_UPDATE" || super::stores::updates_enabled())
                && (!matches!(name, "checked" | "total")
                    || std::env::var_os("IBEX_JIT_NO_NEGATED_FIELD").is_none())
                && (name != "total" || std::env::var_os("IBEX_JIT_NO_INDEX_METHODS").is_none())
                && (name != "forward" || std::env::var_os("IBEX_JIT_NO_INLINE_APPEND").is_none());
            if jit {
                crate::driver_jit::install_runtime_jit(&mut vm, Default::default(), 4);
                if expect_fast
                    && matches!(
                        name,
                        "visit" | "fill" | "repeat" | "forward" | "scatter" | "mark" | "checked" | "total" | "refresh" | "apply" | "consume" | "drainPair" | "commit"
                    )
                {
                    let expect_copy = disable == "IBEX_JIT_NO_RECORD_UPDATE";
                    let mut hook = vm.jit_compile_hook.take().unwrap();
                    vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                        let entry = hook(vm, module, id)?;
                        let view = vm.modules[module as usize].view();
                        if view
                            .string_to_rust(view.function_meta(id)?.name_str)
                            .as_deref()
                            == Some(name)
                        {
                            if name == "scatter" {
                                let code = view.function_code(&view.function_meta(id)?)?;
                                let ops = super::decode_all(code).unwrap();
                                assert!(super::indexed_call(vm, module, id, &ops));
                                return Some(entry);
                            }
                            let feedback = if name == "refresh" {
                                // Rebuild the same saved call site used by the JIT driver.
                                let code = view.function_code(&view.function_meta(id)?)?;
                                let ops = super::decode_all(code).unwrap();
                                let choice = super::super::candidate(vm, module, code, &ops).unwrap();
                                crate::snapshot::FeedbackSnapshot::capture_with_sites(
                                    vm, module, id, None, &[], [(choice.post, choice.id)].into(),
                                )
                            } else {
                                crate::snapshot::FeedbackSnapshot::capture_live(vm, module, id)
                            };
                            let mut config = crate::CompileConfig::default();
                            config.build.method_loop = matches!(name, "fill" | "mark" | "checked" | "apply" | "consume" | "drainPair" | "commit");
                            config.build.skip_profitability =
                                config.build.method_loop || matches!(name, "forward" | "refresh");
                            let (hir, lir, _) = crate::compile_with_vm(
                                &view,
                                id,
                                &feedback,
                                config,
                                Some((vm, module)),
                            )
                            .unwrap();
                            if name == "drainPair" {
                                super::stores::assert_inline_copy(&hir, &lir);
                            } else if name == "commit" {
                                assert!(lir.loop_methods.iter().flat_map(|site| &site.arms)
                                    .any(|arm| matches!(arm.leaf, super::Leaf::Compare(_))));
                            } else if name == "consume" {
                                assert!(lir.loop_methods.iter().flat_map(|site| &site.arms)
                                    .any(|arm| matches!(arm.leaf, super::Leaf::Transfer(_))));
                            } else if name == "apply" {
                                assert!(hir.insts.iter().any(|i| matches!(i.op, super::HirOp::GuardObjectEq { .. })));
                                assert!(lir.loop_methods.iter().any(|site| site.write.is_some()));
                                assert!(lir.loop_methods.iter().flat_map(|site| &site.arms)
                                    .any(|arm| matches!(arm.leaf, super::Leaf::Store(..))));
                            } else if name == "refresh" {
                                let plan = lir.selected_stores.as_deref().unwrap();
                                assert_eq!(plan.has_tail_copy(), expect_copy);
                            } else if matches!(name, "fill" | "forward") {
                                if name == "fill"
                                    && ["EMPTY_FIELD", "INIT_NESTED", "INLINE_ARRAY_FIELD"]
                                        .iter()
                                        .all(|s| {
                                            std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none()
                                        })
                                {
                                    assert_eq!(lir.pairs.len(), 1);
                                }
                                if ["DIRECT_METHOD", "INLINE_APPEND"]
                                    .iter()
                                    .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
                                {
                                    assert!(lir.methods.iter().any(|m| m.append.is_some()));
                                }
                            } else if name == "repeat" {
                                if ["DIRECT_METHOD", "LOADED_METHOD"]
                                    .iter()
                                    .all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none())
                                {
                                    assert!(lir.methods.iter().any(|m| m.excluded.is_some()));
                                }
                            } else {
                                assert_eq!(lir.loop_methods.len(), 1);
                                if matches!(name, "total" | "checked") {
                                    assert!(lir.loop_methods[0].is_predicate());
                                }
                                if name == "checked" {
                                    let code = view.function_code(&view.function_meta(id)?)?;
                                    let ops = super::decode_all(code).unwrap();
                                    assert!(
                                        super::guarded_call(
                                            &ops,
                                            &vm.modules[module as usize].ics_storage[id as usize]
                                        )
                                        .is_some()
                                    );
                                }
                            }
                        }
                        Some(entry)
                    }));
                }
            }
            let mut result = vm.run_module_stepped(bc.clone()).unwrap();
            let mut fuel = Vec::new();
            while matches!(result, RunOutcome::OutOfFuel) {
                assert!(fuel.len() < 2000);
                fuel.push(vm.fuel_spent());
                result = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(result, RunOutcome::Completed(_)));
            fuel.push(vm.fuel_spent());
            if expect_fast {
                let m = &vm.modules[0];
                assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                    m.view().string_to_rust(meta.name_str).as_deref() == Some(name)
                        && m.jit_fns[i].is_some()
                }));
            }
            let lines = output.lock().unwrap().clone();
            (lines, fuel)
        };
        for (step, stress) in [(u64::MAX, false), (1, false), (7, true), (19, false), (47, false)] {
            assert_eq!(
                run(true, step, stress),
                run(false, step, stress),
                "{src}, step={step}, stress={stress}"
            );
        }
    }

    #[test]
    fn repeated_methods_recheck_the_selector_and_commit_once() {
        let src = r#"
          var marks = {critical:{},yes:1}, log=0;
          function Item() {this.stable=1; this.key=marks.critical; this.result={old:null, x:0,y:0};this.other=this.result}
          Item.prototype.prepare=function(n){log++;this.stable=n%3}
          Item.prototype.ready=function(){return this.stable!=marks.yes}
          Item.prototype.set=function(n){this.take().y=n}
          Item.prototype.take=function(){return this.stable==marks.yes?this.result:this.other}
          Item.prototype.apply=function apply(n){
            this.prepare(n);
            if (!this.ready()){
              if(this.key==marks.critical) log+=7;
              return null;
            }
            this.set(n);
            var out=this.take();
            var old=out.old;
            if (old!=null) old.clear();
            out.old=this;
            out.x=n;
            return old;
          }
          Item.prototype.clear=function(){this.stable=marks.yes}
          var o=new Item();
          for(var i=1;i<=18;i++)o.apply(i);
          // CHANGE
          try {print(o.apply(30)===o, o.apply(31)===o, log, o.result.x, o.result.y, o.stable)}catch(e){print("threw",e,log)}
        "#;
        for change in [
            "o.key=7; marks.critical={valueOf(){print('coerce');return 7}}",
            "Object.defineProperty(o.result,'y',{get(){return 2},set(n){log+=n}})",
            "Object.defineProperty(marks,'yes',{get(){log++;return 1}})",
            "Item.prototype.take=function(){log++;return this.result}",
            "Object.freeze(o.result)",
            "o.apply(-0); print(1/o.result.y); o.apply(2.5); print(o.result.y)",
        ] {
            check_source(&src.replace("// CHANGE", change), "apply", "IBEX_JIT_NO_REPEATED_METHOD");
        }
    }

    #[test]
    fn guarded_call_reloads_the_receiver_and_honors_both_lookups() {
        check_source(
            r#"
            function Box(extra) { if (extra) this.extra=1; this.item={v:1}; }
            Box.prototype.empty=function(){return !this.item;};
            Box.prototype.advance=function(n){
                for (var j=0; j<3; j++) n=n*2+1;
                this.item.v=n;
            };
            Box.prototype.checked=function checked(n) {
                if (this.empty()) return -1;
                this.advance(n);
                return this.item.v;
            };
            var box=new Box(false), other=new Box(true), count=0;
            for (var i=0; i<10; i++) (i%2 ? box : other).advance(i);
            for (var k=0; k<18; k++) print((k%2 ? box : other).checked(k));
            var item=box.item;
            box.item=null; print(box.checked(120),item.v);
            box.item=item;
            Box.prototype.advance=function(n) {count++; this.item={v:n-1};};
            print(box.checked(10),count);
            Box.prototype.empty=function(){count++;return true;};
            print(box.checked(5),count);
            Object.defineProperty(Box.prototype,"empty",{get(){count++;throw 7;}});
            try {box.checked(9);} catch(e) {print(e,count);}
            "#,
            "checked",
            "IBEX_JIT_NO_GUARDED_CALL",
        );
    }

    #[test]
    fn loop_predicate_rechecks_fields_and_prototype_before_entry() {
        let src = r#"
            function Box(extra) {
                if(extra) this.extra=1;
                this.item={v:2};
            }
            Box.prototype.empty=function(){return !this.item;};
            Box.prototype.total=function total(n) {
                if (this.empty()) return -1;
                var sum=0;
                for (var j=0; j<n; j++) sum+=this.item.v+j;
                return sum;
            };
            var box=new Box(false), other=new Box(true), count=0;
            for (var k=0; k<18; k++) print((k%2 ? box : other).total(k));
            box.item=null; print(box.total(2));
            box.item=0; print(box.total(3));
            box.item={v:3}; print(box.total(3));
            Box.prototype.empty=function(){count++;return true;};
            print(box.total(4),count);
            Object.defineProperty(Box.prototype,"empty",{get(){count++;throw 7;}});
            try {box.total(9);} catch(e) {print(e,count);}
        "#;
        check_source(src, "total", "IBEX_JIT_NO_LOOP_PREDICATE");
        // Even a known false result must not skip the intervening write.
        let effect = src.replace("if (this.empty())", "var empty=this.empty(); count++; if (empty)");
        check_source(&effect, "total", "IBEX_JIT_NO_LOOP_PREDICATE");
    }

    #[test]
    fn short_selector_rechecks_global_and_prototype_before_store() {
        check_source(
            r#"
            var table={dir:1};
            var left={v:2}, right={v:3};
            function Pair(d) {
                if (d) this.extra=1;
                this.x=left; this.y=right; this.d=d;
            }
            Pair.prototype.pick=function(){ return this.d==table.dir ? this.x : this.y; };
            Pair.prototype.mark=function mark(n){ this.pick().v=n; };
            var a=new Pair(0), b=new Pair(1);
            for (var i=0;i<24;i++) (i%2 ? a : b).mark(i);
            table.dir=0; a.mark(35); print(left.v, right.v);
            Pair.prototype.pick=function(){ return right; };
            a.mark(46); print(left.v, right.v);
            Object.defineProperty(Pair.prototype,"pick",{get(){throw 55;}});
            try { a.mark(57); } catch (e) { print(e, left.v, right.v); }
            "#,
            "mark",
            "IBEX_JIT_NO_BRANCH_READS",
        );
    }

    #[test]
    fn negated_field_falls_back_to_full_boolean_conversion() {
        check_source(
            r#"
            function empty() { return !this.item; }
            let obj = {item:{}, empty};
            for (let i=0; i<20; ++i) if (obj.empty()) throw 1;
            const values=[0,1,-0,NaN,null,undefined,true,false,0n,1n,"","x",Symbol(),[],{}];
            for (let i=0; i<values.length; ++i) {
                obj.item=values[i];
                print(obj.empty());
            }
            let hits=0;
            Object.defineProperty(obj,"item",{ get() {
                if (++hits==2) throw 9;
                return 0;
            }});
            try { print(obj.empty()); obj.empty(); } catch(e) {print(e, hits);}
        "#,
            "empty",
            "IBEX_JIT_NO_NEGATED_FIELD",
        );
    }

    #[test]
    fn indexed_call_saves_the_method_before_reading_the_argument() {
        let src = r#"
            function Step() {}
            function plus(a,b,c,d,e) { return a+b+c+d+e; }
            Step.prototype.plus = plus;
            function scatter(s, input, out) {
                for (var i=0; i<3; ++i) out[i] = s.plus(1, input[i], 2, i, 3);
            }
            var s = new Step(), input = [3,4,5], out = [0,0,0];
            for (var i=0; i<12; ++i) s.plus(i, 2, 3, 4, 5);
            for (var i=0; i<20; ++i) scatter(s, input, out);
            print(out.join(','));
            Object.defineProperty(input, 1, {get(){
                print("get");
                Step.prototype.plus = function() { return -1; };
                return 42;
            }});
            scatter(s, input, out);
            print(out.join(','));
            Object.defineProperty(out, 1, {set(v){print("set",v); throw 7;}});
            try { scatter(s, input, out); } catch (e) { print(e); }
        "#;
        check_source(src, "scatter", "IBEX_JIT_NO_INDEXED_CALL");
    }

    #[test]
    fn forward_append_rechecks_both_methods() {
        let src = r#"
            function Bucket() { this.items = [{}]; }
            function add(item) { this.items.push(item); }
            Bucket.prototype.add = add;
            function Owner() { this.bucket = new Bucket(); }
            function forward(item) { this.bucket.add(item); }
            Owner.prototype.forward = forward;
            var owner = new Owner(), bucket = owner.bucket;
            for (var i = 0; i < 32; ++i) owner.forward({ x:i });
            print(bucket.items.length, bucket.items[32].x);
            bucket.items.push = function(v) { print("push",v); };
            owner.forward(41);
            Bucket.prototype.add = function(v) { print("add",v); };
            owner.forward(42);
            Object.defineProperty(owner, "bucket", {get() { print("get"); return bucket; }});
            owner.forward(43);
            bucket.add = 0;
            try { owner.forward(44); } catch (e) { print("throw"); }
        "#;
        check_source(src, "forward", "IBEX_JIT_NO_FORWARD_APPEND");
    }

    #[test]
    fn singleton_filter_rechecks_membership_accessors_and_the_saved_method() {
        let src = r#"
        function Bag(a){this.a=a}
        Bag.prototype.len=function(){return this.a.length};
        Bag.prototype.at=function(i){return this.a[i]};
        function Filter(){}
        Filter.prototype.visit=function(arg,out){
           var excluded=arg.skip, list=arg.items;
           for(var i=0;i<list.len();i++){
             var item=list.at(i);
             if(item!=excluded) out.hits++;
           }
        };
        function repeat(filter,source,out){
           for (let i=0;i<4;i++) {
              if(filter.visit(source.arg,out)!==undefined)throw i;
           }
           return out.hits;
        }
        let count=0,x={valueOf(){count++;return 8}}, y={};
        const bag=new Bag([x]), arg={skip:x,items:bag}, source={arg};
        const filter=new Filter(), out={hits:0};
        for(let i=0;i<12;i++)if(repeat(filter,source,out)!==0)throw 1;
        bag.a.push(y);
        if(repeat(filter,source,out)!==4)throw 2;
        bag.a=[8];
        if(repeat(filter,source,out)!==4 || count!==4)throw 3;
        bag.a=[x];
        Object.defineProperty(bag.a,0,{get(){++count;return y}});
        if(repeat(filter,source,out)!==8 || count!==8)throw 4;
        bag.a=[x];
        Object.defineProperty(source,'arg',{get(){
           ++count;
           Bag.prototype.at=function(i){return y};
           Filter.prototype.visit=function(a,o){o.hits+=10};
           return arg;
        }});
        if(repeat(filter,source,out)!==39 || count!==12)throw 5;
        "#;
        check_source(src, "repeat", "IBEX_JIT_NO_EXCLUDED");
    }

    #[test]
    fn new_array_field_and_append_recheck_live_properties() {
        let src = r#"
            var make=Array, seen=0;
            function Bag(){ this.items=new make() }
            Bag.prototype.add=function(v){ this.items.push(v) };
            Bag.prototype.size=function(){ return this.items.length };
            Bag.prototype.pop=function(){ return this.items.pop() };
            function record(x){ if(x) ++seen }
            function fill(value) {
                var bag=new Bag(), sum=0;
                bag.add(value);
                while(bag.size()>0) {
                    var x=bag.pop();
                    if(x.size()==0) return record(x);
                    record(x); sum+=x.size(); record(x);
                }
                return sum;
            }
            var value=new Bag();
            value.add(1);
            for(var i=0;i<24;++i) if(fill(value)!==1) throw 1;
            CHANGE
            try { print(fill(value)); } catch(e) { print("throw",e) }
            print(seen, value.items.length);
        "#;
        for change in [
            "make=function(){ ++seen; return [value] };",
            "make=function(){ ++seen; throw 17 };",
            "Object.defineProperty(Bag.prototype,'items',{ set(v){++seen;throw 23} });",
            "Object.defineProperty(Array.prototype,'push',{ get(){++seen;throw 29} });",
            "Bag.prototype.add=function(v){ ++seen; this.items.push(v,v) };",
            "Bag.prototype={add:Bag.prototype.add,size:Bag.prototype.size,pop:Bag.prototype.pop};",
        ] {
            check_source(
                &src.replace("CHANGE", change),
                "fill",
                "IBEX_JIT_NO_LOOP_METHODS",
            );
        }
    }

    #[test]
    fn first_pop_keeps_the_object_and_replays_changed_methods_once() {
        use super::super::pairs::FIRST_POP;
        FIRST_POP.set(false);
        let src = r#"
            var make=Array, seen=0, captured;
            function Bag(){ this.items=new make() }
            Bag.prototype.add=function(v){ this.items.push(v) };
            Bag.prototype.size=function(){ return this.items.length };
            Bag.prototype.pop=function(){ return this.items.pop() };
            function record(x){ if(x) ++seen }
            function fill(value, limit) {
                var bag=new Bag();
                bag.add(value);
                while(bag.size()>0) {
                    var x=bag.pop();
                    if(x.size()==limit) return record(x);
                    record(x.size()); record(x);
                }
                return bag;
            }
            var value=new Bag(), limit=0;
            value.add(1);
            for(var i=0;i<24;++i) if(fill(value,0).items.length!==0) throw 1;
            CHANGE
            try {
                var b=fill(value,limit);
                print(typeof b,b && b.items.length);
            } catch(e) { print("throw",e) }
            print(seen,captured && captured.items.length);
        "#;
        for change in [
            "value={size(){++seen; return 1}};",
            "limit={valueOf(){++seen;return 1}};",
            "Bag.prototype.pop=function(){captured=this;throw 5};",
            "Bag.prototype.size=function(){captured=this;throw 6};",
            "Bag.prototype.add=function(x){captured=this;this.items.push(x,x)};",
            "Object.defineProperty(Array.prototype,'pop',{get(){++seen;throw 7}});",
            "Object.defineProperty(Array.prototype,0,{set(v){++seen;throw 8}});",
            "make=function(){ ++seen; return [value] };",
        ] {
            check_source(&src.replace("CHANGE", change), "fill", "IBEX_JIT_NO_LOOP_METHODS");
        }
        let features = ["EMPTY_FIELD", "INIT_NESTED", "INLINE_ARRAY_FIELD", "DIRECT_METHOD",
            "INLINE_APPEND", "LOOP_METHODS", "FIRST_OBJECT", "FRESH_APPEND", "POP", "FAST_LENGTH"];
        if features.iter().all(|s| std::env::var_os(format!("IBEX_JIT_NO_{s}")).is_none()) {
            assert!(FIRST_POP.get());
        }
    }

    #[test]
    fn indexed_predicate_rechecks_fields_and_methods_after_callback() {
        let src = r#"
            var modes={skip:1}, calls=0, hook=0;
            function List(){ this.items=[]; }
            List.prototype.size=function(){return this.items.length};
            List.prototype.at=function(i){return this.items[i]};
            function Item(x){this.flag=x}
            Item.prototype.active=function(){return this.flag!=modes.skip};
            function Other(){this.enabled=true}
            Other.prototype.active=function(){return this.enabled};
            function Sink(){this.n=0}
            Sink.prototype.add=function(v){ ++this.n; if(hook && ++calls==1){ CHANGE } };
            function visit(source,sink){
                var skip=source.skip, items=source.data;
                for(var i=0;i<items.size();i++){
                    var item=items.at(i);
                    if(item!=skip && item.active()) sink.add(item);
                }
            }
            var a=new Item(2), b=new Other(), q=new List(), source={skip:b,data:q}, sink=new Sink();
            q.items.push(a,b,a,new Other(),a);
            for(var i=0;i<24;i++) visit(source,sink);
            hook=1;
            try { visit(source,sink); } catch(e) { print("err",e); }
            print(calls,sink.n);
        "#;
        for change in [
            "modes.skip=2;",
            "modes.skip={valueOf(){++calls;return 2}};",
            "Object.defineProperty(Item.prototype,'active',{get(){++calls; throw 17;}});",
            "Object.defineProperty(a,'flag',{get(){++calls; return 1;}});",
        ] {
            check_source(
                &src.replace("CHANGE", change),
                "visit",
                "IBEX_JIT_NO_INDEX_METHODS",
            );
        }
    }

    #[test]
    fn inlined_loop_methods_reload_selectors_across_calls() {
        check("modes.selected=2;");
        check("modes.selected={valueOf(){++calls;return 1}};");
        check(
            "Object.defineProperty(Pair.prototype,'read',{get(){++calls; return function(){return {value:22}}}});",
        );
    }

    #[test]
    fn committed_pops_survive_later_lookup_misses_and_pauses() {
        check("Object.defineProperty(q.items,'pop',{get(){++calls; return Array.prototype.pop}});");
        check("Object.defineProperty(q,'take',{get(){++calls; throw 17;}});");
    }
}
