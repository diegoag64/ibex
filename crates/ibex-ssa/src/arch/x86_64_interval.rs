//! Read-only binary search over adjacent numeric interval endpoints.
//! @ref LLP 0032.003#2.2 — keep the original loop at each incomplete probe.
use super::Label;
use super::x86_64::{F_SCR0, F_SCR1, OFF_TMP_OUT, R_CAGE, R_VM, X64Emitter};
use super::x86_64_enc::{Cc, Gpr::*, X64Asm};
use super::x86_64_ring::{branch, forward, live, number};
use crate::abi::*;
use crate::hir::{
    CmpOp, HirBlock, HirFunction, HirInst, HirOp::*, IntBinOp, NumBinOp, Terminator, ValId,
};
use crate::lir::Loc;
use ibex_heap::ElementsKind;

pub(super) struct Search {
    lo: ValId,
    hi: ValId,
    array: ValId,
    key: ValId,
    result: ValId,
    pub(super) exit: usize,
}

fn probe<'a>(
    h: &HirFunction,
    block: &HirBlock,
    mut it: impl Iterator<Item = &'a HirInst>,
    idx: ValId,
    op: CmpOp,
) -> Option<(ValId, ValId, usize, usize)> {
    let index = it.next()?;
    let read = it.next()?;
    let (obj, bound) = match (&index.op, &read.op) {
        (
            BoxF64(i),
            GetByVal {
                obj,
                key,
                can_speculate: true,
                ..
            },
        ) if *i == idx && *key == index.val => {
            let check = it.next()?;
            if !matches!(check.op, GuardNum { val, .. } if val == read.val) {
                return None;
            }
            (*obj, check.val)
        }
        (GuardIndex { val, .. }, LoadPackedDoubleElem { arr, idx: i, .. })
            if *val == idx && *i == index.val =>
        {
            (*arr, read.val)
        }
        _ => return None,
    };
    let cmp = it.next()?;
    let F64Cmp { op: kind, a, b } = cmp.op else {
        return None;
    };
    if kind != op || b != bound || it.next().is_some() {
        return None;
    }
    let (yes, no) = branch(h, block, cmp)?;
    Some((obj, a, yes, no))
}

fn step<'a>(
    h: &HirFunction,
    it: &mut impl Iterator<Item = &'a HirInst>,
    mid: ValId,
    inc: f64,
) -> Option<ValId> {
    let mut add = it.next()?;
    if matches!(add.op, ConstF64(_)) {
        add = it.next()?;
    }
    matches!(add.op, F64Bin { op: NumBinOp::Add, a, b } if a == mid && number(h, b, inc))
        .then_some(add.val)
}

// Match the control flow from low < high through both comparisons.
// No sortedness assumption: exactly the same elements are read in order.
pub(super) fn select(h: &HirFunction, bi: usize) -> Option<Search> {
    let test = &h.blocks[bi];
    let [lo, hi] = *test.params.as_slice() else {
        return None;
    };
    if h.entry_bc_pc != 0 || bi == 0 {
        return None;
    }
    let Terminator::Branch {
        cond,
        then_bb,
        then_args,
        else_bb,
        else_args,
        then_backedge: true,
        else_backedge: false,
    } = &test.term
    else {
        return None;
    };
    let mut it = live(h, test);
    let lt = it.next()?;
    if *cond != lt.val
        || it.next().is_some()
        || !matches!(lt.op, F64Cmp { op: CmpOp::Lt, a, b } if a == lo && b == hi)
        || else_args != &[lo]
    {
        return None;
    }
    let exit = else_bb.0 as usize;
    let [result] = *h.blocks[exit].params.as_slice() else {
        return None;
    };
    let body = &h.blocks[then_bb.0 as usize];
    let param = |v| {
        body.params
            .iter()
            .position(|&p| p == v)
            .and_then(|i| then_args.get(i))
            .copied()
    };
    let mut it = live(h, body);
    let sub = it.next()?;
    let int = it.next()?;
    let shr = it.next()?;
    let dbl = it.next()?;
    let add = it.next()?;
    if !matches!(sub.op, F64Bin { op: NumBinOp::Sub, a, b }
        if param(a) == Some(hi) && param(b) == Some(lo))
        || !matches!(int.op, F64ToI32(v) if v == sub.val)
        || !matches!(shr.op, I32Bin { op: IntBinOp::Shr | IntBinOp::UShr, a, b }
            if a == int.val && matches!(h.inst(b).op, ConstI32(1)))
        || !matches!(dbl.op, I32ToF64(v) if v == shr.val)
        || !matches!(add.op, F64Bin { op: NumBinOp::Add, a, b }
            if param(a) == Some(lo) && b == dbl.val)
    {
        return None;
    }
    let mid = add.val;
    let (array, key, lower, next) = probe(h, body, it, mid, CmpOp::Lt)?;
    let lower = &h.blocks[lower];
    let mut it = live(h, lower);
    let down = step(h, &mut it, mid, -1.)?;
    let low = *body.params.get(then_args.iter().position(|&v| v == lo)?)?;
    let high = *body.params.get(then_args.iter().position(|&v| v == hi)?)?;
    if forward(&mut it, lower, &[low, down])? != bi {
        return None;
    }
    let jump = &h.blocks[next];
    let next = if live(h, jump).next().is_none() {
        let idx = forward(&mut live(h, jump), jump, &[])?;
        if !h.blocks[idx].params.is_empty() {
            return None;
        }
        idx
    } else {
        next
    };
    let next = &h.blocks[next];
    let mut it = live(h, next);
    let up = step(h, &mut it, mid, 1.)?;
    let (table, value, higher, found) = probe(h, next, it, up, CmpOp::Ge)?;
    let higher = &h.blocks[higher];
    let found = &h.blocks[found];
    if table != array
        || value != key
        || forward(&mut live(h, higher), higher, &[up, high])? != bi
        || forward(&mut live(h, found), found, &[mid])? != exit
    {
        return None;
    }
    Some(Search {
        lo,
        hi,
        array,
        key,
        result,
        exit,
    })
}

impl X64Emitter<'_> {
    pub(super) fn emit_interval(&mut self, bi: usize, q: Search, exit: Label) {
        // The entire replacement uses scratch registers. The only exit
        // move it may have to perform is the result block parameter.
        let inputs = &self.lir.block_live_in[bi];
        if !inputs.contains(&q.array)
            || !inputs.contains(&q.key)
            || self.lir.block_live_in[q.exit]
                .iter()
                .any(|v| !inputs.contains(v))
            || !matches!(
                self.lir.val_loc[q.array.0 as usize],
                Loc::GpReg(_) | Loc::IntStack(_) | Loc::RootSlot(_)
            )
            || [q.lo, q.hi, q.key, q.result].into_iter().any(|v| {
                !matches!(
                    self.lir.val_loc[v.0 as usize],
                    Loc::FpReg(_) | Loc::FpStack(_)
                )
            })
        {
            return;
        }
        let scalar = self.buf.new_label();
        let found = self.buf.new_label();
        // Keep -0 on the scalar path, since the low index can be returned
        // unchanged. The high index must be strictly larger.
        self.guard_exact_i32(q.lo, Rdi, scalar);
        let mut a = X64Asm::new(&mut self.buf);
        a.movq_gpr_xmm(Rax, F_SCR0);
        a.test_rr(Rax, Rax);
        a.jcc(Cc::L, scalar);
        self.guard_exact_i32(q.hi, Rsi, scalar);
        let mut a = X64Asm::new(&mut self.buf);
        a.cmp32_rr(Rdi, Rsi);
        a.jcc(Cc::Ge, scalar);
        self.load_gp(Rax, q.array);
        self.load_fp(F_SCR1, q.key);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri64(R11, VAL_PTAG_MASK);
        a.and_rr(R11, Rax);
        a.mov_ri64(Rdx, VAL_PTAG_OBJECT);
        a.cmp_rr(R11, Rdx);
        a.jcc(Cc::Ne, scalar);
        a.mov32_rr(Rax, Rax);
        a.mov_rm32_sib(R11, R_CAGE, Rax, 1, 0);
        a.mov32_rr(Rdx, R11);
        a.and32_ri(Rdx, 0xff | C_FLAG_ARRAY_HAS_INDEX_PROPS);
        a.cmp32_ri(Rdx, CELL_ARRAY as i32);
        a.jcc(Cc::Ne, scalar);
        a.mov_rm32_sib(Rdx, R_CAGE, Rax, 1, 4);
        a.cmp32_rr(Rsi, Rdx);
        a.jcc(Cc::Ae, scalar);
        a.mov_rm32_sib(Rdx, R_CAGE, Rax, 1, ARR_OFF_STORAGE as i32);
        a.test32_rr(Rdx, Rdx);
        a.jcc(Cc::E, scalar);
        a.add_rr(Rdx, R_CAGE);
        // Given low < high, both mid and mid + 1 are in [low, high].
        const _: () = assert!(SVA_OFF_LEN == DA_OFF_LEN);
        a.mov_rm32(Rax, Rdx, SVA_OFF_LEN as i32);
        a.cmp32_rr(Rsi, Rax);
        a.jcc(Cc::Ae, scalar);
        // Each taken backedge halves a range of at most 2^31 indices.
        // Count tentatively until the whole search succeeds. A hole or
        // nonnumeric probe then retries at the scalar header with the
        // original indices, live inputs and fuel intact.
        a.mov_rm32(Rax, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.cmp32_ri(Rax, 32);
        a.jcc(Cc::B, scalar);
        a.mov_mr32(Rbp, OFF_TMP_OUT, Rax);
        a.shr32_imm(R11, 16);
        a.cmp32_ri(R11, ElementsKind::HoleyValues as i32);
        a.jcc(Cc::A, scalar);
        let doubles = a.buf.new_label();
        a.test32_rr(R11, R11);
        a.jcc(Cc::E, doubles);
        for small in [true, false] {
            if !small {
                a.buf.bind(doubles);
            }
            probes(&mut a, small, found, scalar);
        }
        a.buf.bind(found);
        a.mov_rm32(Rax, Rbp, OFF_TMP_OUT);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Rax);
        a.cvtsi2sd_r32(F_SCR0, Rdi);
        self.store_fp(q.result, F_SCR0);
        X64Asm::new(&mut self.buf).jmp(exit);
        self.buf.bind(scalar);
    }
}
// Rdx is the checked backing store. Rax indexes a known in-bounds
// endpoint. A small-value hole or non-integer leaves before the comparison.
pub(super) fn endpoint(a: &mut X64Asm<'_>, small: bool, j: i32, scalar: Label) {
    if small {
        const _: () = assert!(SV_TAG_MASK == 7 && SV_TAG_SMI == 4);
        a.mov_rm32_sib(R11, Rdx, Rax, 4, SVA_OFF_DATA as i32 + j * 4);
        a.test32_ri(R11, 3);
        a.jcc(Cc::Ne, scalar);
        a.test32_ri(R11, 4);
        a.jcc(Cc::E, scalar);
        a.sar32_imm(R11, 3);
        a.cvtsi2sd_r32(F_SCR0, R11);
    } else {
        a.mov_rm64_sib(R11, Rdx, Rax, 8, DA_OFF_DATA as i32 + j * 8);
        a.movq_xmm_gpr(F_SCR0, R11);
    }
}

// Rdi..Rsi are ordered, nonnegative signed indices. Compare F_SCR1
// against the same adjacent entries in both tiers. The result is Rdi,
// with fuel tentative at OFF_TMP_OUT until the caller commits.
pub(super) fn probes(a: &mut X64Asm<'_>, small: bool, found: Label, scalar: Label) {
    let step = a.buf.new_label();
    let lower = a.buf.new_label();
    let higher = a.buf.new_label();
    a.buf.bind(step);
    a.dec_m32(Rbp, OFF_TMP_OUT);
    // The sum of two nonnegative signed indices fits u32.
    a.lea_sib(Rax, Rdi, Rsi, 1, 0);
    a.shr32_imm(Rax, 1);
    for j in 0..2 {
        endpoint(a, small, j, scalar);
        // Both comparisons reject unordered inputs (NaN).
        if j == 0 {
            a.ucomisd(F_SCR0, F_SCR1);
            a.jcc(Cc::A, lower);
        } else {
            a.ucomisd(F_SCR1, F_SCR0);
            a.jcc(Cc::Ae, higher);
        }
    }
    a.mov32_rr(Rdi, Rax);
    a.jmp(found);
    a.buf.bind(lower);
    a.lea(Rsi, Rax, -1);
    a.cmp32_rr(Rdi, Rsi);
    a.jcc(Cc::L, step);
    a.jmp(found);
    a.buf.bind(higher);
    a.lea(Rdi, Rax, 1);
    a.cmp32_rr(Rdi, Rsi);
    a.jcc(Cc::L, step);
    a.jmp(found);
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
        function band(key) {
            let a = getTable();
            let lo = 0;
            if (key >= a[a.length - 1]) lo = a.length - 1;
            else {
                let hi = a.length - 2, mid;
                while (lo < hi) {
                    mid = lo + ((hi - lo) >> 1);
                    if (key < a[mid]) hi = mid - 1;
                    else if (key >= a[mid + 1]) lo = mid + 1;
                    else { lo = mid; break; }
                }
            }
            return lo + 1;
        }
        function getTable() { return table; }
        let table = [0,2,4,6,8,10,12,14,16,18,20,22,24,26,28,30];
        for (let i = 0; i < 32; ++i) print(band(i + 0.5));
        print(band(NaN), band(-Infinity), band(18), band(18.5));
    "#;

    fn run(source: &str, step: u64, jit: bool) -> (String, Vec<u64>) {
        let code = ibex_compile::compile_source(source, &Default::default()).unwrap();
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
            panic!("incomplete search")
        };
        if jit && step == u64::MAX {
            assert!(matched.get(), "expected an eligible search");
        }
        pauses.push(vm.fuel_spent());
        (lines.lock().unwrap().clone(), pauses)
    }

    #[test]
    fn interval_search_replays_failed_probes_and_preserves_every_fuel_pause() {
        for tail in [
            // A guard can fail after several successful midpoint comparisons.
            "table[1] = '2'",
            "table[1] = NaN",
            "table[1] = 26",
            "delete table[1]",
            "delete table[1]; Object.defineProperty(Array.prototype, '1', {get() { print('get'); return 2; }})",
            "table[0] = '0'; table[0] = 0",
            "table.length = 1",
        ] {
            let source = format!("{SOURCE}{tail}; print(band(2), band(24), band(0))");
            for step in [2, 31, 32, 63, u64::MAX] {
                assert_eq!(
                    run(&source, step, true),
                    run(&source, step, false),
                    "{tail} at {step}"
                );
            }
        }
        let direct = SOURCE
            .replace("band(key)", "band(a, key)")
            .replace("let a = getTable();", "")
            .replace("print(band(i", "print(band(table, i")
            .replace(
                "band(NaN), band(-Infinity), band(18), band(18.5)",
                "band(table, NaN), band(table, -Infinity), band(table, 18), band(table, 18.5)",
            );
        assert_eq!(run(&direct, u64::MAX, true), run(&direct, u64::MAX, false));
    }
}
