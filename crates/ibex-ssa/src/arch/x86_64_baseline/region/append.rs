//! Inline a string accumulator called once per array element.
//! @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — commit only complete append iterations

use super::*;
use ibex_heap::{CellHeader, CellKind};

// Native spills below shared stub scratch. No collection is possible while
// these are in use. Every re-entry reloads the array, method and capture.
const ELEMENTS: i32 = -104;
const END: i32 = -112;
const CURSOR: i32 = -116;
const CELL: i32 = -120;
const METHOD: i32 = -128;

struct Append {
    capture: u8,
    result: u64,
}

// Recognize a single captured += with an optional null check and a
// constant return. Follow only the non-null path, guarded on string input.
fn accumulator(code: &[DecodedInst]) -> Option<Append> {
    let Op::GetUpval { dst: cell, idx } = code.first()?.op else {
        return None;
    };
    if cell == 0 {
        return None;
    }
    let mut body = &code[1..];
    if let [null, cmp, skip, rest @ ..] = body
        && let Op::LoadNull(n) = null.op
        && let Op::StrictNeq { dst, a: 0, b } = cmp.op
        && let Op::JFalse { cond, .. } = skip.op
        && b == n
        && cond == dst
        && ![n, dst].iter().any(|&r| r == cell || r == 0)
    {
        body = rest;
    } else if let [null, skip, rest @ ..] = body
        && let Op::LoadNull(n) = null.op
        && let Op::JStrictEq { a: 0, b, .. } = skip.op
        && n == b
        && n != 0
        && n != cell
    {
        body = rest;
    }
    let [load, add, store, tail @ ..] = body else {
        return None;
    };
    let Op::LoadCell {
        dst: lhs,
        cell: src,
    } = load.op
    else {
        return None;
    };
    let Op::Add { dst: sum, a, b: 0 } = add.op else {
        return None;
    };
    if src != cell
        || lhs == 0
        || lhs == cell
        || a != lhs
        || sum == cell
        || store.op != (Op::StoreCell { cell, val: sum })
    {
        return None;
    }
    let result = match tail {
        [ret] if ret.op == Op::RetUndef => VAL_ETAG_UNDEFINED,
        [lit, ret] => {
            let Op::Ret(r) = ret.op else { return None };
            match lit.op {
                Op::LoadTrue(d) if d == r => VAL_ETAG_TRUE,
                Op::LoadFalse(d) if d == r => VAL_ETAG_FALSE,
                Op::LoadUndef(d) if d == r => VAL_ETAG_UNDEFINED,
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(Append {
        capture: idx,
        result,
    })
}

fn method_id(vm: &Vm, module: u32, id: u32, recv: u8, ic: u8) -> Option<u32> {
    let pic = vm
        .modules
        .get(module as usize)?
        .ics_storage
        .get(id as usize)?
        .get(ic as usize)?;
    let IcHint::MonoOwnInline { shape_id, slot } = classify_live_pic(
        vm,
        pic,
        vm.shapes.proto_epoch & 0x00ff_ffff,
        vm.shapes.proto_mutation_epoch,
    )?
    else {
        return None;
    };
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if vm.active_module != module || u32::from(recv) >= fp.argc || u16::from(recv) >= fp.num_regs {
        return None;
    }
    let base = (fp.regs as usize).checked_sub(vm.roots.reg_stack.as_ptr() as usize)? / 8;
    let receiver = *vm.roots.reg_stack.get(base + usize::from(recv))?;
    let ptr = receiver.as_ptr().filter(|_| receiver.is_object())?;
    // SAFETY: this live argument is rooted throughout compilation on the mutator.
    let header = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<CellHeader>() };
    if header.kind() != Some(CellKind::Object) || header.extra != shape_id || slot >= header.aux() {
        return None;
    }
    let method = ibex_vm::object::read_own_slot(vm, ptr, u32::from(slot));
    Some(forward::closure(vm, module, method)?.header.extra)
}

pub(super) enum Step {
    Unit,
    Postfix(u8),
}

// @ref LLP 0032.009#15 — only the expanded increment writes scratch registers.
pub(super) fn unit_step(step: &[DecodedInst], index: u8) -> Option<Step> {
    Some(match step {
        [inc] if inc.op == (Op::IncDec { dst: index, old: index, delta: 1 }) => Step::Unit,
        [inc]
            if inc.op
                == (Op::AddI8N {
                    dst: index,
                    src: index,
                    imm: 1,
                }) =>
        {
            Step::Unit
        }
        [save, one, inc]
            if let Op::Mov { dst: base, src } = save.op
                && src == index
                && one.op
                    == (Op::LoadI8 {
                        dst: base.checked_add(1)?,
                        imm: 1,
                    })
                && inc.op
                    == (Op::CallBuiltin {
                        dst: index,
                        bid: BuiltinId::BigIntStep as u16,
                        base,
                        argc: 2,
                    }) =>
        {
            Step::Postfix(base)
        }
        _ => return None,
    })
}

impl Step {
    pub(super) fn temps(&self) -> Option<[u8; 2]> {
        match *self {
            Self::Postfix(base) => Some([base, base + 1]),
            Self::Unit => None,
        }
    }

    pub(super) fn save(&self, a: &mut X64Asm<'_>, index: u8) {
        if let Some([tmp, next]) = self.temps() {
            a.mov_rm64(SCR0, REGS, offset(index));
            a.mov_mr64(REGS, offset(tmp), SCR0);
            a.mov_ri64(SCR1, 1f64.to_bits());
            a.mov_mr64(REGS, offset(next), SCR1);
        }
    }
}

/// Register roles and interpreter continuation PCs for one call per element.
pub(super) struct MethodLoop {
    header: usize,
    array: u8,
    index: u8,
    len: u8,
    skip: i32,
    recv: u8,
    callee: u8,
    atom: u16,
    ic: u8,
    arg: u8,
    out: u8,
    step: Step,
    exit: usize,
    elem: usize,
    call: usize,
    back: usize,
}

/// A short wrapper around a single array-to-method loop can stay in its
/// frame. A failed method guard during selection leaves SSA eligible.
pub(crate) fn prefer_method_scan(code: &[DecodedInst]) -> bool {
    if code.len() > 24 {
        return false;
    }
    let [.., jump, ret] = code else { return false };
    let (Op::Jmp { target } | Op::Jmp32 { target }) = jump.op else {
        return false;
    };
    if target != 0
        && target < jump.pc
        && matches!(ret.op, Op::Ret(_) | Op::RetUndef)
        && let Ok(start) = code.binary_search_by_key(&target, |di| di.pc)
        && code[..start].iter().all(|d| d.op.jump_target().is_none())
    {
        return select(&code[start..code.len() - 1]).is_some();
    }
    false
}

pub(super) fn select(body: &[DecodedInst]) -> Option<MethodLoop> {
    if !(8..=11).contains(&body.len()) {
        return None;
    }
    let Op::GetLength {
        dst: len,
        obj: array,
    } = body.first()?.op
    else {
        return None;
    };
    let (skip, rest) = match &body[1..] {
        [adjust, rest @ ..]
            if adjust.op
                == (Op::AddI8N {
                    dst: len,
                    src: len,
                    imm: -1,
                }) =>
        {
            (1, rest)
        }
        rest => (0, rest),
    };
    let [test, exit, method, elem, call, step @ .., back] = rest else {
        return None;
    };
    let (Op::JLess {
        a: index,
        b,
        target,
    }
    | Op::JLessN {
        a: index,
        b,
        target,
    }) = test.op
    else {
        return None;
    };
    if b != len || target != method.pc || !matches!(exit.op, Op::Jmp { .. } | Op::Jmp32 { .. }) {
        return None;
    }
    let Op::GetById {
        dst: callee,
        obj: recv,
        atom,
        ic,
    } = method.op
    else {
        return None;
    };
    let Op::GetByVal { dst: arg, obj, key } = elem.op else {
        return None;
    };
    let Op::CallThis1 {
        dst: out,
        callee: f,
        this_r,
        a0,
    } = call.op
    else {
        return None;
    };
    if (obj, key, f, this_r, a0) != (array, index, callee, recv, arg) || arg == callee {
        return None;
    }
    let step = unit_step(step, index)?;
    let mut defs = RegSet::EMPTY;
    for di in &body[..body.len() - 2] {
        defs.union_with(op_use_def(di.op, 256).1);
    }
    if defs.contains(index)
        || defs.contains(recv)
        || defs.contains(array)
        || index == recv
        || index == array
        || recv == array
    {
        return None;
    }
    Some(MethodLoop {
        header: body[0].pc,
        array,
        index,
        len,
        skip,
        recv,
        callee,
        atom,
        ic,
        arg,
        out,
        step,
        exit: exit.pc,
        elem: elem.pc,
        call: call.pc,
        back: back.pc,
    })
}

// Only consider the loop containing the call that triggered compilation.
// Either a unit increment or a three-instruction postfix precedes the jump.
// The current call returns normally. Entry is on the next taken backedge.
pub(super) fn at_call(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    pc: usize,
    child: u32,
) -> Option<Region> {
    let site = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    for end in [site + 2, site + 4] {
        if let Op::Jmp { target } | Op::Jmp32 { target } = code.get(end)?.op
            && target > 0
            && target < pc
            && let Ok(start) = code.binary_search_by_key(&target, |d| d.pc)
            && let Some(scan) = select(&code[start..=end])
            && scan.call == pc
            && method_id(vm, module, id, scan.recv, scan.ic)? == child
        {
            return compile(vm, module, id, scan);
        }
    }
    None
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    scan: MethodLoop,
) -> Option<(u32, CompiledCode)> {
    let MethodLoop {
        header: pc,
        array,
        index,
        len,
        skip,
        recv,
        callee,
        atom,
        ic,
        arg,
        out,
        step,
        exit,
        elem,
        call,
        back,
    } = scan;
    if std::env::var_os("IBEX_JIT_NO_APPEND").is_some() {
        return None;
    }
    let child = method_id(vm, module, id, recv, ic)?;
    let (nregs, code) = verified_leaf(vm, module, child)?;
    let append = accumulator(&code)?;
    let mut baseline = Baseline::new(vm, module, vm.modules[module as usize].view());
    baseline.prologue(true, false);
    let mut a = X64Asm::new(&mut baseline.buf);
    let start = resume_at(&mut a, baseline.done, pc);
    let done = resume_at(&mut a, baseline.done, exit);
    let read = resume_at(&mut a, baseline.done, elem);
    let retry = resume_at(&mut a, baseline.done, call);
    let jump = resume_at(&mut a, baseline.done, back);
    guard_call_stack(&mut a, start, i32::from(nregs));
    guard_range(&mut a, index, array, start);
    storage(&mut a, array, LIMIT, BASES[0], start);
    a.mov_mr64(Gpr::Rbp, ELEMENTS, BASES[0]);
    a.mov_mr32(Gpr::Rbp, CURSOR, INDEX);
    a.cmp32_ri(LIMIT, skip);
    a.jcc(Cc::Be, start);
    if skip != 0 {
        a.sub_ri32(LIMIT, skip);
    }
    a.mov_mr32(Gpr::Rbp, END, LIMIT);

    // Data reads only. The only write in the method is to its captured
    // cell, so the array storage and the method remain invariant.
    a.mov_rm64(Gpr::Rdx, REGS, offset(recv));
    data_property(&mut a, id, atom, ic, false, start)?;
    guard_closure(&mut a, child, start);
    a.mov_mr64(Gpr::Rbp, METHOD, SCR0);
    a.mov32_rr(SCR0, SCR0);
    a.movzx_rm16_sib(SCR1, R_CAGE, SCR0, 1, 2);
    a.cmp32_ri(SCR1, i32::from(append.capture));
    a.jcc(Cc::Be, start);
    a.mov_rm32_sib(
        SCR0,
        R_CAGE,
        SCR0,
        1,
        (CL_OFF_UPVALS + usize::from(append.capture) * 4) as i32,
    );
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
    a.jcc(Cc::Ne, start);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    a.jcc(Cc::E, start);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_UPVAL_CELL as i32);
    a.jcc(Cc::Ne, start);
    a.mov_mr32(Gpr::Rbp, CELL, SCR0);

    let header = a.buf.new_label();
    a.buf.bind(header);
    a.mov_rm32(INDEX, Gpr::Rbp, CURSOR);
    a.mov_rm32(LIMIT, Gpr::Rbp, END);
    a.cvtsi2sd_r32(F_SCR0, LIMIT);
    a.movsd_mr(REGS, offset(len), F_SCR0);
    a.cmp32_rr(INDEX, LIMIT);
    a.jcc(Cc::Ae, done);
    a.mov_rm64(SCR0, Gpr::Rbp, METHOD);
    a.mov_mr64(REGS, offset(callee), SCR0);
    a.mov_rm64(SCR1, Gpr::Rbp, ELEMENTS);
    a.mov_rm32_sib(Gpr::Rcx, SCR1, INDEX, 4, 0);
    string(&mut a, Gpr::Rcx, read);
    a.mov_mr64(REGS, offset(arg), Gpr::Rcx);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, retry);
    a.mov_rm32(SCR0, Gpr::Rbp, CELL);
    a.mov_rm32_sib(Gpr::Rdx, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
    string(&mut a, Gpr::Rdx, retry);

    // @ref LLP 0007.015#23-zero-ffi-c-external-string-tail-append-tip-cache-abirs-dispatch_abih-dispatch_collc-string_opsrs-vmrs-realm_templaters — a successful append can advance the active buffer
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    let batch = std::env::var_os("IBEX_JIT_NO_BATCH_APPEND").is_none();
    let helper = if batch {
        a.sub32_rr(LIMIT, INDEX);
        a.mov_rm64(SCR1, Gpr::Rbp, ELEMENTS);
        a.lea_sib(Gpr::Rcx, SCR1, INDEX, 4, 0);
        JitHelperId::AppendStrings
    } else {
        JitHelperId::TryAddStrFast
    };
    a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR1, SCR1, helper as i32 * 8);
    a.call_r(SCR1);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, retry);
    if batch {
        // The helper committed n - 1 complete iterations. Publish the last
        // argument and cursor before committing the final call as usual.
        a.mov_rm32(INDEX, Gpr::Rbp, CURSOR);
        a.add32_rr(INDEX, SCR0);
        a.sub_ri32(INDEX, 1);
        a.mov_mr32(Gpr::Rbp, CURSOR, INDEX);
        a.mov_rm64(SCR1, Gpr::Rbp, ELEMENTS);
        a.mov_rm32_sib(SCR0, SCR1, INDEX, 4, 0);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.mov_ri64(SCR1, VAL_PTAG_STRING);
        a.or_rr(SCR0, SCR1);
        a.mov_mr64(REGS, offset(arg), SCR0);
    }

    // Success always yields a packable string. No further guard or exit
    // until the write barrier, call tick and all instruction results commit.
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm32(SCR2, Gpr::Rbp, CELL);
    call_vm_stub(&mut a, JitStubId::StoreCell, SCR1);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_STATUS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, baseline.epilogue);
    a.mov_ri64(SCR0, append.result);
    a.mov_mr64(REGS, offset(out), SCR0);
    a.mov_rm32(INDEX, Gpr::Rbp, CURSOR);
    if let Step::Postfix(base) = step {
        a.cvtsi2sd_r32(F_SCR0, INDEX);
        a.movsd_mr(REGS, offset(base), F_SCR0);
        a.mov_ri64(SCR0, 1f64.to_bits());
        a.mov_mr64(REGS, offset(base + 1), SCR0);
    }
    a.add_ri32(INDEX, 1);
    a.mov_mr32(Gpr::Rbp, CURSOR, INDEX);
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.movsd_mr(REGS, offset(index), F_SCR0);
    charge_backedge(&mut a, jump);
    a.jmp(header);
    Some((pc as u32, baseline.finish(id)?))
}

fn string(a: &mut X64Asm<'_>, value: Gpr, miss: Label) {
    a.mov32_rr(SCR1, value);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, miss);
    a.and32_ri(value, !SV_TAG_MASK);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(value, SCR1);
}

#[test]
fn hot_append_discovers_a_single_invocation_walk() {
    // The caller runs once, well below its own threshold. The fourth
    // method call must discover the second loop before a fuel refill.
    let enabled = std::env::var_os("IBEX_JIT_NO_APPEND_CALLER").is_none();
    super::tests::compare_refill(
        r#"
        function emit(dst, first, rest, start) {
            for (let j = 0; j < first.length; ++j) dst.add(first[j]);
            let i = start;
            for (; i < rest.length - 1; i++) dst.add(rest[i]);
            return i;
        }
        function writer() {
            let text = "";
            return {
                add(x) { if (x !== null) text += x; return true; },
                get() { return text; }
            };
        }
        const w = writer();
        const change = { toString() {
            print(w.get());
            w.add = x => print("new", x);
            return "!";
        }};
        const pieces = ["skip","b","c","d","e","f","g",change,"h","i","last"];
        print(emit(w, ["a"], pieces, 1), w.get());
        "#,
        enabled.then_some(false),
        4,
        0,
    );
}
