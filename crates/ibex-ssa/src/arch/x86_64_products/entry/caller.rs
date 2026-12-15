//! @ref LLP 0032.003#2.2 — bounded products at a saved-method call.
use super::*;
use crate::arch::x86_64::F_SCR1;
use crate::{CompileConfig, snapshot::FeedbackSnapshot};
use ibex_vm::Vm;
mod matrix;

#[derive(Clone, Copy, Debug)]
struct Array {
    arg: Option<u8>,
    shape: u32,
    alternate: u32,
    cap: u16,
    slot: u16,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ProductCall {
    src: Array,
    dst: Array,
    i: u8,
    j: u8,
    factor: u8,
    count: u8,
    carry: u8,
    bound: i32,
    bits: u8,
    masked: bool,
    carry_max: i32,
    pub(in crate::arch) single: bool,
}

// Resolve the child's own slots now. A caller's live IC table belongs to
// a different function and must never be indexed with the child's sites.
fn array(h: &HirFunction, field: Field) -> Option<Array> {
    let (shape, alternate, slot, cap) = match field.slot {
        Slot::Guarded {
            shape,
            alternate,
            cap,
            slot,
        } => (shape, alternate, slot, cap),
        Slot::Cached { site, result } => {
            let slots = if let Some((_, slots)) = h.soft_reads.iter().find(|p| p.0 == result) {
                slots.entries()
            } else {
                &h.inline_pairs.iter().find(|p| p.0 == site)?.1[..]
            };
            let &(shape, slot) = slots.first()?;
            let &(alternate, other) = slots.get(1).unwrap_or(&slots[0]);
            if slot != other || slots.len() > 2 {
                return None;
            }
            (shape, alternate, slot, slot.checked_add(1)?)
        }
    };
    Some(Array {
        arg: field.arg,
        shape,
        alternate,
        cap,
        slot,
    })
}

impl ProductCall {
    pub(in crate::arch) fn select(
        vm: &Vm,
        module: u32,
        id: u32,
        h: &HirFunction,
        args: &[ValId],
        cfg: &CompileConfig,
        prior: Option<Self>,
    ) -> Option<Self> {
        let constant = |arg: ValId, n| matches!(h.inst(arg).op, BoxF64(v) if number(h,v,n));
        if args.len() < 3 {
            return None;
        }
        let m = vm.modules.get(module as usize)?;
        let view = m.view();
        let meta = view.function_meta(id)?;
        if meta.flags != 0
            || meta.num_upvalues != 0
            || meta.exc_count != 0
            || meta.code_len > 256
            || usize::from(meta.num_params) != args.len()
            || m.jit_fns[id as usize].is_none()
        {
            return None;
        }
        // Reuse a callee proof across sites, but validate each site's
        // actual arguments. No caller SSA value is stored in this plan.
        let mut p = if let Some(proof) = prior {
            proof
        } else {
            let bytes = view.function_code(&meta)?;
            let code = ibex_bc::decode::decode_all(bytes).ok()?;
            if !code
                .iter()
                .any(|d| d.op.jump_target().is_some_and(|t| t < d.pc))
                || !ibex_bc::decode::distinct_inline_caches(bytes, &code)
            {
                return None;
            }
            let feedback = FeedbackSnapshot::capture_with_body(vm, module, id, None, &code);
            let mut cfg = cfg.clone();
            cfg.build
                .despec_pcs
                .clone_from(&m.jit_despec_pcs[id as usize]);
            let (child, _) = crate::build_and_opt_lir(&view, id, &feedback, &cfg).ok()?;
            let e = entry(&child)?;
            Self {
                src: array(&child, e.src)?,
                dst: array(&child, e.dst)?,
                i: e.i,
                j: e.j,
                factor: e.factor,
                count: e.count,
                carry: e.carry,
                bound: e.bound,
                bits: e.bits,
                masked: e.masked,
                carry_max: e.carry_max,
                single: false,
            }
        };
        let fields = [p.src.arg, p.dst.arg].into_iter().flatten();
        if fields
            .chain([p.i, p.j, p.factor, p.count, p.carry])
            .any(|i| usize::from(i) >= args.len())
        {
            return None;
        }
        p.single =
            constant(args[usize::from(p.count)], 1.0) && constant(args[usize::from(p.carry)], 0.0);
        let disable = if p.single {
            "IBEX_JIT_NO_SINGLE_PRODUCT"
        } else {
            "IBEX_JIT_NO_PRODUCT_CALLS"
        };
        std::env::var_os(disable).is_none().then_some(p)
    }
}

// @ref LLP 0032.003#2.2 — given a positive-zero seed and unit
// increment, finite sums and products remain whole, including above
// 2^53. No operation introduces negative zero. Conversion overflow
// and nonfinite results still fail the full unsigned range check.
fn integer_index(h: &HirFunction, key: ValId) -> bool {
    fn whole(h: &HirFunction, v: ValId, depth: u8) -> bool {
        match h.inst(v).op {
            ConstF64(bits) => {
                let n = f64::from_bits(bits);
                n.is_sign_positive() && n.fract() == 0.0
            }
            F64Bin {
                op: NumBinOp::Add | NumBinOp::Mul,
                a,
                b,
            } if depth > 0 => whole(h, a, depth - 1) && whole(h, b, depth - 1),
            BlockParam { block, .. } if block.0 != 0 && h.entry_bc_pc == 0 => {
                let head = &h.blocks[block.0 as usize];
                let Some(i) = head.params.iter().position(|&x| x == v) else {
                    return false;
                };
                let [p, q] = head.preds.as_slice() else {
                    return false;
                };
                let edge = |pred: crate::hir::BlockId| {
                    let Jump {
                        target,
                        args,
                        is_backedge,
                    } = &h.blocks[pred.0 as usize].term
                    else {
                        return None;
                    };
                    if *target != block {
                        return None;
                    }
                    Some((*is_backedge, *args.get(i)?))
                };
                let (Some((false, seed)), Some((true, next))) = (edge(*p), edge(*q)) else {
                    return false;
                };
                number(h, seed, 0.0)
                    && matches!(h.inst(next).op, F64Bin { op: NumBinOp::Add, a, b }
                        if a == v && number(h, b, 1.0))
            }
            _ => false,
        }
    }
    matches!(h.inst(key).op, BoxF64(x) if whole(h, x, 3))
        && std::env::var_os("IBEX_JIT_NO_INDEX_PROOF").is_none()
}

impl X64Emitter<'_> {
    fn product_storage(
        &mut self,
        field: Array,
        args: &[ValId],
        write: bool,
        miss: Label,
        carry: Option<Carry>,
    ) {
        self.product_array_offset(field, args, miss, carry);
        self.numeric_storage_in_rdx(write, miss);
    }

    fn product_array_offset(
        &mut self,
        field: Array,
        args: &[ValId],
        miss: Label,
        carry: Option<Carry>,
    ) {
        if let Some(arg) = field.arg {
            self.load_gp(Rax, args[usize::from(arg)]);
        } else {
            X64Asm::new(&mut self.buf).mov_rm64(Rax, Rbp, OFF_TMP_OUT - 8);
        }
        let mut a = X64Asm::new(&mut self.buf);
        own_array(
            &mut a,
            field.shape,
            field.alternate,
            field.cap,
            field.slot,
            miss,
        );
        if let Some(c) = carry {
            // Recheck identity after argument evaluation. The slot holding
            // the destination array might now contain a different array.
            a.mov_ri64(Rax, VAL_PTAG_OBJECT);
            a.or_rr(Rax, Rdx);
            self.load_gp(R11, c.obj);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp_rr(Rax, R11);
            a.jcc(Cc::Ne, miss);
        }
    }

    // Leave the address in RSI and the old tagged word in R11. RDI
    // remains live across the destination lookup. Accept only an existing
    // nonnegative integer on each side so the final store needs no barrier.
    fn single_slot(&mut self, field: Array, args: &[ValId], index: u8, write: bool, miss: Label) {
        if std::env::var_os("IBEX_JIT_NO_DIRECT_SLOT").is_none() {
            self.product_array_offset(field, args, miss, None);
            self.load_fp(F_SCR0, args[usize::from(index)]);
            // These two array addresses need tagged storage. Preserve
            // the bit-exact argument check, including negative zero.
            self.indexed_storage(write, true, miss);
            let mut a = X64Asm::new(&mut self.buf);
            a.cvttsd2si_r64(Rdx, F_SCR0);
            a.cmp_rr(Rdx, Rax);
            a.jcc(Cc::Ae, miss);
            if !integer_index(self.hir, args[usize::from(index)]) {
                a.cvtsi2sd_r32(F_SCR1, Rdx);
                a.movq_gpr_xmm(R11, F_SCR1);
                a.movq_gpr_xmm(Rax, F_SCR0);
                a.cmp_rr(R11, Rax);
                a.jcc(Cc::Ne, miss);
            }
            a.lea_sib(Rsi, Rsi, Rdx, 4, SVA_OFF_DATA as i32);
            a.mov_rm32(R11, Rsi, 0);
            guard_nonnegative_smi(&mut a, R11, miss);
            return;
        }
        self.product_storage(field, args, write, miss, None);
        self.load_gp(Rdx, args[usize::from(index)]);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_ri(Rax, 1);
        a.jcc(Cc::E, miss);
        a.movq_xmm_gpr(F_SCR0, Rdx);
        a.cvttsd2si_r64(Rsi, F_SCR0);
        a.mov_rm32(R11, Rax, SVA_OFF_LEN as i32 - 1);
        a.cmp_rr(Rsi, R11);
        a.jcc(Cc::Ae, miss);
        a.cvtsi2sd_r32(F_SCR0, Rsi);
        a.movq_gpr_xmm(R11, F_SCR0);
        a.cmp_rr(R11, Rdx);
        a.jcc(Cc::Ne, miss);
        a.lea_sib(Rsi, Rax, Rsi, 4, SVA_OFF_DATA as i32 - 1);
        a.mov_rm32(R11, Rsi, 0);
        guard_nonnegative_smi(&mut a, R11, miss);
    }

    // The saved closure, module, entry, depth and stack guards have passed.
    // Preserve the saved call on every miss.
    pub(in crate::arch) fn emit_product_call(
        &mut self,
        p: ProductCall,
        args: &[ValId],
        miss: Label,
        hit: Label,
        carry: Option<Carry>,
    ) {
        if !p.single {
            self.emit_product_range(p, args, miss, hit, carry);
            return;
        }
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        // For one step, both reads precede the sole write.
        self.single_slot(p.src, args, p.i, false, miss);
        self.load_gp(Rax, args[usize::from(p.factor)]);
        let mut a = X64Asm::new(&mut self.buf);
        a.movq_xmm_gpr(F_SCR0, Rax);
        a.cvttsd2si_r64(Rdi, F_SCR0);
        a.mov_ri32(Rax, p.bound);
        a.cmp_rr(Rdi, Rax);
        a.jcc(Cc::A, miss);
        if p.masked {
            a.and32_ri(Rdi, (1 << p.bits) - 1);
        }
        a.sub_ri32(R11, SV_TAG_SMI as i32);
        a.imul64_rr(Rdi, R11);
        self.single_slot(p.dst, args, p.j, true, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.add_rr(Rdi, R11);
        a.mov_rr(Rax, Rdi);
        a.and32_ri(Rax, (1 << (p.bits + 3)) - 1);
        a.mov_mr32(Rsi, 0, Rax);
        a.sar_imm(Rdi, p.bits + 3);
        a.cvtsi2sd_r32(F_SCR0, Rdi);
        a.movsd_mr(Rbp, OFF_TMP_OUT, F_SCR0);
        a.mov_rm32(Rax, R_VM, fuel);
        a.sub_ri32(Rax, 2);
        a.mov_mr32(R_VM, fuel, Rax);
        a.xor32_rr(Rax, Rax);
        a.jmp(hit);
    }

    // Only the factor is subject to ToInt32. Check the original double
    // bits on all other parameters, leaving the integer in RDX.
    fn product_arg(&mut self, v: ValId, max: i32, miss: Label) {
        if matches!(self.hir.inst(v).op, BoxF64(n) if number(self.hir, n, 0.0)) {
            X64Asm::new(&mut self.buf).xor32_rr(Rdx, Rdx);
            return;
        }
        if integer_index(self.hir, v) {
            #[cfg(test)]
            super::super::EMITTED_INDEX_PROOF.set(true);
            self.load_fp(F_SCR0, v);
            let mut a = X64Asm::new(&mut self.buf);
            a.cvttsd2si_r64(Rdx, F_SCR0);
            a.cmp64_ri(Rdx, max);
            a.jcc(Cc::A, miss);
            return;
        }
        self.load_gp(Rax, v);
        let mut a = X64Asm::new(&mut self.buf);
        a.movq_xmm_gpr(F_SCR0, Rax);
        a.cvttsd2si_r64(Rdx, F_SCR0);
        a.cmp32_ri(Rdx, max);
        a.jcc(Cc::A, miss);
        a.cvtsi2sd_r32(F_SCR0, Rdx);
        a.movq_gpr_xmm(R11, F_SCR0);
        a.cmp_rr(R11, Rax);
        a.jcc(Cc::Ne, miss);
    }

    fn emit_product_range(
        &mut self,
        p: ProductCall,
        args: &[ValId],
        miss: Label,
        hit: Label,
        carry: Option<Carry>,
    ) {
        let arg = |i: u8| args[usize::from(i)];
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        self.product_storage(p.src, args, false, miss, None);
        X64Asm::new(&mut self.buf).movq_xmm_gpr(F_SCR1, Rax);
        self.product_storage(p.dst, args, true, miss, carry);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_ri(Rax, 1);
        a.jcc(Cc::E, miss);
        a.mov_rr(Rsi, Rax);

        self.product_arg(arg(p.count), LIMIT, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rr(Rdi, Rdx);
        a.test32_rr(Rdi, Rdi);
        a.jcc(Cc::E, miss);
        // Check room for the call and all backedges, leaving a spare tick.
        a.mov_rm32(Rax, R_VM, fuel);
        a.sub_ri32(Rax, 1);
        a.cmp32_rr(Rax, Rdi);
        a.jcc(Cc::Be, miss);
        self.product_arg(arg(p.j), i32::MAX - 1, miss);
        let mut a = X64Asm::new(&mut self.buf);
        a.lea_sib(R11, Rdx, Rdi, 1, 0);
        a.mov_rm32(Rax, Rsi, SVA_OFF_LEN as i32 - 1);
        a.cmp32_rr(R11, Rax);
        a.jcc(if carry.is_some() { Cc::Ae } else { Cc::A }, miss);
        if let Some(c) = carry {
            a.cvtsi2sd_r32(F_SCR0, R11);
            a.movq_gpr_xmm(R11, F_SCR0);
            self.load_gp(Rax, c.key);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp_rr(R11, Rax);
            a.jcc(Cc::Ne, miss);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.lea_sib(Rsi, Rsi, Rdx, 4, SVA_OFF_DATA as i32 - 1);
        self.product_arg(arg(p.i), i32::MAX - 1, miss);
        // The slow call has not materialized its arguments yet.
        X64Asm::new(&mut self.buf).mov_mr64(Rbp, OFF_TMP_OUT - 16, Rdx);
        self.product_arg(arg(p.carry), p.carry_max, miss);
        self.load_gp(Rax, arg(p.factor));
        let mut a = X64Asm::new(&mut self.buf);
        a.movq_xmm_gpr(F_SCR0, Rax);
        a.cvttsd2si_r64(Rax, F_SCR0);
        a.mov_ri32(R11, p.bound);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::A, miss);
        if p.masked {
            a.and32_ri(Rax, (1 << p.bits) - 1);
        }

        // All caller locations remain live on a miss. Borrow these five
        // registers only across the leaf loop, with no calls or safepoints.
        let regs = [Rbx, Rcx, R8, R9, R10];
        for r in regs {
            a.push(r);
        }
        a.movq_gpr_xmm(Rbx, F_SCR1);
        a.mov_rr(R8, Rdx);
        a.mov_rr(R9, Rax);
        a.mov_rm64(Rcx, Rbp, OFF_TMP_OUT - 16);
        let restore = a.buf.new_label();
        let undo = a.buf.new_label();
        product_steps(&mut a, p.bits, restore, undo);
        a.mov_rm32(Rax, R_VM, fuel);
        a.sub32_rr(Rax, Rcx);
        a.sub_ri32(Rax, 1);
        a.mov_mr32(R_VM, fuel, Rax);
        if carry.is_some() {
            a.mov_rr(Rdx, R8);
        } else {
            a.cvtsi2sd_r32(F_SCR0, R8);
            a.movsd_mr(Rbp, OFF_TMP_OUT, F_SCR0);
            a.xor32_rr(Rax, Rax);
        }
        a.add_ri32(Rsp, LIMIT * 4);
        for r in regs.into_iter().rev() {
            a.pop(r);
        }
        if let Some(c) = carry {
            self.commit_carry(c);
            let mut a = X64Asm::new(&mut self.buf);
            a.cvtsi2sd_r32(F_SCR0, Rdx);
            a.movsd_mr(Rbp, OFF_TMP_OUT, F_SCR0);
            a.xor32_rr(Rax, Rax);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.jmp(hit);
        a.buf.set_section(Section::Far);
        a.buf.bind(undo);
        rollback(&mut a);
        a.buf.bind(restore);
        for r in regs.into_iter().rev() {
            a.pop(r);
        }
        a.jmp(miss);
        a.buf.set_section(Section::Hot);
    }
}

// @ref LLP 0032.003#2.2 — keep the read before argument evaluation.
#[derive(Clone, Copy)]
pub(in crate::arch) struct Carry {
    obj: ValId,
    key: ValId,
    old: ValId,
    result: ValId,
    sum: ValId,
    put: crate::hir::InstId,
    done: Label,
    forward: Option<ForwardRead>,
}

#[derive(Clone, Copy)]
struct ForwardRead {
    index: ValId,
    param: ValId,
    boxed: ValId,
    label: Label,
}

impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — forward only from a committed write
    // through one plain edge. The second read stays on every other path.
    fn carry_read_edge(
        &mut self,
        obj: ValId,
        key: ValId,
        put: crate::hir::InstId,
    ) -> Option<ForwardRead> {
        if self.carry_read.is_some() || std::env::var_os("IBEX_JIT_NO_CARRY_READ").is_some() {
            return None;
        }
        let h = self.hir;
        let BoxF64(index) = h.inst(key).op else {
            return None;
        };
        let b = h.blocks.iter().find(|b| b.insts.last() == Some(&put))?;
        let Jump {
            target,
            args,
            is_backedge: false,
        } = &b.term
        else {
            return None;
        };
        let join = &h.blocks[target.0 as usize];
        let &[param] = join.params.as_slice() else {
            return None;
        };
        if target.0 <= b.id.0 || args.as_slice() != [index] {
            return None;
        }
        let mut code = live(h, join);
        let boxed = code.next()?;
        let read = code.next()?;
        if !matches!(boxed.op, BoxF64(x) if x == param)
            || !matches!(read.op, GetByVal { obj: o, key: k, .. } if o == obj && k == boxed.val)
        {
            return None;
        }
        let label = self.buf.new_label();
        self.carry_read = Some((read.val, label));
        Some(ForwardRead {
            index,
            param,
            boxed: boxed.val,
            label,
        })
    }

    pub(in crate::arch) fn try_carry(
        &mut self,
        call: &crate::hir::HirInst,
        tail: &[crate::hir::InstId],
    ) -> Result<Option<usize>, String> {
        if !self
            .lir
            .methods
            .iter()
            .any(|m| m.result == call.val && m.product.is_some_and(|p| !p.single))
        {
            return Ok(None);
        }
        let mut next = tail.iter().enumerate().filter_map(|(i, id)| {
            let ins = &self.hir.insts[id.0 as usize];
            (!ins.dead).then_some((i, ins))
        });
        let (Some((_, add)), Some((end, put))) = (next.next(), next.next()) else {
            return Ok(None);
        };
        let TaggedAdd { a: old, b, .. } = add.op else {
            return Ok(None);
        };
        let PutByVal { obj, key, val, .. } = put.op else {
            return Ok(None);
        };
        if b != call.val
            || val != add.val
            || !matches!(self.hir.inst(old).op, GetByVal {obj:o,key:k,..} if obj==o&&key==k)
            || [obj, key, old].iter().any(|v| {
                !matches!(
                    self.lir.val_loc[v.0 as usize],
                    Loc::RootSlot(_) | Loc::GpReg(_)
                )
            })
            || std::env::var_os("IBEX_JIT_NO_CARRY_STORE").is_some()
        {
            return Ok(None);
        }
        let done = self.buf.new_label();
        let carry = Carry {
            obj,
            key,
            old,
            result: call.val,
            sum: add.val,
            put: put.id,
            done,
            forward: self.carry_read_edge(obj, key, put.id),
        };
        self.emit_call(call, Some(carry));
        // A disabled or missed product, or an unrepresentable sum after a
        // successful one, still uses the original operations and exit maps.
        self.emit_inst(add)?;
        self.emit_inst(put)?;
        self.buf.bind(done);
        Ok(Some(end + 1))
    }

    // @ref LLP 0032.003#2.2 — the committed sum is already a double
    // in F_SCR0. Try the forward edge of a following limit test without
    // reboxing the index or loading the sum through a tagged register.
    fn carry_compare(&mut self, c: Carry) -> Option<()> {
        if std::env::var_os("IBEX_JIT_NO_CARRY_CMP").is_some() {
            return None;
        }
        let h = self.hir;
        let mut block = h.blocks.iter().find(|b| b.insts.contains(&c.put))?;
        let (left, first) = if c.forward.is_some() {
            let Jump { target, .. } = block.term else {
                return None;
            };
            block = &h.blocks[target.0 as usize];
            (live(h, block).nth(1)?.val, 2)
        } else {
            (c.sum, live(h, block).position(|x| x.id == c.put)? + 1)
        };
        let Branch {
            cond,
            else_bb,
            else_args,
            else_backedge: false,
            ..
        } = &block.term
        else {
            return None;
        };
        let bi = else_bb.0 as usize;
        if !else_args.is_empty() || *else_bb <= block.id || !h.blocks[bi].params.is_empty() {
            return None;
        }
        let mut tail = live(h, block).skip(first);
        let guard = tail.next()?;
        let load = tail.next()?;
        let num = tail.next()?;
        let compare = tail.next()?;
        let GuardObjShape { val, shape_id, min_inline_cap, .. } = guard.op else {
            return None;
        };
        let LoadObjSlotF64 { obj, slot, .. } = load.op else {
            return None;
        };
        if !matches!(h.inst(val).op, LoadGlobal)
            || h.overflow_caps.contains_key(&shape_id)
            || obj != guard.val
            || slot >= min_inline_cap
            || !matches!(num.op, GuardNum { val, .. } if val == left)
            || !matches!(compare.op, F64Cmp { op: CmpOp::Ge, a, b } if a == num.val && b == load.val)
            || compare.val != *cond
            || tail.next().is_some()
        {
            return None;
        }
        // Preserve the exact root writes even for dead temporaries.
        let needed = |v: ValId| {
            self.lir.block_live_in[bi].contains(&v)
                || matches!(self.lir.val_loc[v.0 as usize], Loc::RootSlot(_))
        };
        let skip = if c.forward.is_some() { 0 } else { first };
        if live(h, block).skip(skip).any(|i| needed(i.val))
            || c.forward.is_some_and(|read| needed(read.param))
            || !matches!(
                self.lir.val_loc[val.0 as usize],
                Loc::RootSlot(_) | Loc::GpReg(_)
            )
        {
            return None;
        }
        #[cfg(test)]
        super::super::EMITTED_CARRY_CMP.set(true);
        // A live boxed limit may exceed the small-integer range. Leave
        // small integers and unordered comparisons on the original path.
        let miss = self.buf.new_label();
        self.load_gp(Rax, val);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(Rdx, Rax);
        crate::arch::x86_64_slots::global::shape_guard(
            &mut a, shape_id, min_inline_cap, None, miss, miss,
        );
        let offset = OBJ_OFF_SLOTS as i32 + 4 * i32::from(slot);
        a.mov_rm32_sib(Rax, R_CAGE, Rdx, 1, offset);
        a.mov32_rr(R11, Rax);
        a.and32_ri(R11, SV_TAG_MASK);
        a.cmp32_ri(R11, SV_TAG_BOXED_DOUBLE as i32);
        a.jcc(Cc::Ne, miss);
        let value = BD_OFF_VAL as i32 - SV_TAG_BOXED_DOUBLE as i32;
        a.movsd_rm_sib(F_SCR1, R_CAGE, Rax, 1, value);
        a.ucomisd(F_SCR1, F_SCR0);
        a.jcc(Cc::A, self.bb_labels[bi]);
        a.buf.bind(miss);
        Some(())
    }

    // RSI still points at the first destination and RDI holds the count.
    // The entry checks proved that the next slot exists and is our target.
    // RDX preserves the exact carry until the last possible fallback.
    fn commit_carry(&mut self, c: Carry) {
        #[cfg(test)]
        super::super::EMITTED_CARRY.set(true);
        let fallback = self.buf.new_label();
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32_sib(R11, Rsi, Rdi, 4, 0);
        a.mov32_rr(Rax, R11);
        a.and32_ri(Rax, SV_TAG_MASK | 0x80000000);
        a.cmp32_ri(Rax, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, fallback);
        a.shr32_imm(R11, 3);
        a.cvtsi2sd_r32(F_SCR0, R11);
        a.movq_gpr_xmm(Rax, F_SCR0);
        match self.lir.val_loc[c.old.0 as usize] {
            Loc::RootSlot(slot) => a.cmp_rm64(Rax, crate::arch::x86_64::R_ROOTS, (slot as i32) * 8),
            Loc::GpReg(r) => a.cmp_rr(Rax, crate::arch::x86_64::ALLOC_GP[r as usize]),
            _ => unreachable!(),
        }
        a.jcc(Cc::Ne, fallback);
        // An argument getter can change this slot. Compare with the saved
        // read before using it. A 28-bit value plus a nonnegative 31-bit
        // carry fits unsigned 32 bits even when the sum requires a box.
        a.add_rr(R11, Rdx);
        a.cmp32_ri(R11, ibex_value::SMI_MAX);
        a.jcc(Cc::A, fallback);
        a.cvtsi2sd_r32(F_SCR0, R11);
        a.shl32_imm(R11, 3);
        a.or32_ri(R11, SV_TAG_SMI);
        a.mov_mr32_sib(Rsi, Rdi, 4, 0, R11);
        if self.lir.val_loc[c.result.0 as usize] != self.lir.val_loc[c.sum.0 as usize] {
            a.cvtsi2sd_r32(F_SCR1, Rdx);
            self.store_fp(c.result, F_SCR1);
        }
        self.store_fp(c.sum, F_SCR0);
        self.carry_compare(c);
        if let Some(read) = c.forward {
            #[cfg(test)]
            super::super::EMITTED_CARRY_READ.set(true);
            // The product verified this boxed key as a finite, exact
            // index. Publish the edge argument and box, then join the
            // normal indexed read with the committed sum in RAX.
            self.load_fp(F_SCR1, read.index);
            self.store_fp(read.param, F_SCR1);
            self.store_fp(read.boxed, F_SCR1);
            let mut a = X64Asm::new(&mut self.buf);
            a.movq_gpr_xmm(Rax, F_SCR0);
            a.jmp(read.label);
        } else {
            X64Asm::new(&mut self.buf).jmp(c.done);
        }
        self.buf.bind(fallback);
    }
}

impl X64Emitter<'_> {
    // @ref LLP 0032.003#2.2 — probe the numeric layouts already used
    // by the product. On any miss keep the ordinary indexed read.
    pub(in crate::arch) fn try_product_read(&mut self, obj: ValId, key: ValId, done: Label) {
        if !self
            .lir
            .methods
            .iter()
            .any(|m| m.product.is_some_and(|p| !p.single))
            || !matches!(self.hir.inst(key).op, BoxF64(_))
            || std::env::var_os("IBEX_JIT_NO_CARRY_STORE").is_some()
            || std::env::var_os("IBEX_JIT_NO_PRODUCT_READ").is_some()
        {
            return;
        }
        let miss = self.buf.new_label();
        self.load_gp(Rax, obj);
        let mut a = X64Asm::new(&mut self.buf);
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, miss);
        a.mov32_rr(Rdx, Rax);
        if std::env::var_os("IBEX_JIT_NO_DIRECT_SLOT").is_none() {
            self.load_fp(F_SCR0, key);
            let mut a = X64Asm::new(&mut self.buf);
            a.cvttsd2si_r64(Rdi, F_SCR0);
            self.indexed_storage(false, false, miss);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp_rr(Rdi, Rax);
            a.jcc(Cc::Ae, miss);
            if !integer_index(self.hir, key) {
                a.cvtsi2sd_r32(F_SCR1, Rdi);
                // The unsigned bounds check already rejected negative indices,
                // infinities, and the i64::MIN conversion sentinel for NaN.
                // Compare numerically so both zero encodings read index zero.
                a.ucomisd(F_SCR0, F_SCR1);
                a.jcc(Cc::Ne, miss);
            }
            let double = a.buf.new_label();
            a.test32_rr(R11, R11);
            a.jcc(Cc::E, double);
            a.mov_rm32_sib(Rax, Rsi, Rdi, 4, SVA_OFF_DATA as i32);
            guard_nonnegative_smi(&mut a, Rax, miss);
            a.shr32_imm(Rax, 3);
            a.cvtsi2sd_r32(F_SCR0, Rax);
            a.movq_gpr_xmm(Rax, F_SCR0);
            a.jmp(done);
            a.buf.bind(double);
            a.mov_rm64_sib(Rax, Rsi, Rdi, 8, DA_OFF_DATA as i32);
            a.jmp(done);
            a.buf.bind(miss);
            return;
        }
        self.guard_exact_i32(key, Rdi, miss);
        self.numeric_storage_in_rdx(false, miss);
        let mut a = X64Asm::new(&mut self.buf);
        let tagged = a.buf.new_label();
        a.test32_ri(Rax, 1);
        a.jcc(Cc::Ne, tagged);
        a.mov_rm32(R11, Rax, DA_OFF_LEN as i32);
        a.cmp_rr(Rdi, R11);
        a.jcc(Cc::Ae, miss);
        a.mov_rm64_sib(Rax, Rax, Rdi, 8, DA_OFF_DATA as i32);
        a.jmp(done);
        a.buf.bind(tagged);
        a.mov_rm32(R11, Rax, SVA_OFF_LEN as i32 - 1);
        a.cmp_rr(Rdi, R11);
        a.jcc(Cc::Ae, miss);
        a.mov_rm32_sib(Rax, Rax, Rdi, 4, SVA_OFF_DATA as i32 - 1);
        guard_nonnegative_smi(&mut a, Rax, miss);
        a.shr32_imm(Rax, 3);
        a.cvtsi2sd_r32(F_SCR0, Rax);
        a.movq_gpr_xmm(Rax, F_SCR0);
        a.jmp(done);
        a.buf.bind(miss);
    }
}
