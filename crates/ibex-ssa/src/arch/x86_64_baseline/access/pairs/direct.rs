//! @ref LLP 0032.003#2.1 — preflight a private worklist call through its constant return.
use super::*;
mod finish;
pub(in super::super) mod proof;
mod repeat;
// A zero denotes a callback return, one denotes fresh entry. The
// noncollecting decision uses at most twenty words, down to -144.
pub(in super::super) const PROTOTYPE: i32 = OFF_TMP_OUT - 80;
pub(crate) use finish::Finish;
// After the comparison no decision temporaries remain live. Share
// two call scratch slots only up to the next lookup miss or return.
pub(in super::super) const PACKED: i32 = OFF_TMP_OUT - 32;
pub(in super::super) const INPUT: i32 = OFF_TMP_OUT - 40;
use crate::arch::x86_64_method::Method;
use crate::hir::Terminator;
use crate::lir::{LirFunction, Loc};
use loop_methods::stores::Preflight;

#[derive(Debug, Clone)]
pub(crate) struct Plan {
    pub(in crate::arch) repeat: Option<repeat::Repeat>,
    pub(in super::super) result: ValId,
    pub(in super::super) id: u32,
    target: usize,
    constructor: Global,
    array: Global,
    layout: Layout,
    shape: u32,
    pop: ObjectSlot,
    push: ObjectSlot,
    pub(in super::super) slots: i32,
    pub(in super::super) roots: i32,
    pub(in super::super) body: Preflight,
}

impl Plan {
    pub(in super::super) fn stable_during(&self, written: &[u32]) -> bool {
        let global = |g| match g {
            Global::Inline(field) => field.shape,
            Global::Overflow { shape, .. } => shape,
        };
        [
            self.layout.props.shape,
            self.pop.shape,
            self.push.shape,
            global(self.array),
            global(self.constructor),
        ]
        .iter()
        .all(|s| !written.contains(s))
    }
}
pub(crate) fn select(
    vm: &Vm,
    module: u32,
    h: &HirFunction,
    l: &LirFunction,
    cfg: &crate::CompileConfig,
) -> Option<Box<Plan>> {
    if l.loop_methods.is_empty()
        || !cfg.build.method_loop
        || !cfg.build.despec_pcs.is_empty()
        || std::env::var_os("IBEX_JIT_NO_DIRECT_STEP").is_some()
    {
        return None;
    }
    // Only the true edge can skip a contiguous lookup, call and truth test.
    // The existing slow path still owns all three instructions on a miss.
    let p = *l.methods.iter().find(|p| {
        p.shape != 0 && matches!(&h.inst(p.result).op,HirOp::Call{args,..} if args.len()==2)
    })?;
    let HirOp::Call {
        args,
        callee,
        this_val,
        ..
    } = &h.inst(p.result).op
    else {
        return None;
    };
    if l.caller_mask(p.result).0 != 0
        || !args
            .iter()
            .all(|v| matches!(l.val_loc[v.0 as usize], Loc::RootSlot(_)))
    {
        return None;
    }
    let block = h
        .blocks
        .iter()
        .find(|b| b.insts.contains(&h.inst(p.result).id))?;
    let Terminator::Branch {
        cond,
        then_bb,
        ref then_args,
        then_backedge: false,
        ..
    } = block.term
    else {
        return None;
    };
    let mut tail = block
        .insts
        .iter()
        .rev()
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead);
    let target = then_bb.0 as usize;
    if tail.next()?.val != cond
        || tail.next()?.val != p.result
        || tail.next()?.val != *callee
        || !then_args.is_empty()
        || !h.blocks[target].params.is_empty()
        || !matches!(h.inst(cond).op,HirOp::ToTruthy(v) if v==p.result)
        || !matches!(l.val_loc[this_val.0 as usize], Loc::RootSlot(_))
        || l.caller_mask(*callee).0 != 0
        || l.block_live_in[target]
            .iter()
            .any(|v| [p.result, *callee, cond].contains(v))
    {
        return None;
    }
    // A previous store suggests an output. It is not a proof. The update
    // compares its selected record with this live root before its first write.
    let mut before = block
        .insts
        .iter()
        .take_while(|i| **i != h.inst(p.result).id)
        .filter_map(|i| {
            let ins = &h.insts[i.0 as usize];
            let HirOp::StoreObjSlot { obj, val, .. } = ins.op else {
                return None;
            };
            if ins.dead || val != args[0] {
                return None;
            }
            let HirOp::GuardObjShape { val, .. } = h.inst(obj).op else {
                return None;
            };
            let Loc::RootSlot(root) = l.val_loc[val.0 as usize] else {
                return None;
            };

            l.block_live_in[target].contains(&val).then_some(root)
        });
    let root = before.next()?;
    // Restrict the second lowering to one small, capture-free child and
    // reuse its ordinary first-pop and update proofs without recursing.
    if std::env::var_os("IBEX_JIT_NO_FIRST_OBJECT").is_some()
        || std::env::var_os("IBEX_JIT_NO_FRESH_APPEND").is_some()
    {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let meta = view.function_meta(p.id)?;
    if meta.code_len > 256
        || meta.num_params != 2
        || meta.num_upvalues != 0
        || meta.exc_count != 0
        || meta.flags != 0
        || !m.jit_despec_pcs.get(p.id as usize)?.is_empty()
    {
        return None;
    }
    // Repeat ordinary loop admission for the child, including private
    // cache operands and observed methods. No new entry is installed.
    let bytes = view.function_code(&meta)?;
    let body = decode_all(bytes).ok()?;
    loop_methods::candidate(m.ics_storage.get(p.id as usize)?, bytes, &body, false)?;
    let snap = FeedbackSnapshot::capture_with_body(vm, module, p.id, None, &body);
    let mut cfg = cfg.clone();
    cfg.build.skip_profitability = true;
    let (child, mut lir) = crate::build_and_opt_lir(&view, p.id, &snap, &cfg).ok()?;
    lir.loop_methods = loop_methods::select(vm, module, &child, &cfg)?;
    lir.methods = crate::arch::x86_64_method::select(vm, module, &child, &snap, &cfg, false);
    let e = crate::arch::x86_64::for_body(&child, &lir, false);
    let mut entry = crate::arch::x86_64_ring::live(&child, child.blocks.first()?);
    let global = entry.find(|i| !matches!(i.op, HirOp::EntryReg(_) | HirOp::LoadThis))?;
    let guard = entry.next()?;
    let read = entry.next()?;
    let construct = entry.next()?;
    let HirOp::Construct { callee, args, .. } = &construct.op else {
        return None;
    };
    if !args.is_empty()
        || read.val != *callee
        || !matches!(global.op, HirOp::LoadGlobal)
        || e.ta_cache.reserved()
        || lir.caller_mask(construct.val).0 != 0
    {
        return None;
    }
    let site = nested::select(vm, module, &child, *callee, construct.val)?;
    let Kind::Array {
        global: array,
        lazy: true,
    } = site.kind
    else {
        return None;
    };
    let (obj, slot, overflow) = match child.inst(*callee).op {
        HirOp::LoadObjSlot { obj, slot } => (obj, slot, false),
        HirOp::LoadObjOverflowSlot { obj, ov_slot, .. } => (obj, ov_slot, true),
        _ => return None,
    };
    let HirOp::GuardObjShape {
        val,
        shape_id: shape,
        min_inline_cap: cap,
        ..
    } = child.inst(obj).op
    else {
        return None;
    };
    if val != global.val || obj != guard.val {
        return None;
    }
    // Honor the exact inline/overflow split, including wide globals.
    let constructor = if overflow {
        let exact = u16::try_from(*child.overflow_caps.get(&shape)?).ok()?;
        if exact < cap {
            return None;
        }
        Global::Overflow {
            shape,
            slot,
            cap: exact,
        }
    } else {
        if slot.checked_add(1)? != cap {
            return None;
        }
        Global::Inline(ObjectSlot { shape, slot })
    };
    let add = entry.next()?;
    let HirOp::CallProp { obj, args, .. } = &add.op else {
        return None;
    };
    if *obj != construct.val
        || args.len() != 1
        || !matches!(child.inst(args[0]).op, HirOp::EntryReg(0))
    {
        return None;
    }
    let method = lir
        .methods
        .iter()
        .find(|m| m.result == add.val && m.append.is_some())?;
    let plan = method.append?;
    if plan.field.slot != 0 || method.epoch != p.epoch {
        return None;
    }
    let pop = e.first_pop_plan(construct.val, plan.field, method.epoch)?;
    if pop.native.shape != plan.method.shape {
        return None;
    }
    let step = e.first_update(pop.body, pop.header, pop.result, method.epoch, module)?;
    let HirOp::GuardNum { val, .. } = child.inst(step.compare).op else {
        return None;
    };
    let prefix: Vec<_> = entry.take(5).collect();
    if prefix.len() > 4
        || !prefix.iter().any(|i| i.val == step.compare)
        || !matches!(child.inst(val).op, HirOp::EntryReg(1))
        || prefix.iter().any(|i| {
            i.val != step.compare && !matches!(i.op, HirOp::ConstF64(_) | HirOp::ConstI32(_))
        })
    {
        return None;
    }
    let Terminator::Branch { else_bb, .. } = child.blocks[pop.header].term else {
        return None;
    };
    let Terminator::Return(v) = child.blocks[else_bb.0 as usize].term else {
        return None;
    };
    if !matches!(child.inst(v).op, HirOp::ConstTagged(VAL_ETAG_TRUE)) {
        return None;
    }
    let slots = i32::from(p.regs)
        + step
            .slots
            .max(i32::from(site.regs.max(method.regs).max(pop.regs)));
    let body = step.preflight(root)?;
    if body.method.shape != p.shape
        || body.method.epoch != p.epoch
        || body.method.module != p.module
    {
        return None;
    }
    Some(Box::new(Plan {
        repeat: repeat::select(vm, module, h, l),
        target,
        result: p.result,
        id: p.id,
        constructor,
        array,
        layout: site.layout,
        shape: method.shape,
        pop: pop.native,
        push: plan.method,
        slots,
        roots: i32::from(lir.num_root_slots) * 8,
        body,
    }))
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn try_direct_step(&mut self, method: Method, obj: ValId) {
        let Some(p) = self
            .lir
            .direct_step
            .as_deref()
            .filter(|p| p.result == method.result && p.id == method.id)
        else {
            return;
        };
        let HirOp::Call { args, .. } = &self.hir.inst(method.result).op else {
            return;
        };
        let miss = self.buf.new_label();
        #[cfg(test)]
        EMITTED.set(true);
        // Ordinary entry, including callback returns, must forget any
        // captured input and pack the live argument again. The null edge
        // arrives after these instructions with both scratch slots set.
        let finish = self.joined_step;
        if let Some(f) = finish {
            self.load_gp(SCR0, args[1]);
            let mut a = X64Asm::new(&mut self.buf);
            crate::arch::x86_64_vm_stubs::pack_number(&mut a, Rdi, miss);
            a.mov_mr32(Gpr::Rbp, PACKED, Rdi);
            a.xor32_rr(SCR1, SCR1);
            a.mov_mr32(Gpr::Rbp, INPUT, SCR1);
            if f.repeat.is_some() {
                a.mov_mr32(Gpr::Rbp, PROTOTYPE, SCR1);
            }
            self.load_gp(SCR0, obj);
            self.buf.bind(f.entry);
        }
        let mut a = X64Asm::new(&mut self.buf);
        // This is the original lookup, before any argument expressions.
        // Both actual arguments are already in roots. Only prechecked
        // inline record writes can follow the two direct prototype reads.
        let proof = proof::Links::select(method, p);
        // Both planner methods use overflow slots. On an uninterrupted
        // link every effect is an inline store to the reset or output
        // shape. Require both disjoint from all other proof inputs.
        let cached = finish
            .filter(|f| f.repeat.is_some())
            .filter(|f| {
                let written = [f.reset.unwrap().shape(), f.field.shape];
                proof.is_some() && !written.contains(&method.shape) && p.stable_during(&written)
            })
            .map(|_| {
                let ready = a.buf.new_label();
                a.cmp32_mi(Gpr::Rbp, PROTOTYPE, 1);
                a.jcc(Cc::A, ready);
                ready
            });
        if let Some(row) = &proof {
            #[cfg(test)]
            EMITTED_PROOF.set(true);
            // The constructor check also indexes the current module's
            // entry table. Validate the module before either lookup.
            method.check_entry(&mut a, miss, 0);
            row.emit(&mut a, method, p, miss);
        } else {
            method.guard_pair(&p.body.method, &mut a, miss);
            method.check_entry(&mut a, miss, 0);
        }
        if cached.is_none() {
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 26);
            a.jcc(Cc::Be, miss);
        }
        a.cmp32_mi(R_VM, VM_OFF_GC_STRESS as i32, 0);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi(R_VM, VM_OFF_AOT_DEPTH as i32, C_AOT_MAX_DEPTH as i32);
        a.jcc(Cc::Ae, miss);
        a.mov_rm64(SCR3, R_FP, FP_OFF_REGS as i32);
        guard_frames(&mut a, miss, 4, p.slots, SCR3);
        a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_SP as i32);
        a.lea(SCR0, SCR0, p.roots);
        a.cmp_rm64(SCR0, R_VM, VM_OFF_JIT_ROOT_END as i32);
        a.jcc(Cc::A, miss);
        if let Some(ready) = cached {
            a.buf.bind(ready);
            a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 26);
            a.jcc(Cc::Be, miss);
        }
        let reset = finish
            .filter(|f| a.buf.loop_records && f.repeat.is_some())
            .and_then(|f| {
                let Loc::RootSlot(root) = self.lir.val_loc[f.old.0 as usize] else {
                    return None;
                };
                Some((f.reset?, i32::from(root) * 8))
            });
        p.body.check(&mut a, miss, finish.map(|f| f.last), reset);
        // Keep the full lazy queue eligibility and reservation. A failed
        // update still needs its original constructor and both backings.
        if proof.is_none() {
            proof::queue(&mut a, p, miss, false);
        }
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, SCR2, 168);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        if finish.is_none() {
            self.load_gp(SCR0, args[1]);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ae, miss);
            a.movq_xmm_gpr(F_SCR1, SCR0);
        }
        self.load_gp(SCR0, args[0]);
        let mut a = X64Asm::new(&mut self.buf);
        forward::untag_object(&mut a, miss);
        let repeated = a.buf.chain_lookups && finish.is_some_and(|f| f.repeat.is_some());
        p.body
            .commit(&mut a, miss, finish.is_some(), None, repeated);
        // Only a constant true return is admitted. No skipped value
        // appears in the destination's live-in set, including deopts.
        if let Some(f) = finish {
            f.end(self, p.body.predicted)
        } else {
            a.jmp(self.bb_labels[p.target]);
        }
        self.buf.bind(miss);
        self.load_gp(SCR0, obj);
    }
}

#[cfg(test)]
thread_local! {
    pub(in crate::arch) static EMITTED_REPEAT:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    pub(in crate::arch) static EMITTED_FINISH:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    pub(in crate::arch) static EMITTED_PROOF:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
    pub(in crate::arch) static EMITTED:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
