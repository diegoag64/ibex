//! @ref LLP 0032.002#2.1 — finish a single visit after the checked append.
//! The parent and its terminal argument are still live. On a rejection
//! restore all speculative writes before preparing the ordinary child.
use super::*;
use crate::arch::x86_64::R_ROOTS;
use crate::arch::x86_64_method::traversal;
use Gpr::{R9, R10, R11, Rbp, Rbx, Rcx, Rsp};
use ibex_vm::abi::ParentMethods;
use pairs::direct::{PACKED, proof::Links};

const OUTPUT: i32 = -176;
fn input(i: usize) -> i32 {
    -184 - 8 * i as i32
}

// The primary decision can only write the fresh receiver's decision
// field. It differs from every saved input and the selected output.
// Reuse the writable addresses from the undo image in guest order.
pub(super) fn set_inputs(
    a: &mut X64Asm<'_>,
    target: ObjectSlot,
    forward: Option<&setter::Forward>,
) -> i32 {
    let count = 1 + forward.map_or(0, |f| f.children.len());
    a.mov_rm32(SCR3, Rbp, OUTPUT);
    a.mov_mr32(Rbp, PACKED, Rdi);
    for i in 0..count {
        a.mov_rm32(SCR0, Rbp, input(i));
        if i == 0 {
            a.mov_mr32(Rbp, pairs::direct::INPUT, SCR0);
        }
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(target.slot), Rdi);
    }
    5 + i32::from(forward.is_some())
}

struct Counter {
    slot: ObjectSlot,
    regs: i32,
}

fn counter(vm: &Vm, module: u32, id: u32, ic: u8, shape: u32) -> Option<Counter> {
    let id = method_for_shape(vm, module, id, ic, shape)?;
    let (regs, body) = excluded::body(vm, module, id, 0)?;
    let [start, get, step @ .., put, ret] = &body[..] else {
        return None;
    };
    let Op::LoadThis(this) = start.op else {
        return None;
    };
    let Op::GetById {
        obj,
        dst: base,
        atom,
        ..
    } = get.op
    else {
        return None;
    };
    // @ref LLP 0030.003#2 — require the same unit step and register
    // dependencies in both bytecode encodings.
    let dst = match step {
        [inc] => {
            let Op::IncDec { old, dst, delta: 1 } = inc.op else { return None };
            if old != base { return None; }
            dst
        }
        [unit, call] => {
            let Op::CallBuiltin { dst, bid: C_BID_BIGINT_STEP, base: from, argc: 2 } = call.op
            else { return None };
            let one = base.checked_add(1)?;
            if this == one || from != base || unit.op != (Op::LoadI8 { dst: one, imm: 1 }) {
                return None;
            }
            dst
        }
        _ => return None,
    };
    if [base, dst].contains(&this)
        || obj != this
        || !matches!(put.op,Op::PutById{obj,val,atom:k,..}if obj==this && val==dst && k==atom)
        || ret.op != Op::Ret(dst)
        || !crate::arch::x86_64_update::can_write(vm, shape)
    {
        return None;
    }
    Some(Counter {
        slot: receiver_field(vm, module, shape, atom)?,
        regs,
    })
}

impl Site {
    pub(in crate::arch) fn visit(
        a: &mut X64Asm<'_>,
        vm: &Vm,
        p: ParentMethods,
        target: u32,
        owner: u32,
        slots: u32,
        before: impl FnOnce(&mut X64Asm<'_>),
    ) -> Option<()> {
        if std::env::var_os("IBEX_JIT_NO_JOINED_VISIT").is_some() {
            return None;
        }
        let module = p.module;
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let (_, body) = excluded::body(vm, module, target, 1)?;
        traversal::candidate(&body)?;
        let [load, inc, first, _, _, _, _] = &body[..] else {
            return None;
        };
        let Op::LoadThis(this) = load.op else {
            return None;
        };
        let Op::CallProp0 { obj, dst, ic, .. } = inc.op else {
            return None;
        };
        let Op::CallProp1 {
            obj: 0, atom, a0, ..
        } = first.op
        else {
            return None;
        };
        if this == 0 || obj != this || dst == 0 || a0 != dst {
            return None;
        }
        let counter = counter(vm, module, target, ic, owner)?;
        let mut pic = Pic4::default();
        pic.entries[0].shape_id = p.shape;
        let method = traversal::plan(
            vm,
            module,
            ValId(0),
            *m.mod_str_atoms.get(atom as usize)?,
            &pic,
            true,
            1,
        )?;
        let id = method.method.id;
        let (_, code) = excluded::body(vm, module, id, 1)?;
        if !m.jit_despec_pcs.get(id as usize)?.is_empty() {
            return None;
        }
        let abs = crate::snapshot::FeedbackSnapshot::capture_with_body(vm, module, id, None, &code);
        let mut cfg = crate::CompileConfig::default();
        cfg.build.method_loop = true;
        cfg.build.skip_profitability = true;
        let (h, mut l) = crate::build_and_opt_lir(&view, id, &abs, &cfg).ok()?;
        l.loop_methods = super::super::select(vm, module, &h, &cfg)?;
        l.methods = crate::arch::x86_64_method::select(vm, module, &h, &abs, &cfg, false);
        l.direct_step = pairs::direct::select(vm, module, &h, &l, &cfg);
        let plan = l.direct_step.as_deref()?;
        let mut e = crate::arch::x86_64::for_body(&h, &l, false);
        let mut entry = live(&h, h.blocks.first()?);
        let arg = entry.next()?;
        let recv = entry.next()?;
        let call = entry.next()?;
        if !matches!(arg.op, HirOp::EntryReg(0))
            || !matches!(recv.op, HirOp::LoadThis)
            || !matches!(&call.op,HirOp::CallProp{obj,args,..} if *obj==recv.val && args==&[arg.val])
        {
            return None;
        }
        let site = l.loop_methods.iter().find(|s| s.result == call.val)?;
        let mut join = Join::select(&mut e, site, recv.val)?;
        let finish = join.finish?;
        let case = join
            .cases
            .iter()
            .find(|c| site.arms[c.index].first.shape == p.shape)?;
        let i = case.index;
        let arm = site.arms[i];
        let (assigned, output) = match case.route {
            Route::Boolean { state, output } => (state, output),
            Route::Integer { output, .. } => (arm.first.slot, output),
        };

        let proof_method = *l
            .methods
            .iter()
            .find(|m| m.result == plan.result && m.id == plan.id)?;
        let proof = Links::select(proof_method, plan)?;
        let filter = plan.body.method.excluded?;
        let path = &vm.state.append_path;
        // The global, constructor and native proofs must survive every
        // tentative inline store. Both planner methods use overflow slots.
        if !plan.stable_during(&[owner, p.shape, path.shape])
            || [owner, p.shape, path.shape].contains(&path.owner_shape)
            || !crate::arch::x86_64_update::can_write(vm, path.shape)
            || proof_method.shape != owner
            || proof_method.epoch != site.epoch
            || filter.list.shape != path.shape
            || filter.list.slot as u32 != path.field
            || filter.items.shape != path.owner_shape
            || filter.items.slot as u32 != path.array
            || p.shape == owner
            || p.shape == path.shape
            || owner == path.shape
            || assigned >= 12
            || output >= 12
            || assigned == output
            || filter.list.slot == finish.field.slot
            || filter.list.slot == finish.last
            || filter.omitted != finish.field
            || plan.body.predicted > 128
            || e.ta_cache.reserved()
            || site.epoch != method.method.epoch
            || !m.jit_despec_pcs.get(target as usize)?.is_empty()
        {
            return None;
        }
        let index = slots
            .to_le_bytes()
            .iter()
            .position(|&s| u16::from(s) == output + 1)?;
        let mut inputs = Vec::new();
        if let Route::Integer {
            input,
            target,
            forward,
            ..
        } = case.route
        {
            if target.shape != path.shape
                || target.slot == filter.list.slot
                || target.slot == finish.field.slot
            {
                return None;
            }
            inputs.push((input, target));
            if let Some(f) = forward {
                for &k in &f.children {
                    inputs.push((k, target));
                }
            }
        }
        if inputs.len() > 3 || inputs.iter().any(|&(s, _)| s >= 12 || s == assigned) {
            return None;
        }
        let regs =
            plan.slots.max(i32::from(join.regs.max(arm.regs))) + i32::from(method.method.regs);
        let regs = regs.max(counter.regs);
        // Preserve the root headroom for the counter loop, callback
        // and private worklist even though this entry has no safepoints.
        let snap =
            crate::snapshot::FeedbackSnapshot::capture_with_body(vm, module, target, None, &body);
        let (_, terminal) = crate::build_and_opt_lir(&view, target, &snap, &cfg).ok()?;
        let root_bytes =
            plan.roots + 8 * (i32::from(l.num_root_slots) + i32::from(terminal.num_root_slots));
        let regs = regs
            + i32::from(m.funcs[p.first_id as usize].num_regs)
            + i32::from(m.funcs[target as usize].num_regs);
        before(a);
        let done = a.buf.new_label();
        let miss = a.buf.new_label();
        let restore = a.buf.new_label();
        let undo = a.buf.new_label();
        let exit = a.buf.new_label();
        // The output's appended item is its only element.
        a.cmp32_mi(Rsp, -4 - 16 * index as i32, 0);
        a.jcc(Cc::Ne, done);
        let kept = [
            Rdi, Rsi, Rbp, Rbx, R_VM, R_FP, R_CAGE, R_ROOTS, R9, Rcx, R11,
        ];
        for reg in kept {
            a.push(reg);
        }
        a.mov_rr(Rbp, Rsp);
        // Shared decision scratch ends at -144. All undo records lie
        // below it (-156 through -204). The only addressed root is the
        // predicted output at -344..-216, wholly in the reserved frame.
        a.sub_ri32(Rsp, 352);
        a.mov_rr(R_VM, Rdi);
        a.lea(R_FP, Rsi, SIZE_CALL_FRAME as i32);
        a.mov_mr32(Rbp, -168, R11);
        a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
        a.mov32_rr(Rbx, R10);
        a.lea(R_ROOTS, Rbp, -344);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        // At most three entries, two comparisons, six joined calls
        // and a private step with its usual 26-tick reserve.
        a.cmp32_ri(SCR0, 40);
        a.jcc(Cc::Be, miss);
        a.mov_mr32(Rbp, -156, SCR0);
        // @ref LLP 0032.002#2.1 — only the private selector can reuse
        // the same activation's successful frame and root bounds. The
        // first ordinary entry had at least the same depth and demand.
        let closed = crate::arch::x86_64_parent::reuse_path()
            && std::env::var_os("IBEX_JIT_NO_VISIT_REPEAT").is_none();
        let same = a.buf.new_label();
        if closed {
            a.movq_gpr_xmm(SCR1, Xmm::Xmm2);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::L, same);
        }
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, root_bytes);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, miss);
        a.mov_rm64(SCR2, R_FP, FP_OFF_REGS as i32);
        guard_frames(a, miss, 7, regs, SCR2);
        a.buf.bind(same);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR2, 168);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.mov_rm32(SCR1, Rbp, -168);
        a.or_rr(SCR0, SCR1);
        a.mov_mr64(Rbp, -168, SCR0);
        a.mov32_rr(SCR0, SCR0);
        setter::guard_target(a, counter.slot, SCR0, miss);
        a.test32_ri(SCR1, ibex_heap::FLAG_CELL_IS_PROTO);
        a.jcc(Cc::Ne, miss);
        let count = offset_of(counter.slot.slot);
        a.mov_rm32_sib(Rdi, R_CAGE, SCR0, 1, count);
        tagged_int(a, Rdi, miss);
        a.mov_mr32(Rbp, -172, Rdi);
        a.mov_ri32(SCR1, 8);
        a.add32_rr(Rdi, SCR1);
        a.jcc(Cc::O, miss);
        a.mov_mr32(Rbp, PACKED, Rdi);
        a.mov_rm64(SCR0, Rbp, -168);
        // No publication or prototype write can intervene. Confirm
        // that this is still the paid step on the identical owner.
        let checked = a.buf.new_label();
        if closed {
            let first = a.buf.new_label();
            a.movq_gpr_xmm(SCR1, Xmm::Xmm2);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ge, first);
            proof.identity(a, miss);
            a.jmp(checked);
            a.buf.bind(first);
        }
        method.method.check_entry(a, miss, 3);
        proof_method.check_entry(a, miss, 3);
        let repeat = crate::arch::x86_64_parent::reuse_path();
        // Recheck the full step proof on C entries. The fresh shape
        // selects the same prototype chain for the inherited callback.
        proof.hit(a, proof_method, plan, miss, miss, true);
        if repeat {
            crate::arch::x86_64_parent::if_paid(a, checked);
        }
        a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, Rbx);
        method.guard(a, miss);
        a.buf.bind(checked);
        // The reservation checked every appended owner and covers its own
        // fields below slot twelve. Publication preserves receiver slots.
        let reservation = crate::arch::x86_64_parent::append_facts()
            .then_some(decision::Reserved {
                fields: slots,
                shape: path.shape,
            })
            .filter(|r| !r.contains(assigned));
        let reserved =
            |s: u16, limit: u16| limit < 12 && reservation.is_some_and(|r| r.contains(s));
        let destination = offset_of(output);
        a.mov_rm32_sib(SCR0, R_CAGE, Rbx, 1, destination);
        let field = offset_of(finish.field.slot);
        let limit = finish.last.max(finish.field.slot);
        if !reserved(output, limit) {
            object(a, SCR0, miss);
        }
        a.mov_mr32(Rbp, OUTPUT, SCR0);
        if !reserved(output, limit) {
            ObjectSlot {
                slot: limit,
                ..finish.field
            }
            .guard(a, miss);
        }
        a.cmp32_mi_sib(R_CAGE, SCR0, field, SmallValue::NULL.0 as i32);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
        a.test32_ri(
            SCR1,
            C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO | ibex_heap::FLAG_CELL_IS_PROTO,
        );
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR0, SCR1);
        a.cmp_rm32(SCR0, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.jcc(Cc::Ae, miss);
        for (i, &(s, tar)) in inputs.iter().enumerate() {
            let at = input(i);
            a.mov_rm32_sib(SCR0, R_CAGE, Rbx, 1, offset_of(s));
            if !reserved(s, tar.slot) {
                object(a, SCR0, miss);
                tar.guard(a, miss);
            }
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            let writable = if repeat {
                C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO
            } else {
                0
            };
            a.test32_ri(SCR1, ibex_heap::FLAG_CELL_IS_PROTO | writable);
            a.jcc(Cc::Ne, miss);
            a.mov_mr32(Rbp, at, SCR0);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, offset_of(tar.slot));
            a.mov_mr32(Rbp, at + 4, SCR1);
        }
        a.mov_rm32_sib(SCR0, R_CAGE, Rbx, 1, offset_of(assigned));
        a.mov_mr32(Rbp, -204, SCR0);
        a.mov_rm32(SCR0, Rbp, -168);
        a.mov_rm32(Rdi, Rbp, PACKED);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, count, Rdi);
        a.mov32_rr(SCR0, Rbx);
        join.success = a.buf.new_label();
        if repeat {
            join.parent_writes = Some([owner, p.shape, path.shape]);
        }
        match arm.leaf {
            Leaf::Decision(k) => {
                // No alternate branch can install a paid bit here.
                // Both paths retain the comparator charges.
                let plan = &site.decisions[k];
                if repeat && let Some(paid) = plan.paid() {
                    let first = a.buf.new_label();
                    let done = a.buf.new_label();
                    a.movq_gpr_xmm(SCR1, Xmm::Xmm2);
                    a.test32_rr(SCR1, SCR1);
                    a.jcc(Cc::E, first);
                    paid.emit_checked(a, arm, restore, None, reservation);
                    a.jmp(done);
                    a.buf.bind(first);
                    plan.emit(a, arm, restore, None);
                    a.buf.bind(done);
                } else {
                    plan.emit(a, arm, restore, None);
                }
            }
            Leaf::Compare(c) if repeat => {
                ObjectSlot {
                    slot: arm.limit,
                    ..arm.first
                }
                .guard(a, restore);
                c.emit(a, offset_of(arm.first.slot), restore, true);
            }
            Leaf::Compare(_) => arm.emit(a, restore, false, None),
            _ => unreachable!(),
        }
        join.emit(a, i, None);
        a.jmp(restore);
        a.buf.bind(join.success);
        // Enforce the same selected output and current global owner.
        a.cmp_rm32(SCR3, Rbp, OUTPUT);
        a.jcc(Cc::Ne, undo);
        let checked = a.buf.new_label();
        if repeat {
            crate::arch::x86_64_parent::if_paid(a, checked);
        }
        finish.load_owner(a, undo);
        a.cmp_rm32(SCR0, Rbp, -168);
        a.jcc(Cc::Ne, undo);
        a.buf.bind(checked);
        a.mov_rm32(SCR3, Rbp, OUTPUT);
        a.mov_mr32_sib(R_CAGE, SCR3, 1, field, Rbx);
        a.mov_mr32(R_ROOTS, plan.body.predicted, SCR3);
        // The sole element equals the just-installed omitted value.
        // Debit filter entry, two sizes, one index and the loop backedge.
        a.mov_ri32(SCR0, 5);
        a.mov_mr32(Rbp, OFF_TMP_OUT - 16, SCR0);
        a.mov32_rr(SCR0, Rbx);
        let unlink = a.buf.new_label();
        // An integer route installed both addresses in the direct step
        // scratch. Their shapes still hold through the tentative writes.
        let pair = inputs.first().and_then(|(input, _)| {
            reservation
                .filter(|r| r.contains(*input) && r.contains(output))
                .map(|r| r.shape)
        });
        plan.body
            .commit(a, unlink, true, repeat.then_some((p.shape, pair)), false);
        a.mov_rm32(SCR0, Rbp, OUTPUT);
        a.mov_rm32(SCR1, Rbp, PACKED);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(finish.last), SCR1);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 3);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
        a.jmp(exit);
        // No update miss follows a write. Reverse the link, input
        // stamps (including aliases), decision, counter and fuel.
        a.buf.bind(unlink);
        a.mov_rm32(SCR0, Rbp, OUTPUT);
        a.mov_ri32(SCR1, SmallValue::NULL.0 as i32);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, field, SCR1);
        a.buf.bind(undo);
        for (i, &(_, tar)) in inputs.iter().enumerate().rev() {
            let at = input(i);
            a.mov_rm32(SCR0, Rbp, at);
            a.mov_rm32(SCR1, Rbp, at + 4);
            a.mov_mr32_sib(R_CAGE, SCR0, 1, offset_of(tar.slot), SCR1);
        }
        a.buf.bind(restore);
        a.mov_rm32(SCR0, Rbp, -204);
        a.mov_mr32_sib(R_CAGE, Rbx, 1, offset_of(assigned), SCR0);
        a.mov_rm32(SCR0, Rbp, -168);
        a.mov_rm32(SCR1, Rbp, -172);
        a.mov_mr32_sib(R_CAGE, SCR0, 1, count, SCR1);
        a.mov_rm32(SCR0, Rbp, -156);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.buf.bind(miss);
        a.buf.bind(exit);
        a.mov_rr(Rsp, Rbp);
        for reg in kept.into_iter().rev() {
            a.pop(reg);
        }
        a.buf.bind(done);
        Some(())
    }
}
