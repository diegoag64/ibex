//! Fast induction for read-only walks around a triangulated vertex.
//! @ref LLP 0032.003#2.2 — keep the original loop at every incomplete edge.
use super::Label;
use super::x86_64::{F_SCR0, F_SCR1, R_VM, X64Emitter};
use super::x86_64_enc::{Cc, Gpr::*, X64Asm};
use crate::abi::VM_OFF_FUEL_BUDGET_LEFT;
use crate::hir::{CmpOp, HirBlock, HirFunction, HirInst, HirOp::*, NumBinOp, Terminator, ValId};
use crate::lir::Loc;

pub(super) struct Ring {
    point: (ValId, ValId),
    triangles: (ValId, ValId),
    edges: (ValId, ValId),
    coordinates: (ValId, ValId),
    center: ValId,
    start: ValId,
    edge: ValId,
    best: ValId,
    min: ValId,
    result: ValId,
    pub(super) exit: usize,
}

pub(super) fn live<'a>(h: &'a HirFunction, b: &'a HirBlock) -> impl Iterator<Item = &'a HirInst> {
    b.insts
        .iter()
        .map(|id| &h.insts[id.0 as usize])
        .filter(|i| !i.dead)
}

pub(super) fn branch(h: &HirFunction, b: &HirBlock, cmp: &HirInst) -> Option<(usize, usize)> {
    let Terminator::Branch {
        cond,
        then_bb,
        then_args,
        else_bb,
        else_args,
        then_backedge: false,
        else_backedge: false,
    } = &b.term
    else {
        return None;
    };
    if *cond != cmp.val
        || !then_args.is_empty()
        || !else_args.is_empty()
        || !h.blocks[then_bb.0 as usize].params.is_empty()
        || !h.blocks[else_bb.0 as usize].params.is_empty()
    {
        return None;
    }
    Some((then_bb.0 as usize, else_bb.0 as usize))
}

pub(super) fn number(h: &HirFunction, v: ValId, x: f64) -> bool {
    matches!(h.inst(v).op, ConstF64(n) if n == x.to_bits())
}

fn checked<'a>(
    it: &mut impl Iterator<Item = &'a HirInst>,
    idx: ValId,
    ty: u8,
) -> Option<((ValId, ValId), ValId)> {
    let GuardBounds { idx: i, len, .. } = it.next()?.op else {
        return None;
    };
    let read = it.next()?;
    let LoadTaElemFast {
        idx: j,
        data_ptr,
        kind,
    } = read.op
    else {
        return None;
    };
    (i == idx && j == idx && kind == ty).then_some(((data_ptr, len), read.val))
}

fn square<'a>(
    it: &mut impl Iterator<Item = &'a HirInst>,
    key: ValId,
) -> Option<((ValId, ValId), ValId, ValId)> {
    let g = it.next()?;
    if !matches!(g.op, GuardIndex { val, .. } if val == key) {
        return None;
    }
    let (storage, coord) = checked(it, g.val, 8)?;
    let diff = it.next()?;
    let F64Bin {
        op: NumBinOp::Sub,
        a,
        b,
    } = diff.op
    else {
        return None;
    };
    let sq = it.next()?;
    (b == coord && matches!(sq.op, F64Bin { op: NumBinOp::Mul, a, b } if a == diff.val && b == a))
        .then_some((storage, a, sq.val))
}

pub(super) fn forward<'a>(
    it: &mut impl Iterator<Item = &'a HirInst>,
    b: &HirBlock,
    vals: &[ValId],
) -> Option<usize> {
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &b.term
    else {
        return None;
    };
    (it.next().is_none() && vals == args).then_some(target.0 as usize)
}

fn step(h: &HirFunction, bi: usize, edge: ValId, n: f64) -> Option<usize> {
    let b = &h.blocks[bi];
    let mut it = live(h, b).peekable();
    if matches!(it.peek()?.op, ConstF64(_)) {
        it.next();
    }
    let add = it.next()?;
    if !matches!(add.op, F64Bin { op: NumBinOp::Add, a, b } if a == edge && number(h, b, n)) {
        return None;
    }
    forward(&mut it, b, &[add.val])
}

// Follow the SSA edges, including both diamonds. Every skipped instruction
// must belong to a checked read, the distance test or the half-edge update.
// Keep all other paths in place for the scalar loop.
pub(super) fn select(h: &HirFunction, bi: usize) -> Option<Ring> {
    let head = &h.blocks[bi];
    if bi == 0 || h.entry_bc_pc != 0 || head.preds.len() != 2 || head.params.len() < 3 {
        return None;
    }
    let mut it = live(h, head);
    let g = it.next()?;
    let GuardIndex { val: edge, .. } = g.op else {
        return None;
    };
    let (triangles, vertex) = checked(&mut it, g.val, 6)?;
    let twice = it.next()?;
    if !matches!(twice.op, F64Bin { op: NumBinOp::Mul, a, b } if a == vertex && number(h, b, 2.0)) {
        return None;
    }
    let (coordinates, x, xx) = square(&mut it, twice.val)?;
    let plus = it.next()?;
    if !matches!(plus.op, F64Bin { op: NumBinOp::Add, a, b } if a == twice.val && number(h, b, 1.0))
    {
        return None;
    }
    let (other, y, yy) = square(&mut it, plus.val)?;
    let total = it.next()?;
    let test = it.next()?;
    let F64Cmp {
        op: CmpOp::Lt,
        a,
        b: min,
    } = test.op
    else {
        return None;
    };
    let boxed = it.next()?;
    if coordinates != other
        || !matches!(total.op, F64Bin { op: NumBinOp::Add, a, b } if a == xx && b == yy)
        || a != total.val
        || !matches!(boxed.op, BoxF64(v) if v == vertex)
        || it.next().is_some()
    {
        return None;
    }
    // The true arm replaces both vertex and distance, the false arm neither.
    let (hit, miss) = branch(h, head, test)?;
    let join = forward(
        &mut live(h, &h.blocks[hit]),
        &h.blocks[hit],
        &[boxed.val, total.val],
    )?;
    let lose = &h.blocks[miss];
    let Terminator::Jump { ref args, .. } = lose.term else {
        return None;
    };
    let &best = args.first()?;
    if forward(&mut live(h, lose), lose, &[best, min])? != join {
        return None;
    }
    let j = &h.blocks[join];
    let &[result, distance] = j.params.as_slice() else {
        return None;
    };
    let mut it = live(h, j).peekable();
    if matches!(it.peek()?.op, ConstF64(_)) {
        it.next();
    }
    let rem = it.next()?;
    let neq = it.next()?;
    if !matches!(rem.op, F64Bin { op: NumBinOp::Mod, a, b } if a == edge && number(h, b, 3.0))
        || !matches!(neq.op, F64Cmp { op: CmpOp::Neq, a, b } if a == rem.val && number(h, b, 2.0))
        || it.next().is_some()
    {
        return None;
    }
    let (inc, wrap) = branch(h, j, neq)?;
    let next = step(h, inc, edge, 1.0)?;
    if next != step(h, wrap, edge, -2.0)? {
        return None;
    }
    let n = &h.blocks[next];
    let &[key] = n.params.as_slice() else {
        return None;
    };
    let mut it = live(h, n);
    let g = it.next()?;
    let (arr, value) = checked(&mut it, g.val, 6)?;
    let test = it.next()?;
    let F64Cmp {
        op: CmpOp::Eq,
        a,
        b: center,
    } = test.op
    else {
        return None;
    };
    if !matches!(g.op, GuardIndex { val, .. } if val == key)
        || arr != triangles
        || value != a
        || it.next().is_some()
    {
        return None;
    }
    let (check, _) = branch(h, n, test)?;
    let c = &h.blocks[check];
    let mut it = live(h, c);
    let (edges, opp) = checked(&mut it, g.val, 5)?;
    let test = it.next()?;
    if !matches!(test.op, F64Cmp { op: CmpOp::Neq, a, b } if a == opp && number(h, b, -1.0))
        || it.next().is_some()
    {
        return None;
    }
    let (latch, _) = branch(h, c, test)?;
    let l = &h.blocks[latch];
    let mut it = live(h, l);
    let test = it.next()?;
    let F64Cmp {
        op: CmpOp::Neq,
        a,
        b: start,
    } = test.op
    else {
        return None;
    };
    let Terminator::Branch {
        cond,
        then_bb,
        then_args,
        else_bb,
        else_args,
        then_backedge: true,
        else_backedge: false,
    } = &l.term
    else {
        return None;
    };
    let exit = else_bb.0 as usize;
    let last = &h.blocks[exit];
    if a != opp
        || it.next().is_some()
        || *cond != test.val
        || *then_bb != head.id
        || !else_args.is_empty()
        || !last.params.is_empty()
        || live(h, last).next().is_some()
        || !matches!(last.term, Terminator::Return(v) if v == result)
        || !matches!(
            h.inst(start).op,
            LoadTypedArrayElem { kind: 5, .. } | LoadTaElemFast { kind: 5, .. }
        )
    {
        return None;
    }
    // Aside from these three variables every loop argument is unchanged,
    // including the header parameters needed only for a budget pause.
    let pre = &h.blocks[head.preds.iter().find(|&&id| id != l.id)?.0 as usize];
    let Terminator::Jump {
        target,
        args,
        is_backedge: false,
    } = &pre.term
    else {
        return None;
    };
    if *target != head.id
        || args.len() != head.params.len()
        || args.len() != then_args.len()
        || !head.preds.contains(&l.id)
    {
        return None;
    }
    if edge == min || best == min || edge == best {
        return None;
    }
    for v in [edge, best, min] {
        if !head.params.contains(&v) {
            return None;
        }
    }
    for ((&p, &entry), &back) in head.params.iter().zip(args).zip(then_args) {
        if p == edge && entry != start {
            return None;
        }
        if back
            != if p == edge {
                opp
            } else if p == best {
                result
            } else if p == min {
                distance
            } else {
                entry
            }
        {
            return None;
        }
    }
    Some(Ring {
        point: (x, y),
        triangles,
        edges,
        coordinates,
        center,
        start,
        edge,
        best,
        min,
        result,
        exit,
    })
}

impl X64Emitter<'_> {
    pub(super) fn emit_ring(&mut self, bi: usize, k: Ring, exit: Label) {
        // Every input other than a loop variable must already be live at
        // the header. Temporaries use only reserved scratch registers.
        let gp = [
            k.triangles.0,
            k.triangles.1,
            k.edges.0,
            k.edges.1,
            k.coordinates.0,
            k.coordinates.1,
        ];
        let fp = [k.point.0, k.point.1, k.center, k.start];
        if gp
            .iter()
            .chain(&fp)
            .any(|x| !self.lir.block_live_in[bi].contains(x))
            || gp.into_iter().chain([k.best, k.result]).any(|v| {
                !matches!(
                    self.lir.val_loc[v.0 as usize],
                    Loc::GpReg(_) | Loc::IntStack(_) | Loc::RootSlot(_)
                )
            })
            || fp.into_iter().chain([k.edge, k.min]).any(|v| {
                !matches!(
                    self.lir.val_loc[v.0 as usize],
                    Loc::FpReg(_) | Loc::FpStack(_)
                )
            })
        {
            return;
        }
        let scalar = self.buf.new_label();
        let top = self.buf.new_label();
        let close = self.buf.new_label();
        // Keep the center as an integer while traversing the fan. A single
        // bound can cover both edge tables when the opposite table is large
        // enough and all in-bounds indices fit signed 32 bits.
        self.guard_exact_i32(k.center, Rdi, scalar);
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(Rdi, Rdi);
        a.jcc(Cc::L, scalar);
        self.load_gp(Rax, k.triangles.1);
        self.load_gp(Rdx, k.edges.1);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rax, Rdx);
        a.jcc(Cc::A, scalar);
        a.test32_rr(Rax, Rax);
        a.jcc(Cc::L, scalar);
        // Both incoming edges come from signed 32-bit array reads.
        self.load_fp(F_SCR0, k.edge);
        X64Asm::new(&mut self.buf).cvttsd2si_r64(Rsi, F_SCR0);
        self.buf.bind(top);
        // No writes or calls until all reads and this iteration's fuel are safe.
        self.load_gp(Rax, k.triangles.1);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rsi, Rax);
        a.jcc(Cc::Ae, scalar);
        self.load_gp(Rax, k.triangles.0);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32_sib(R11, Rax, Rsi, 4, 0);
        // i%3==2 iff i-2 is an in-range multiple of 3. Multiplication by
        // the modular inverse of 3 maps those multiples to 0..INT_MAX/3.
        a.lea(Rax, Rsi, -2);
        a.lea(Rsi, Rsi, 1);
        a.imul32_rri(Rdx, Rax, 0xaaaa_aaab);
        a.cmp32_ri(Rdx, i32::MAX / 3);
        a.cmov32(Cc::Be, Rsi, Rax);
        self.load_gp(Rax, k.triangles.1);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rsi, Rax);
        a.jcc(Cc::Ae, scalar);
        self.load_gp(Rax, k.triangles.0);
        self.load_gp(Rdx, k.edges.0);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_rm32_sib(Rax, Rax, Rsi, 4, 0);
        a.mov_rm32_sib(Rdx, Rdx, Rsi, 4, 0);
        a.cmp32_rr(Rax, Rdi);
        a.jcc(Cc::Ne, scalar);
        a.test32_rr(Rdx, Rdx);
        a.jcc(Cc::L, scalar);
        a.cmp32_ri(R11, i32::MAX / 2);
        a.jcc(Cc::A, scalar);
        a.lea_sib(Rax, R11, R11, 1, 1);
        self.load_gp(Rsi, k.coordinates.1);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rax, Rsi);
        a.jcc(Cc::Ae, scalar);
        self.load_gp(Rsi, k.coordinates.0);
        self.load_fp(F_SCR0, k.point.0);
        self.load_fp(F_SCR1, k.point.1);
        let mut a = X64Asm::new(&mut self.buf);
        a.lea_sib(Rsi, Rsi, Rax, 8, -8);
        a.subsd_rm(F_SCR0, Rsi, 0);
        a.subsd_rm(F_SCR1, Rsi, 8);
        a.mulsd(F_SCR0, F_SCR0);
        a.mulsd(F_SCR1, F_SCR1);
        a.addsd(F_SCR0, F_SCR1);
        // Refill in the scalar loop before committing this step. A closing
        // edge returns directly and never consumes a backedge tick.
        a.mov_rm32(Rax, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(Rax, 1);
        a.jcc(Cc::Be, scalar);
        self.load_fp(F_SCR1, k.min);
        let mut a = X64Asm::new(&mut self.buf);
        // A tie or unordered comparison retains both old values. MINSD
        // selects its source operand on ties, signed zeros and NaNs.
        a.ucomisd(F_SCR1, F_SCR0);
        a.minsd(F_SCR0, F_SCR1);
        self.store_fp(k.min, F_SCR0);
        self.load_gp(Rax, k.best);
        let mut a = X64Asm::new(&mut self.buf);
        a.cvtsi2sd_r32(F_SCR0, R11);
        a.movq_gpr_xmm(R11, F_SCR0);
        a.cmov64(Cc::A, Rax, R11);
        self.store_gp(k.best, Rax);
        self.load_fp(F_SCR1, k.start);
        let mut a = X64Asm::new(&mut self.buf);
        a.cvttsd2si_r64(Rax, F_SCR1);
        a.cmp32_rr(Rax, Rdx);
        a.jcc(Cc::E, close);
        a.mov_rr(Rsi, Rdx);
        a.cvtsi2sd_r32(F_SCR0, Rsi);
        self.store_fp(k.edge, F_SCR0);
        let mut a = X64Asm::new(&mut self.buf);
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.jmp(top);
        self.buf.bind(close);
        self.load_gp(Rax, k.best);
        self.store_gp(k.result, Rax);
        X64Asm::new(&mut self.buf).jmp(exit);
        self.buf.bind(scalar);
    }
}
#[cfg(all(test, unix, target_arch = "x86_64"))]
mod tests {
    use crate::snapshot::FeedbackSnapshot;
    use crate::{CompileConfig, compile_function_host_detailed, driver_jit::install_runtime_jit};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use std::{
        cell::Cell,
        rc::Rc,
        sync::{Arc, Mutex},
    };

    const SOURCE: &str = r#"
        function walk(t, e, p, begin, center, x, y) {
            let first = begin[center], edge = first, closest = center;
            if (first === -1) return -1;
            if (e[center] === -1) return -1;
            let dx = x - p[2 * center], dy = y - p[2 * center + 1], min = dx * dx + dy * dy;
            do {
                let v = t[edge];
                let sx = x - p[v * 2], xx = sx * sx;
                let sy = y - p[v * 2 + 1], d = xx + sy * sy;
                if (d < min) { closest = v; min = d; }
                edge = edge % 3 === 2 ? edge - 2 : edge + 1;
                if (t[edge] !== center) break;
                edge = e[edge];
                if (edge === -1) return closest;
            } while (edge !== first);
            return closest;
        }
        let t = new Uint32Array([1,0,9,9,2,0,0,9,3]);
        let e = new Int32Array([0,4,-1,-1,-1,8,0,-1,-1]);
        let p = new Float64Array([10,10,5,5,3,3,1,1]);
        let begin = new Int32Array([0]);
        for (let i = 0; i < 32; ++i) {
            if (walk(t, e, p, begin, 0, 1.5, 1.5) !== 3) throw 1;
        }
        print(walk(t, e, p, begin, 0, 4, 4));
    "#;

    fn run(tail: &str, step: u64, jit: bool) -> (String, Vec<u64>) {
        let code = ibex_compile::compile_source(
            &format!("{SOURCE}{tail};print(walk(t, e, p, begin, 0, 1.5, 1.5))"),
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
        let matched = Rc::new(Cell::new(false));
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
            // Inspect the same live feedback as the installed compiler.
            let mut hook = vm.jit_compile_hook.take().unwrap();
            let found = matched.clone();
            vm.jit_compile_hook = Some(Box::new(move |vm, module, id| {
                let entry = hook(vm, module, id)?;
                let feedback = FeedbackSnapshot::capture_live(vm, module, id);
                let view = vm.modules[module as usize].view();
                if let Ok((h, _, _)) =
                    compile_function_host_detailed(&view, id, &feedback, CompileConfig::default())
                    && (0..h.blocks.len()).any(|bi| super::select(&h, bi).is_some())
                {
                    found.set(true);
                }
                Some(entry)
            }));
        }
        let mut outcome = vm.run_module_stepped(code).unwrap();
        let mut pauses = vec![];
        while matches!(outcome, RunOutcome::OutOfFuel) {
            pauses.push(vm.fuel_spent());
            assert!(pauses.len() < 2000);
            outcome = vm.resume_with_fuel(step).unwrap();
        }
        let RunOutcome::Completed(_) = outcome else {
            panic!("incomplete walk")
        };
        if jit && step == u64::MAX {
            assert!(matched.get(), "expected an eligible walk");
        }
        pauses.push(vm.fuel_spent());
        (lines.lock().unwrap().clone(), pauses)
    }

    #[test]
    fn ring_walk_preserves_ties_fallback_state_and_every_fuel_pause() {
        for tail in [
            "",
            "p[4] = NaN",
            "p[0] = NaN",
            "e[5] = -1",
            "t[5] = 1",
            "t[4] = 0x80000000",
            "e[5] = 32767",
            "begin[0] = -2",
            "p = p.subarray(0, 7)",
            "e = e.subarray(0, 6)",
        ] {
            for step in [2, 5, 13, u64::MAX] {
                let expected = run(tail, step, false);
                assert!(
                    expected.0.starts_with('1'),
                    "the earlier tied vertex must win"
                );
                assert_eq!(run(tail, step, true), expected, "{tail} at {step}");
            }
        }
    }
}
