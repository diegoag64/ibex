//! @ref LLP 0032.003#2.2 — compact initialized small integer array slots in order.
use super::*;

struct Shift {
    index: ValId,
    start: ValId,
    end: SlotRead,
    src: ValId,
    dst: ValId,
}

fn select(h: &HirFunction, l: &LirFunction, bi: usize) -> Option<Shift> {
    let header = &h.blocks[bi];
    let &[index] = header.params.as_slice() else {
        return None;
    };
    let root = |v: ValId| matches!(l.val_loc[v.0 as usize], Loc::RootSlot(_));
    if bi == 0
        || h.entry_bc_pc != 0
        || h.has_exc_handlers
        || !root(index)
        || h.val_ty(index).repr != Repr::Tagged
    {
        return None;
    }
    let mut it = live(h, header);
    let shape = it.next()?;
    let limit = it.next()?;
    let num = it.next()?;
    let cmp = it.next()?;
    let (body, _) = branch(h, header, cmp)?;
    if it.next().is_some()
        || !matches!(limit.op,LoadObjSlotF64{obj,..} if obj==shape.val)
        || !matches!(num.op,GuardNum{val,..} if val==index)
        || !matches!(cmp.op,F64Cmp{op:CmpOp::Lt,a,b} if a==num.val && b==limit.val)
    {
        return None;
    }
    let end = slot(h, limit.val)?;
    let body = &h.blocks[body];
    let Jump {
        target,
        args,
        is_backedge: true,
    } = &body.term
    else {
        return None;
    };
    if *target != header.id || body.preds != [header.id] {
        return None;
    }
    let mut it = live(h, body);
    let key = it.next()?;
    let get = it.next()?;
    let boxed = it.next()?;
    let put = it.next()?;
    let next = it.next()?;
    let tick = it.next()?;
    let back = it.next()?;
    let (i, start) = binary(h, key.val, NumBinOp::Sub)?;
    let GetByVal {
        obj: src, key: k, ..
    } = get.op
    else {
        return None;
    };
    let PutByVal {
        obj: dst,
        key: b,
        val,
        ..
    } = put.op
    else {
        return None;
    };
    if i != num.val
        || k != index
        || val != get.val
        || b != boxed.val
        || unbox(h, b)? != key.val
        || offset(h, next.val, 1.)? != i
        || unbox(h, back.val)? != next.val
        || args.as_slice() != [back.val]
        || !matches!(tick.op,FuelCheck{target_pc,..} if target_pc==header.bc_pc)
        || it.next().is_some()
        || !matches!(l.val_loc[start.0 as usize], Loc::FpReg(_) | Loc::FpStack(_))
        || !l.block_live_in[bi].contains(&start)
        || ![src, dst, end.owner]
            .into_iter()
            .all(|v| root(v) && l.block_live_in[bi].contains(&v))
        || live(h, body).any(|ins| root(ins.val) || l.block_live_in[bi].contains(&ins.val))
        || live(h, header).any(|ins| l.block_live_in[bi].contains(&ins.val))
    {
        return None;
    }
    Some(Shift {
        index,
        start,
        end,
        src,
        dst,
    })
}

impl X64Emitter<'_> {
    pub(in crate::arch) fn emit_shift_prefix(&mut self, bi: usize) {
        let Some(k) = select(self.hir, self.lir, bi) else {
            return;
        };
        if std::env::var_os("IBEX_JIT_NO_SHIFT_COPY").is_some() {
            return;
        }
        #[cfg(test)]
        crate::arch::x86_64_products::EMITTED_SHIFT_COPY.set(true);
        let miss = self.buf.new_label();
        let restore = self.buf.new_label();
        self.load_gp(Rax, k.index);
        self.load_gp(R11, k.start);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::Ne, miss);
        a.movq_xmm_gpr(F_SCR0, Rax);
        Self::check_exact_int(&mut a, miss, Some(ibex_value::SMI_MAX));
        a.mov32_rr(Rdi, Rax);
        self.matrix_field(&k.end, miss);
        let mut a = X64Asm::new(&mut self.buf);
        guard_nonnegative_smi(&mut a, Rax, miss);
        a.shr32_imm(Rax, 3);
        a.cmp32_rr(Rax, Rdi);
        a.jcc(Cc::Be, miss);
        a.push(Rcx);
        a.push(R8);
        a.mov32_rr(R8, Rax);
        a.sub32_rr(Rax, Rdi);
        a.cmp32_ri(Rax, 128);
        a.jcc(Cc::A, restore);
        let fuel = VM_OFF_FUEL_BUDGET_LEFT as i32;
        a.mov_rm32(Rdx, R_VM, fuel);
        a.cmp32_rr(Rdx, Rax);
        a.jcc(Cc::Be, restore);
        self.load_gp(Rax, k.src);
        self.load_gp(R11, k.dst);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::Ne, restore);
        crate::arch::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
        a.jcc(Cc::Ne, restore);
        a.mov32_rr(Rdx, Rax);
        self.indexed_storage(true, true, restore);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rax, R8);
        a.jcc(Cc::B, restore);
        // Either slot can be a hole. Resume at the original header
        // with only the completed writes, counter and backedges charged.
        a.xor32_rr(Rcx, Rcx);
        let copy = a.buf.new_label();
        let done = a.buf.new_label();
        a.buf.bind(copy);
        a.mov_rm32_sib(Rax, Rsi, Rdi, 4, SVA_OFF_DATA as i32);
        guard_nonnegative_smi(&mut a, Rax, done);
        a.mov_rm32_sib(R11, Rsi, Rcx, 4, SVA_OFF_DATA as i32);
        guard_nonnegative_smi(&mut a, R11, done);
        a.mov_mr32_sib(Rsi, Rcx, 4, SVA_OFF_DATA as i32, Rax);
        a.add_ri32(Rdi, 1);
        a.add_ri32(Rcx, 1);
        a.cmp32_rr(Rdi, R8);
        a.jcc(Cc::B, copy);
        a.buf.bind(done);
        a.mov_rm32(Rdx, R_VM, fuel);
        a.sub32_rr(Rdx, Rcx);
        a.mov_mr32(R_VM, fuel, Rdx);
        a.cvtsi2sd_r32(F_SCR0, Rdi);
        self.store_fp(k.index, F_SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.buf.bind(restore);
        a.pop(R8);
        a.pop(Rcx);
        a.buf.bind(miss);
    }
}
