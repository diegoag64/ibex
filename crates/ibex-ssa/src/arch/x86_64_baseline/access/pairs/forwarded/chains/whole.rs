//! @ref LLP 0032.002#2.4 — a returning, call-free arithmetic region over guarded fields.
use super::*;
use crate::arch::x86_64::ALLOC_FP;
use crate::hir::{NumBinOp, Terminator};
use crate::lir::Loc;

#[derive(Clone, Copy)]
enum Number {
    Field(usize, u16),
    Const(u64),
    Bin(NumBinOp, Xmm, Xmm),
    Neg(Xmm),
}
struct Whole {
    chain: Records,
    plan: Plan,
    tail: tail::Tail,
    epoch: u32,
    numbers: Vec<(Number, Xmm)>,
    fields: [[Xmm; 3]; 2],
    scalar: Xmm,
    methods: [(u32, u16); 2],
    holder: ObjectSlot,
}
impl Whole {
    fn select(e: &X64Emitter<'_>, bi: usize, ids: &[InstId], start: usize) -> Option<Self> {
        let h = e.hir;
        if h.blocks.len() != 1
            || bi != 0
            || h.has_exc_handlers
            || e.lir.record_chains.is_empty()
            || std::env::var_os("IBEX_JIT_NO_WHOLE_RECORDS").is_some()
        {
            return None;
        }
        let Terminator::Return(result) = h.blocks[bi].term else {
            return None;
        };
        let all: Vec<_> = ids.iter().map(|id| &h.insts[id.0 as usize]).collect();
        if all[..start].iter().any(|i| {
            !i.dead
                && (!matches!(i.op, HirOp::EntryReg(_))
                    || matches!(
                        e.lir.val_loc[i.val.0 as usize],
                        Loc::FpReg(_) | Loc::FpStack(_)
                    ))
        }) {
            return None;
        }
        let entry = |v: ValId| {
            all[..start]
                .iter()
                .any(|i| !i.dead && i.val == v && matches!(i.op, HirOp::EntryReg(_)))
                && matches!(
                    e.lir.val_loc[v.0 as usize],
                    Loc::GpReg(_) | Loc::RootSlot(_) | Loc::IntStack(_)
                )
        };
        let at = start
            + all[start..]
                .iter()
                .position(|i| !i.dead && matches!(i.op, HirOp::Call { .. }))?;
        let chain = e.lir.record_chains.iter().find_map(|c| match c {
            Chain::Records(c) if c.steps.len() == 2 && c.steps[0].result == all[at].val => {
                Some(c.clone())
            }
            _ => None,
        })?;
        let mut tail = tail::Tail::select(e, all[at], &ids[at + 1..], &chain)?;
        if tail.site.result != result
            || !entry(tail.arg)
            || all[at + 1 + tail.end..].iter().any(|i| !i.dead)
            || chain.steps.iter().any(|s| !entry(s.record))
        {
            return None;
        }
        let Kind::Forwarded(plan) = chain.site.kind else {
            return None;
        };
        let Inputs::Chain {
            shape,
            constructed: true,
            ..
        } = plan.inputs
        else {
            return None;
        };
        if h.overflow_caps.contains_key(&shape)
            || h.overflow_caps.contains_key(&chain.site.layout.props.shape)
        {
            return None;
        }
        let HirOp::GuardProtoEpoch {
            expected: epoch, ..
        } = all[start].op
        else {
            return None;
        };
        // Entry arguments stay in their ordinary LIR homes throughout. Every side exit
        // before publication can therefore run the original block from its first guard.
        let mut values = Vec::<(ValId, Xmm)>::new();
        let mut program = Vec::new();
        let mut fields = [[None; 3]; 2];
        let mut guards = Vec::new();
        let mut ns = Vec::new();
        let mut scalar = None;
        let mut ticks = 0i32;
        for i in all[start + 1..at].iter().copied().filter(|i| !i.dead) {
            let lookup = |val: ValId| values.iter().find(|p| p.0 == val).map(|p| p.1);
            let op = match i.op {
                HirOp::GuardObjShape {
                    val,
                    shape_id,
                    min_inline_cap,
                    ..
                } if chain.steps.iter().any(|s| s.record == val) => {
                    if shape != shape_id || min_inline_cap > 3 {
                        return None;
                    }
                    guards.push((i.val, chain.steps.iter().position(|s| s.record == val)?));
                    continue;
                }
                HirOp::LoadObjSlotF64 { obj, slot, .. } if slot < 3 => {
                    Number::Field(guards.iter().find(|p| p.0 == obj)?.1, slot)
                }
                HirOp::ConstF64(bits) => Number::Const(bits),
                HirOp::F64Bin { op, a, b }
                    if matches!(op, NumBinOp::Add | NumBinOp::Sub | NumBinOp::Mul) =>
                {
                    Number::Bin(op, lookup(a)?, lookup(b)?)
                }
                HirOp::F64Neg(v) => Number::Neg(lookup(v)?),
                HirOp::BoxF64(v) if i.val == chain.scalar && scalar.is_none() => {
                    scalar = Some(lookup(v)?);
                    continue;
                }
                HirOp::ChargeCallFuel { count, .. } if count > 0 => {
                    ticks = ticks.checked_add(i32::from(count))?;
                    continue;
                }
                HirOp::LoadGlobal
                | HirOp::GuardObjShape { .. }
                | HirOp::LoadObjSlot { .. }
                | HirOp::LoadObjOverflowSlot { .. } => {
                    ns.push(i);
                    continue;
                }
                _ => return None,
            };
            let reg = *ALLOC_FP.get(program.len())?;
            if let Number::Field(side, slot) = op {
                fields[side][slot as usize] = Some(reg);
            }
            program.push((op, reg));
            values.push((i.val, reg));
        }
        let [global, body @ ..] = ns.as_slice() else {
            return None;
        };
        if !matches!(global.op, HirOp::LoadGlobal) || ticks > 16 {
            return None;
        }
        // The entire remaining prefix must be the same checked constructor lookup
        // used by both arithmetic producers, followed by its two real method reads.
        let mut body = body;
        let mut p = global.val;
        for step in chain
            .path
            .into_iter()
            .flatten()
            .chain([Global::Inline(chain.site.layout.props)])
        {
            if matches!(step,Global::Inline(f) if h.overflow_caps.contains_key(&f.shape)) {
                return None;
            }
            p = norm::step(h, &mut body, p, step)?;
        }
        let [holder, m1, m2] = body else { return None };
        let HirOp::GuardObjShape {
            val,
            shape_id,
            min_inline_cap,
            ..
        } = holder.op
        else {
            return None;
        };
        if val != p || shape_id == 0 || h.overflow_caps.contains_key(&shape_id) {
            return None;
        }
        let mut methods = [(0, 0); 2];
        for (i, s) in chain.steps.iter().enumerate() {
            let m = [m1, m2].into_iter().find(|v| v.val == s.callee)?;
            let HirOp::LoadObjSlot { obj, slot } = m.op else {
                return None;
            };
            if obj != holder.val {
                return None;
            }
            methods[i] = (s.id, slot);
        }
        if m1.val == m2.val || chain.steps[0].callee == chain.steps[1].callee {
            return None;
        }
        let slot = methods[0].1.max(methods[1].1);
        if min_inline_cap > slot.checked_add(1)? {
            return None;
        }
        let [a, b] = fields;
        let [Some(ax), Some(ay), Some(az)] = a else {
            return None;
        };
        let [Some(bx), Some(by), Some(bz)] = b else {
            return None;
        };
        tail.early_ticks = ticks;
        let holder = ObjectSlot {
            shape: shape_id,
            slot,
        };
        let fields = [[ax, ay, az], [bx, by, bz]];
        let scalar = scalar?;
        Some(Self {
            chain,
            plan,
            tail,
            epoch,
            numbers: program,
            fields,
            scalar,
            methods,
            holder,
        })
    }

    fn emit(&self, e: &mut X64Emitter<'_>) -> Label {
        let miss = e.buf.new_label();
        let done = e.buf.new_label();
        let Inputs::Chain { shape, .. } = self.plan.inputs else {
            unreachable!()
        };
        let mut a = X64Asm::new(&mut e.buf);
        a.cmp32_mi(R_VM, VM_OFF_PROTO_MUTATION_EPOCH as i32, self.epoch as i32);
        a.jcc(Cc::Ne, miss);
        a.guard_record_calls(1, miss);
        let rec = [SCR2, SCR3];
        for (s, r) in self.chain.steps.iter().zip(rec) {
            e.load_record_object(s.record, miss);
            let mut a = X64Asm::new(&mut e.buf);
            ObjectSlot { shape, slot: 2 }.guard(&mut a, miss);
            a.mov32_rr(r, SCR0);
        }
        // No FP entry values are live. Keep each unboxed source in its assigned
        // register until the chain consumes it, including across scratch uses.
        let mut a = X64Asm::new(&mut e.buf);
        for &(op, dst) in &self.numbers {
            match op {
                Number::Field(i, slot) => arithmetic::number(&mut a, rec[i], slot, dst, miss),
                Number::Const(bits) => {
                    a.mov_ri64(SCR0, bits);
                    a.movq_xmm_gpr(dst, SCR0);
                }
                Number::Bin(op, left, right) => {
                    a.movaps_rr(dst, left);
                    match op {
                        NumBinOp::Add => a.addsd(dst, right),
                        NumBinOp::Sub => a.subsd(dst, right),
                        NumBinOp::Mul => a.mulsd(dst, right),
                        _ => unreachable!(),
                    }
                }
                Number::Neg(input) => {
                    a.movq_gpr_xmm(SCR0, input);
                    a.mov_ri64(SCR1, 1u64 << 63);
                    a.buf.emit_bytes(&[0x4c, 0x31, 0xd8]); // xor rax, r11: flip only the sign
                    a.movq_xmm_gpr(dst, SCR0);
                }
            }
        }
        a.movq_gpr_xmm(SCR0, self.scalar);
        a.guard_finite(SCR0, miss);
        a.movsd_mr(Gpr::Rbp, OFF_TMP_OUT - 48, self.scalar);
        self.chain.calculate(e, self.plan, miss, Some(&self.fields));
        let mut a = X64Asm::new(&mut e.buf);
        a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        let last = self.chain.path.iter().flatten().count() - 1;
        Global::load_chain(&mut a, self.chain.path.into_iter().flatten(), miss, |a, i, _| {
            if i == last {
                a.mov_mr32(Gpr::Rbp, tail::OWNER, SCR0);
            }
        });
        crate::arch::x86_64_call::guard_known_closure(&mut a, self.chain.site.layout.id, miss);
        a.mov_mr32(Gpr::Rbp, tail::INNER_SHAPE, SCR2);
        self.chain.site.layout.prototype(&mut a, miss);
        a.cmp32_ri(Rdi, self.plan.wrapper.shape as i32);
        a.jcc(Cc::Ne, miss);
        a.sar_imm(SCR3, 32);
        a.mov32_rr(Rdi, SCR3);
        self.holder.guard_at(&mut a, R_CAGE, Rdi, SCR1, miss);
        for (id, slot) in self.methods {
            a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, offset_of(slot));
            a.test32_ri(SCR0, SV_TAG_MASK);
            a.jcc(Cc::Ne, miss);
            crate::arch::x86_64_call::guard_method_closure(&mut a, id, miss);
        }
        a.mov_rm64(SCR2, R_VM, VM_OFF_JIT_FNS as i32);
        a.test_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        for (id, _) in self.methods {
            a.test_entry(SCR0, SCR2, id);
            a.jcc(Cc::E, miss);
        }
        a.mov_rm32(SCR2, Gpr::Rbp, tail::INNER_SHAPE);
        e.finish_record_with_tail(self.chain.site, self.plan, &[], done, miss, Some(self.tail));
        done
    }
}
impl X64Emitter<'_> {
    pub(in crate::arch) fn whole_record_body(
        &mut self,
        bi: usize,
        ids: &[InstId],
        start: usize,
    ) -> Option<Label> {
        let p = Whole::select(self, bi, ids, start)?;
        #[cfg(test)]
        super::EMITTED_WHOLE_RECORDS.set(true);
        Some(p.emit(self))
    }
}
