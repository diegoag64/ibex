//! @ref LLP 0032.002#2.4 — reuse the caller's checked constructor in a factory.
use super::*;

impl X64Emitter<'_> {
    pub(in crate::arch) fn factory_prefix(&mut self, ids: &[InstId]) -> Option<usize> {
        let h = self.hir;
        let first = &h.insts[ids[0].0 as usize];
        let owner = match first.op {
            HirOp::LoadGlobal => Some((first.val, 1)),
            // @ref LLP 0032.002#2.4 — a hoisted global still feeds the
            // first live guard. Start at that guard and keep its exit map.
            HirOp::GuardObjShape { val, .. }
                if matches!(h.inst(val).op, HirOp::LoadGlobal)
                    && self.lir.pairs.len() >= 2
                    && std::env::var_os("IBEX_JIT_NO_SIBLING_PAIR").is_none() =>
            {
                Some((val, 0))
            }
            _ => None,
        };
        if !self.lir.pairs.is_empty()
            && let Some((global, skip)) = owner
            && let Some(n) = self.nested_prefix(ids, global, skip)
        {
            return Some(n);
        }
        if self.lir.record_chains.is_empty() && self.lir.pairs.is_empty() {
            return None;
        }
        let skip = usize::from(matches!(first.op, HirOp::LoadGlobal));
        let guard = &h.insts[ids.get(skip)?.0 as usize];
        let HirOp::GuardObjShape {
            val: global, deopt, ..
        } = guard.op
        else {
            return None;
        };
        if !matches!(h.inst(global).op, HirOp::LoadGlobal) || (skip == 1 && global != first.val) {
            return None;
        }
        let at = ids.iter().take(32).position(|id| {
            let i = &h.insts[id.0 as usize];
            !i.dead && matches!(i.op, HirOp::Call { .. } | HirOp::CallProp { .. })
        })?;
        let call = h.insts[ids[at].0 as usize].val;
        let (path, site) = self
            .lir
            .record_chains
            .iter()
            .find_map(|chain| match chain {
                Chain::Records(c) if c.steps[0].result == call => Some((c.path, c.site)),
                Chain::Unit(u) if u.first == call => Some(u.constructor()),
                _ => None,
            })
            .or_else(|| {
                let site = self.lir.pairs.iter().find(|p| p.result == call)?;
                let Kind::Forwarded(Plan {
                    inputs: Inputs::Composite(c),
                    ..
                }) = site.kind
                else {
                    return None;
                };
                std::env::var_os("IBEX_JIT_NO_COMPOSITE_PREFIX")
                    .is_none()
                    .then_some((c.path, *site))
            })?;
        let layout = site.layout;
        let Kind::Forwarded(plan) = site.kind else {
            return None;
        };
        if h.overflow_caps.contains_key(&layout.props.shape) {
            return None;
        }
        if std::env::var_os("IBEX_JIT_NO_CTOR_PATH").is_some() {
            return None;
        }
        let n = skip + 2 * (path.iter().flatten().count() + 1);
        // All argument evaluation after this prefix must be read-only,
        // with no safepoints or helpers that could reuse the call scratch.
        if n > at
            || ids[n..at].iter().any(|id| {
                let i = &h.insts[id.0 as usize];
                !i.dead
                    && !matches!(
                        i.op,
                        HirOp::GuardObjShape { .. }
                            | HirOp::LoadObjSlot { .. }
                            | HirOp::LoadObjSlotPoly { .. }
                    )
            })
        {
            return None;
        }
        let prefix: Vec<_> = ids[..n].iter().map(|id| &h.insts[id.0 as usize]).collect();
        if prefix.iter().any(|i| i.dead) {
            return None;
        }
        let mut ins = &prefix[skip..];
        let mut parent = global;
        for g in path
            .into_iter()
            .flatten()
            .chain([Global::Inline(layout.props)])
        {
            parent = norm::step(h, &mut ins, parent, g)?;
        }
        let following = self.next_composite(site);
        let save = following.map(|_| (path.iter().flatten().count() - 1, COMPOSITE_OWNER));
        let miss = self.checked_lookup(&prefix, deopt, path, save, false)?;
        if let Some((block, ctor, param)) = following {
            self.after_composite = Some(Following {
                block,
                call,
                ctor,
                param,
                success: self.buf.new_label(),
            });
        }
        let mut a = X64Asm::new(&mut self.buf);
        let deferred = plan.wrapper.proof_at_lookup && plan.wrapper.accepts_raw(None);
        if deferred {
            a.mov32_rr(SCR2, SCR0);
        } else {
            crate::arch::x86_64_call::guard_known_closure(&mut a, layout.id, miss);
        }
        let checked = plan.wrapper.proof_at_lookup.then(|| {
            let original = a.buf.new_label();
            let ready = a.buf.new_label();
            let section = a.buf.active;
            // A cold tier or forwarding-table miss still permits the original
            // SSA lookup. Keep its actual constructor for that path.
            a.mov_mr32(Gpr::Rbp, SAVED_PROTOTYPE, SCR2);
            a.cmp32_mi(R_VM, VM_OFF_CUR_MODULE_ID as i32, site.module as i32);
            a.jcc(Cc::Ne, original);
            plan.wrapper.guard(&mut a, site.module, layout, 3, original);
            certificate::guard_storage(&mut a, plan.wrapper, layout, original);
            a.or_rr(SCR3, Rdi);
            if section == Section::Far {
                a.jmp(ready);
            } else {
                a.buf.set_section(Section::Far);
            }
            a.buf.bind(original);
            a.mov_rm32(SCR2, Gpr::Rbp, SAVED_PROTOTYPE);
            if deferred {
                a.mov32_rr(SCR0, SCR2);
                crate::arch::x86_64_call::guard_known_closure(&mut a, layout.id, miss);
            }
            #[cfg(test)]
            EMITTED_PREFIX_PROOF.set(true);
            (ready, section)
        });
        layout.prototype(&mut a, miss);
        a.cmp32_ri(Rdi, plan.wrapper.shape as i32);
        a.jcc(Cc::Ne, miss);
        if let Some((ready, section)) = checked {
            if section != Section::Far {
                a.jmp(ready);
                a.buf.set_section(section);
            }
            a.buf.bind(ready);
        }
        let slot = if matches!(plan.inputs, Inputs::Composite(_)) {
            COMPOSITE_PROTOTYPE
        } else {
            SAVED_PROTOTYPE
        };
        a.mov_mr64(Gpr::Rbp, slot, SCR3);
        a.sar_imm(SCR3, 32);
        a.mov32_rr(SCR0, SCR3);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        self.store_gp(parent, SCR0);
        // The key is the SSA instruction, never a function id shared
        // between call sites. Ineligible calls ignore the saved link.
        self.saved_factory = Some(call);
        #[cfg(test)]
        EMITTED_FACTORY_PATH.set(true);
        Some(n)
    }
}

// @ref LLP 0032.002#2.4 — adjacent constructors can have a common
// owner. Check the prefix once and keep only its last object in scratch.
impl X64Emitter<'_> {
    fn nested_prefix(&mut self, ids: &[InstId], global: ValId, skip: usize) -> Option<usize> {
        let h = self.hir;
        let (at, ctor) = ids.iter().take(12).enumerate().find_map(|(n, id)| {
            let ins = &h.insts[id.0 as usize];
            (!ins.dead && matches!(ins.op, HirOp::Construct { .. })).then_some((n, ins))
        })?;
        let HirOp::Construct { callee, .. } = ctor.op else {
            return None;
        };
        let site = self.lir.pairs.iter().find(|p| p.result == ctor.val)?;
        let Kind::Forwarded(Plan {
            inputs: Inputs::Child(child),
            ..
        }) = site.kind
        else {
            return None;
        };
        let mut path = child.path;
        let depth = path.iter().flatten().count();
        if depth < 2 || std::env::var_os("IBEX_JIT_NO_NESTED_PATH").is_some() {
            return None;
        }
        let prefix: Vec<_> = ids[..at]
            .iter()
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead)
            .collect();
        if prefix.len() != skip + 2 * depth {
            return None;
        }
        let HirOp::GuardObjShape { deopt, .. } = prefix[skip].op else {
            return None;
        };
        let mut parent = global;
        let mut ins = &prefix[skip..];
        for field in path[..depth - 1].iter().flatten() {
            parent = norm::step(h, &mut ins, parent, *field)?;
        }
        let HirOp::GuardObjShape {
            shape_id: shape, ..
        } = ins[0].op
        else {
            return None;
        };
        let outer = match ins[1].op {
            HirOp::LoadObjSlot { slot, .. } => Global::Inline(ObjectSlot { shape, slot }),
            HirOp::LoadObjOverflowSlot { ov_slot: slot, .. } => Global::Overflow {
                shape,
                slot,
                cap: u16::try_from(*h.overflow_caps.get(&shape)?).ok()?,
            },
            _ => return None,
        };
        if norm::step(h, &mut ins, parent, outer)? != callee {
            return None;
        }
        path[depth - 1] = Some(outer);
        let previous = self.after_composite.is_some_and(|f| f.ctor == ctor.val);
        self.checked_lookup(
            &prefix,
            deopt,
            path,
            Some((depth - 1, SAVED_OWNER)),
            previous,
        )?;
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        self.store_gp(callee, SCR0);
        self.saved_factory = Some(ctor.val);
        #[cfg(test)]
        EMITTED_NESTED_PATH.set(true);
        Some(at)
    }

    // Replay the first guard on any miss. The last read gets its normal
    // SSA home, so even later argument exits can use it.
    fn checked_lookup(
        &mut self,
        prefix: &[&HirInst],
        deopt: u32,
        path: [Option<Global>; 4],
        save_owner_before: Option<(usize, i32)>,
        previous: bool,
    ) -> Option<Label> {
        let h = self.hir;
        let hidden: Vec<_> = prefix[..prefix.len() - 1].iter().map(|i| i.val).collect();
        if !project::private(h, prefix, &hidden)
            || h.deopts[deopt as usize]
                .reg_map
                .iter()
                .any(|(_, v)| hidden.contains(v))
        {
            return None;
        }
        let miss = self.alloc_deopt_stub(deopt);
        let mut a = X64Asm::new(&mut self.buf);
        if !previous && save_owner_before.is_none_or(|(n, _)| n == 2)
            && owners::lookup(&mut a, path, Some(h), save_owner_before.map(|(_, slot)| slot), miss).is_some()
        {
            return Some(miss);
        }
        let known = previous.then(|| {
            let known = a.buf.new_label();
            a.mov_rm32(SCR0, Gpr::Rbp, COMPOSITE_OWNER);
            a.cmp32_mi(Gpr::Rbp, COMPOSITE_PROTOTYPE, 0);
            a.jcc(Cc::Ne, known);
            known
        });
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        for (i, step) in path.into_iter().flatten().enumerate() {
            if let Some((_, slot)) = save_owner_before.filter(|(n, _)| *n == i) {
                if let Some(known) = known {
                    a.buf.bind(known);
                }
                a.mov_mr32(Gpr::Rbp, slot, SCR0);
            }
            if let Global::Inline(field) = step
                && let Some(&cap) = h.overflow_caps.get(&field.shape)
            {
                // @ref LLP 0032.002#2.4 — this shape also has overflow
                // reads. Its required split can prove the inline bound.
                if let Ok(needed) = u16::try_from(cap)
                    && needed > field.slot
                    && record_guards()
                {
                    crate::arch::x86_64_slots::global::guard(
                        &mut a,
                        R_CAGE,
                        SCR0,
                        SCR1,
                        field.shape,
                        needed,
                        miss,
                    );
                    a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset_of(field.slot));
                    object(&mut a, SCR0, miss);
                    continue;
                }
                a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
                a.cmp32_ri(SCR1, cap as i32);
                a.jcc(Cc::Ne, miss);
            }
            step.load_from(&mut a, R_CAGE, SCR0, SCR1, miss);
        }
        Some(miss)
    }
}

// @ref LLP 0032.002#2.4 — a successful composite leaves both the owner and
// an instance of the same constructor required by the next nested call.
// The composite uses a0 through a5. This call-free edge borrows a6.
const COMPOSITE_OWNER: i32 = OFF_TMP_OUT - 64;

#[derive(Clone, Copy)]
pub(in crate::arch) struct Following {
    block: usize,
    call: ValId,
    pub(in super::super) ctor: ValId,
    param: ValId,
    success: Label,
}

impl X64Emitter<'_> {
    fn next_composite(&self, site: Site) -> Option<(usize, ValId, ValId)> {
        use crate::{hir::Terminator, lir::Loc};
        let Kind::Forwarded(Plan {
            inputs: Inputs::Composite(c),
            wrapper,
        }) = site.kind
        else {
            return None;
        };
        let h = self.hir;
        if h.has_exc_handlers
            || self.ta_cache.reserved()
            || self.lir.predicate.is_some()
            || std::env::var_os("IBEX_JIT_NO_SIBLING_PAIR").is_some()
        {
            return None;
        }
        let (i, _) = h.blocks.iter().enumerate().find(|(i, b)| {
            let Terminator::Jump {
                target,
                ref args,
                is_backedge: false,
            } = b.term
            else {
                return false;
            };
            target.0 as usize == i + 1
                && args == &[site.result]
                && b.insts
                    .iter()
                    .rev()
                    .map(|id| &h.insts[id.0 as usize])
                    .find(|i| !i.dead)
                    .is_some_and(|i| i.val == site.result)
        })?;
        let succ = &h.blocks[i + 1];
        let [param] = succ.params[..] else {
            return None;
        };
        if !matches!(self.lir.val_loc[param.0 as usize], Loc::RootSlot(_))
            || self.lir.block_live_in[i + 1].contains(&site.result)
        {
            return None;
        }
        let mut ins = succ
            .insts
            .iter()
            .take(12)
            .map(|id| &h.insts[id.0 as usize])
            .filter(|i| !i.dead);
        if !matches!(ins.next()?.op, HirOp::LoadGlobal) {
            return None;
        }
        // The entire prefix must start here. nested_prefix will also
        // check every use, slot and recovery map before accepting it.
        let depth = c.path.iter().flatten().count();
        if depth < 2 {
            return None;
        }
        for _ in 0..depth {
            if !matches!(ins.next()?.op, HirOp::GuardObjShape { .. })
                || !matches!(
                    ins.next()?.op,
                    HirOp::LoadObjSlot { .. } | HirOp::LoadObjOverflowSlot { .. }
                )
            {
                return None;
            }
        }
        let ctor = ins.next()?;
        if !matches!(ctor.op, HirOp::Construct { .. }) {
            return None;
        }
        let parent = self.lir.pairs.iter().find(|p| p.result == ctor.val)?;
        let Kind::Forwarded(Plan {
            inputs: Inputs::Child(child),
            ..
        }) = parent.kind
        else {
            return None;
        };
        if site.module != parent.module
            || c.path != child.path
            || site.layout.id != child.layout.id
            || site.layout.props != child.layout.props
            || wrapper != child.wrapper
        {
            return None;
        }
        Some((i + 1, ctor.val, param))
    }

    pub(in super::super) fn composite_successor(&self, site: Site) -> Option<(ValId, Label)> {
        let f = self.after_composite.filter(|f| f.call == site.result)?;
        Some((f.param, f.success))
    }

    pub(in crate::arch) fn enter_composite_successor(&mut self, bi: usize) {
        if let Some(f) = self.after_composite
            && f.block == bi
        {
            // The helper replay and every other incoming edge must run
            // the normal lookup. Only the successful producer skips this.
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(SCR0, SCR0);
            a.mov_mr32(Gpr::Rbp, COMPOSITE_PROTOTYPE, SCR0);
            a.buf.bind(f.success);
        }
    }
}
