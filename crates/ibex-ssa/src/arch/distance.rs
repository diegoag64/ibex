//! Integer lowering of a byte-backed edit distance row.
//! @ref LLP 0032.003#2.2 — prove indices and typed storage before any writes.
use super::x86_64::{ALLOC_GP, F_SCR0, R_CAGE, R_VM, X64Emitter};
use super::x86_64_enc::{Cc, Gpr::*, X64Asm};
use crate::abi::*;
use crate::hir::{CmpOp, HirBlock, HirFunction, HirInst, HirOp::*, NumBinOp, Terminator, ValId};

pub(super) struct Row {
    pub(super) best: ValId,
    pub(super) index: ValId,
    pub(super) limit: ValId,
    pub(super) prev: ValId,
    pub(super) curr: ValId,
    pub(super) len: ValId,
    pub(super) data: ValId,
    pub(super) text: ValId,
    pub(super) key: ValId,
}

fn live<'a>(h: &'a HirFunction, b: &'a HirBlock) -> impl Iterator<Item = &'a HirInst> {
    b.insts
        .iter()
        .map(|x| &h.insts[x.0 as usize])
        .filter(|i| !i.dead)
}

fn branch(block: &HirBlock, cmp: &HirInst) -> Option<(usize, usize)> {
    let Terminator::Branch {
        cond,
        then_bb,
        else_bb,
        then_args,
        else_args,
        then_backedge: false,
        else_backedge: false,
    } = &block.term
    else {
        return None;
    };
    if *cond != cmp.val || !then_args.is_empty() || !else_args.is_empty() {
        return None;
    }
    Some((then_bb.0 as usize, else_bb.0 as usize))
}

fn read<'a>(
    it: &mut impl Iterator<Item = &'a HirInst>,
    index: ValId,
) -> Option<(ValId, ValId, ValId)> {
    let guard = it.next()?;
    let GuardBounds { idx, len, .. } = it.next()?.op else {
        return None;
    };
    let load = it.next()?;
    let LoadTaElemFast {
        idx: source,
        data_ptr,
        kind: 0,
    } = load.op
    else {
        return None;
    };
    if !matches!(guard.op, GuardIndex { val, .. } if val == index)
        || idx != guard.val
        || source != idx
    {
        return None;
    }
    Some((data_ptr, len, load.val))
}

fn add(inst: &HirInst, rhs: ValId) -> Option<ValId> {
    match inst.op {
        F64Bin {
            op: NumBinOp::Add,
            a,
            b,
        } if b == rhs => Some(a),
        _ => None,
    }
}

// Both arms forward a single number to the same increment and fuel check.
// No effects or other live loop-carried values can be bypassed.
fn reduction(
    h: &HirFunction,
    head: &HirBlock,
    arms: (usize, usize),
    cell: ValId,
    one: ValId,
) -> Option<()> {
    let exit = |i: usize, val| {
        let block = &h.blocks[i];
        let Terminator::Jump {
            target,
            args,
            is_backedge: false,
        } = &block.term
        else {
            return None;
        };
        if !block.params.is_empty() || live(h, block).next().is_some() || args.as_slice() != [val] {
            return None;
        }
        Some(target.0 as usize)
    };
    let &[best, index] = head.params.as_slice() else {
        return None;
    };
    let join = exit(arms.0, cell)?;
    if join != exit(arms.1, best)? {
        return None;
    }
    let j = &h.blocks[join];
    let &[running] = j.params.as_slice() else {
        return None;
    };
    let mut it = live(h, j);
    let advance = it.next()?;
    let poll = it.next()?;
    if it.next().is_some()
        || add(advance, one)? != index
        || !matches!(poll.op, FuelCheck { target_pc, .. } if target_pc == head.bc_pc)
        || !matches!(&j.term, Terminator::Jump { target, args, is_backedge: true }
            if *target == head.id && args.as_slice() == [running, advance.val])
    {
        return None;
    }
    Some(())
}

pub(super) fn select(h: &HirFunction, bi: usize) -> Option<Row> {
    let head = &h.blocks[bi];
    let &[best, index] = head.params.as_slice() else {
        return None;
    };
    let mut start = live(h, head);
    let cmp = start.next()?;
    let F64Cmp {
        op: CmpOp::Lt,
        a,
        b: limit,
    } = cmp.op
    else {
        return None;
    };
    if start.next().is_some() || a != index {
        return None;
    }
    let (body, _) = branch(head, cmp)?;
    let b = &h.blocks[body];
    if !b.params.is_empty() {
        return None;
    }
    let mut it = live(h, b);
    // Compare one invariant character with text[index].
    let g = it.next()?;
    if !matches!(g.op, GuardIndex { val, .. } if val == index) {
        return None;
    }
    let GuardBounds {
        idx, len: text_len, ..
    } = it.next()?.op
    else {
        return None;
    };
    let code = it.next()?;
    let InlineStrCharCode {
        str_val: text,
        idx: ci,
    } = code.op
    else {
        return None;
    };
    let character = it.next()?;
    let mismatch = it.next()?;
    let TaggedStrictNeq {
        a: key,
        b: char_val,
    } = mismatch.op
    else {
        return None;
    };
    if idx != g.val
        || ci != idx
        || !matches!(h.inst(text_len).op, InlineStrLen(t) if t == text)
        || !matches!(h.inst(text).op, GuardInlineAsciiStr { .. })
        || !matches!(character.op, AsciiCodeToStr { code: c, .. } if c == code.val)
        || char_val != character.val
    {
        return None;
    }

    // Each cost uses the same byte view. Loads precede the store even if
    // the two rows overlap. The original preheader guards Math.min.
    let top = it.next()?;
    let prev = add(top, index)?;
    let (data, len, diagonal) = read(&mut it, top.val)?;
    let LoadTaDataPtr { ta, .. } = h.inst(data).op else {
        return None;
    };
    if !matches!(h.inst(len).op, ArrOrTaLen(t) if t == ta)
        || !matches!(h.inst(ta).op, GuardTypedArray { kind: 0, .. })
    {
        return None;
    }
    let penalty = it.next()?;
    let sub = it.next()?;
    if !matches!(penalty.op, I32ToF64(d) if d == mismatch.val) || add(sub, penalty.val)? != diagonal
    {
        return None;
    }
    let right = it.next()?;
    let F64Bin {
        op: NumBinOp::Add,
        a,
        b: one,
    } = right.op
    else {
        return None;
    };
    if a != top.val || !matches!(h.inst(one).op, ConstF64(n) if n == 1f64.to_bits()) {
        return None;
    }
    let above = read(&mut it, right.val)?;
    let del = it.next()?;
    let bottom = it.next()?;
    let curr = add(bottom, index)?;
    let left = read(&mut it, bottom.val)?;
    let ins = it.next()?;
    let dst = it.next()?;
    let first = it.next()?;
    let cell = it.next()?;
    if above != (data, len, add(del, one)?)
        || left != (data, len, add(ins, one)?)
        || add(dst, one)? != bottom.val
        || !matches!(first.op, F64Min { a, b } if a == sub.val && b == del.val)
        || !matches!(cell.op, F64Min { a, b } if a == first.val && b == ins.val)
    {
        return None;
    }
    let position = it.next()?;
    let bounds = it.next()?;
    let store = it.next()?;
    let test = it.next()?;
    if !matches!(position.op, GuardIndex { val, .. } if val == dst.val)
        || !matches!(bounds.op, GuardBounds { idx, len: l, .. } if idx == position.val && l == len)
        || !matches!(store.op, StoreTaElemFast { data_ptr, idx, val, kind: 0, .. }
            if idx == position.val && val == cell.val && data_ptr == data)
        || !matches!(test.op, F64Cmp { op: CmpOp::Lt, a, b } if a == cell.val && b == best)
        || it.next().is_some()
    {
        return None;
    }
    reduction(h, head, branch(b, test)?, cell.val, one)?;

    // Locals defined by the body are unavailable at entry, and neither
    // loop parameter is an invariant.
    let inputs = [prev, curr, limit, key, text, data, len];
    if inputs.iter().any(|x| head.params.contains(x)) || live(h, b).any(|i| inputs.contains(&i.val))
    {
        return None;
    }
    Some(Row {
        index,
        limit,
        best,
        prev,
        curr,
        len,
        data,
        text,
        key,
    })
}

impl Row {
    pub(super) fn allocated(&self, lir: &crate::lir::LirFunction) -> bool {
        use crate::lir::Loc;
        // Loading these particular inputs must never rematerialize a value
        // through a stub or read one of the borrowed integer registers.
        [self.data, self.len, self.text, self.key].iter().all(|v| {
            matches!(
                lir.val_loc[v.0 as usize],
                Loc::GpReg(_) | Loc::RootSlot(_) | Loc::IntStack(_)
            )
        }) && [self.index, self.limit, self.prev, self.curr, self.best]
            .iter()
            .all(|v| matches!(lir.val_loc[v.0 as usize], Loc::FpReg(_) | Loc::FpStack(_)))
    }
}

#[cfg(test)]
thread_local! {
    pub(super) static EMITTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

impl X64Emitter<'_> {
    pub(super) fn emit_distance_row(&mut self, r: Row) {
        if !r.allocated(self.lir) {
            return;
        }
        #[cfg(test)]
        EMITTED.set(true);
        let pop = self.buf.new_label();
        let finish = self.buf.new_label();
        let loop_top = self.buf.new_label();
        // These are pre-existing values at the loop header. Only temporarily
        // borrow allocation registers. The kernel cannot call or collect.
        for reg in ALLOC_GP {
            X64Asm::new(&mut self.buf).push(reg);
        }
        for val in [r.data, r.len, r.text, r.key] {
            self.load_gp(Rax, val);
            X64Asm::new(&mut self.buf).push(Rax);
        }
        let mut a = X64Asm::new(&mut self.buf);
        for reg in [Rcx, R10, R8, Rbx] {
            a.pop(reg);
        }
        // Keep only flat single-byte strings in the integer recurrence.
        a.mov_rr(Rax, Rcx);
        a.mov_ri64(R11, VAL_PTAG_MASK);
        a.and_rr(Rax, R11);
        a.mov_ri64(R11, VAL_PTAG_STRING);
        a.cmp_rr(Rax, R11);
        a.jcc(Cc::Ne, pop);
        for reg in [Rcx, R10] {
            a.mov32_rr(reg, reg);
            a.add_rr(reg, R_CAGE);
            a.mov_rm32(Rax, reg, 0);
            a.and32_ri(Rax, 0xff | C_FLAG_TWO_BYTE);
            a.cmp32_ri(Rax, CELL_STRING_INLINE as i32);
            a.jcc(Cc::Ne, pop);
        }
        a.mov_rm32(Rax, Rcx, 4);
        a.cmp32_ri(Rax, 1);
        a.jcc(Cc::Ne, pop);
        a.movzx_rm8(Rcx, Rcx, STR_INLINE_OFF_DATA as i32);
        // Reject negative zero as well. A miss in the first iteration
        // must preserve even the sign of the running minimum and index.
        for (reg, val) in [
            (Rsi, r.index),
            (R11, r.limit),
            (Rdi, r.prev),
            (Rdx, r.curr),
            (R9, r.best),
        ] {
            self.guard_exact_i32(val, reg, pop);
            let mut a = X64Asm::new(&mut self.buf);
            a.movq_gpr_xmm(Rax, F_SCR0);
            a.test_rr(Rax, Rax);
            a.jcc(Cc::L, pop);
        }
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rsi, R11);
        a.jcc(Cc::Ae, pop);
        a.mov_rm32(Rax, R10, 4);
        a.cmp32_rr(R11, Rax);
        a.jcc(Cc::A, pop);
        // Endpoints are nonnegative i32s. The largest access in each row
        // is base + limit. Its widened sum must fit i32 and be in bounds.
        for reg in [Rdi, Rdx] {
            a.lea_sib(Rax, reg, R11, 1, 0);
            a.test32_rr(Rax, Rax);
            a.jcc(Cc::L, pop);
            a.cmp32_rr(Rax, R8);
            a.jcc(Cc::Ae, pop);
            a.add_rr(reg, Rbx);
        }
        // Each iteration is a taken backedge, including the last. Leave a
        // near-boundary slice to the normal loop, with its exact poll site.
        a.mov32_rr(Rax, R11);
        a.sub32_rr(Rax, Rsi);
        a.mov_rm32(R8, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_rr(R8, Rax);
        a.jcc(Cc::Be, pop);
        a.mov_rm64(R8, R_VM, VM_OFF_ASCII_CHARS as i32);
        a.buf.bind(loop_top);
        a.movzx_rm8_sib(Rax, R10, Rsi, 1, STR_INLINE_OFF_DATA as i32);
        a.cmp32_ri(Rax, 128);
        a.jcc(Cc::Ae, finish);
        a.mov_rm32_sib(Rbx, R8, Rax, 4, 0);
        a.test32_rr(Rbx, Rbx);
        a.jcc(Cc::E, finish);
        a.cmp32_rr(Rax, Rcx);
        a.setcc(Cc::Ne, Rax);
        a.movzx_rm8_sib(Rbx, Rdi, Rsi, 1, 0);
        a.add32_rr(Rax, Rbx);
        for (ptr, disp) in [(Rdi, 1), (Rdx, 0)] {
            a.movzx_rm8_sib(Rbx, ptr, Rsi, 1, disp);
            a.add_ri32(Rbx, 1);
            a.cmp32_rr(Rax, Rbx);
            a.cmov32(Cc::A, Rax, Rbx);
        }
        // Only the stored byte wraps. Compare the full result, including 256.
        a.mov_mr8_sib(Rdx, Rsi, 1, 1, Rax);
        a.cmp32_rr(R9, Rax);
        a.cmov32(Cc::A, R9, Rax);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.add_ri32(Rsi, 1);
        a.cmp32_rr(Rsi, R11);
        a.jcc(Cc::B, loop_top);
        a.buf.bind(finish);
        a.cvtsi2sd_r32(F_SCR0, R9);
        self.store_fp(r.best, F_SCR0);
        X64Asm::new(&mut self.buf).cvtsi2sd_r32(F_SCR0, Rsi);
        self.store_fp(r.index, F_SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.buf.bind(pop);
        for reg in ALLOC_GP.into_iter().rev() {
            a.pop(reg);
        }
    }
}

#[cfg(all(test, unix, any(target_arch = "x86_64", target_arch = "aarch64")))]
mod tests {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::sync::{Arc, Mutex};

    const SOURCE: &str = r#"
        function row(a, s, key, width, row, start, end) {
            let dst = width * row, src = dst - width;
            let best = a[dst];
            for (let i = Math.max(0, start); i < end; i++) {
                let mismatch = key !== s[i];
                let sub = a[src + i] + (+mismatch);
                let del = a[src + i + 1] + 1;
                let ins = a[dst + i] + 1;
                let v;
                a[dst + i + 1] = v = Math.min(sub, del, ins);
                if (v < best) best = v;
            }
            return best;
        }
        let a = new Uint8Array(24);
        for (let i = 0; i < a.length; i++) a[i] = i;
        for (let i = 0; i < 32; i++) {
            if (row(a, 'testing', 'e', 8, 1, 0, 7) !== 1 || a[15] !== 6) throw 1;
        }
        a.fill(255);
        if (row(a, 'x', 'y', 8, 1, 0, 1) !== 255 || a[9] !== 0) throw 2;
    "#;

    fn run(tail: &str, step: u64, jit: bool) -> (String, Vec<u64>) {
        let code = ibex_compile::compile_source(
            &format!("{SOURCE}{tail};print(a.join(','))"),
            &Default::default(),
        )
        .unwrap();
        let mut vm = Vm::new(VmConfig {
            lockdown: false,
            fuel_budget: step,
            ..Default::default()
        })
        .unwrap();
        let lines = Arc::new(Mutex::new(String::new()));
        let log = lines.clone();
        vm.print_sink = Some(Box::new(move |s| log.lock().unwrap().push_str(s)));
        super::EMITTED.set(false);
        if jit {
            vm.heap.gc_stress = true;
            vm.state.gc_stress = 1;
            install_runtime_jit(
                &mut vm,
                CompileConfig {
                    verify_always: true,
                    clobber_dead: true,
                    ..Default::default()
                },
                4,
            );
        }
        let mut outcome = vm.run_module_stepped(code).unwrap();
        let mut pauses = vec![];
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 2000);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        let RunOutcome::Completed(_) = outcome else {
            panic!("incomplete row")
        };
        if jit && step == u64::MAX && std::env::var_os("IBEX_JIT_NO_DISTANCE").is_none() {
            assert!(super::EMITTED.get(), "expected a compiled row");
        }
        pauses.push(vm.fuel_spent());
        (lines.lock().unwrap().clone(), pauses)
    }

    #[test]
    fn bounded_rows_match_the_scalar_loop_at_every_fuel_pause() {
        for tail in [
            "if (row(a, 'xxx', 'y', 8, 1, 0, 3) !== 1 || a[9] !== 0 || a[10] !== 1 || a[11] !== 2) throw 4",
            "a.fill(255); row(a, 'xxxé', 'y', 8, 1, 1, 4)",
            "a.fill(255); if (row(a, 'xxyé', 'q', 8, 1, 1, 4) !== 1 || a[10] !== 0 || a[11] !== 1 || a[12] !== 2) throw 5",
            "a.fill(255); if (row(a, 'xxx', 'q', 0, 1, 0, 3) !== 1 || a[1] !== 0 || a[2] !== 1 || a[3] !== 2) throw 6",
            "a.fill(255); row(a, 'éabc', 'a', 8, 2, 0, 4)",
            "a.fill(255); row(a, 'xyzy', 'y', 1, 2, 1, 4)",
            "a.fill(255); row(a, 'tttt', 'e', 0, 1, 0, 4)",
            "row(a, 'texétxt', 'x', 8, 1, 1, 7)",
            "row(a, 'testing', 'ee', 8, 1, 1, 5)",
            "row(a, 'testing', 'e', 8, 1, 1, 5.5)",
            "row(a, 'testing', 'e', 1, 1, 1, 7)",
            "row(a, 'testing', 'e', 8, 1, 7, 7)",
            "row(a, 'test', 'e', 8, 1, 0, 7)",
            "row(a, 'testing', 'e', 8, 1, 0.5, 6)",
            "row(a, 'testing', 'e', 11, 2, 0, 5)",
            "row(a, 'testing', 'e', -0, 1, 0, 5)",
            "row(a, 'testing', 'e', 4.5, 2, 0, 5)",
            "row(a, 'testing', 'e', 8, 1, 0, NaN)",
            "row(a, 'testing', 'e', 8, 1, 4294967296, 6)",
            "row(a, 'testing', 'e', 8, 1, Number.MIN_VALUE, 6)",
            "let calls = 0; Math.min = () => ++calls; row(a, 'xx', 'e', 8, 1, 0, 2); if (calls !== 2) throw 3",
        ] {
            for step in [3, 8, 13, u64::MAX] {
                let expected = run(tail, step, false);
                assert!(expected.0.contains(','), "must observe the final bytes");
                assert_eq!(run(tail, step, true), expected, "{tail} at {step}");
            }
        }
    }
}
