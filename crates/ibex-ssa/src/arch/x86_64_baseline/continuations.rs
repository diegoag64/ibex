//! Allocate linked await continuations together and inline terminal resumes.
//! @ref LLP 0032.002#2.4 — preserve the existing await helper and its exits.
use super::*;

struct Pair {
    first: u8,
    first_id: u16,
    second: u8,
    second_id: u16,
    captures: Vec<u8>,
    base: u8,
}

fn select(code: &[DecodedInst]) -> Option<Pair> {
    let [get, alloc, fill @ .., link, patch, call, ret] = code else {
        return None;
    };
    let Op::CallBuiltin {
        bid, base, argc: 3, ..
    } = call.op
    else {
        return None;
    };
    let Op::NewClosure {
        dst: first,
        fn_id: first_id,
        nuv,
    } = alloc.op
    else {
        return None;
    };
    let Op::NewClosure1 {
        dst: second,
        fn_id: second_id,
        uv,
    } = link.op
    else {
        return None;
    };
    if bid != BuiltinId::AwaitPromiseThen as u16
        || !matches!(ret.op, Op::RetUndef)
        || !matches!(get.op, Op::GetUpvals { count: 2, .. })
        || base.checked_add(1)? != first
        || base.checked_add(2)? != second
        || uv != first
        || nuv > 8
        || fill.len() + 1 != usize::from(nuv)
    {
        return None;
    }
    let mut slots = vec![None; usize::from(nuv)];
    for inst in fill.iter().chain([patch]) {
        let Op::SetClosureUpval { cl, idx, val } = inst.op else {
            return None;
        };
        // Do not move a read of the previous occupant of the second register.
        if cl != first
            || (val == second) != (inst.pc == patch.pc)
            || slots.get_mut(usize::from(idx))?.replace(val).is_some()
        {
            return None;
        }
    }
    Some(Pair {
        first,
        first_id,
        second,
        second_id,
        captures: slots.into_iter().collect::<Option<_>>()?,
        base,
    })
}

// These are nursery objects with no intervening safepoint. The same layout
// as NewClosure is used for both, with every capture initialized exactly once.
pub(super) fn init(a: &mut X64Asm<'_>, ptr: Gpr, id: u16, count: usize) {
    let head = u64::from(CELL_CLOSURE) | ((count as u64) << 16) | (u64::from(id) << 32);
    a.mov_ri64(SCR1, head);
    a.mov_mr64(ptr, 0, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_FUNCTION_PROTO as i32);
    a.mov_mr64(ptr, 8, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_CUR_MODULE_ID as i32);
    a.shl_imm(SCR1, 32);
    a.mov_mr64(ptr, 16, SCR1);
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if code.len() > 24 {
        return None;
    }
    // Only the completion path may bypass a handler. Its guards and
    // resolver cannot collect or throw.
    if meta.flags
        & (ibex_bc::FUNC_FLAG_CLASS_CTOR
            | ibex_bc::FUNC_FLAG_GENERATOR
            | ibex_bc::FUNC_FLAG_ASYNC
            | ibex_bc::FUNC_FLAG_NEEDS_ARGC)
        != 0
    {
        return None;
    }
    if meta.exc_count > 0 {
        return complete(vm, module, id, code);
    }
    if meta.code_len > 96 {
        return None;
    }
    let p = select(code)?;
    if std::env::var_os("IBEX_JIT_NO_CONTINUATION").is_some() {
        return None;
    }
    let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
    b.prologue(false, false);
    let Op::GetUpvals { dst, start, count } = code[0].op else {
        return None;
    };
    let miss = Baseline::exit_with_reason(&mut b.buf, code[1].pc, b.deopt, JIT_EXIT_REASON_COLD_OP);
    let slow = Baseline::exit_with_reason(
        &mut b.buf,
        code[code.len() - 2].pc,
        b.deopt,
        JIT_EXIT_REASON_COLD_OP,
    );
    b.exits = 2;
    let mut a = X64Asm::new(&mut b.buf);
    forward::load_upvals(&mut a, None, code, REGS, dst, start, count)?;
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    // For ordinary object captures, compression is just taking the low word.
    const _: () = assert!(SV_TAG_OBJECT == 0);
    a.mov_ri64(SCR2, VAL_PTAG_MASK);
    a.mov_ri64(SCR3, VAL_PTAG_OBJECT);
    for &r in &p.captures {
        if r == p.first || r == p.second {
            continue;
        }
        a.mov_rm64(SCR0, REGS, offset(r));
        a.and_rr(SCR0, SCR2);
        a.cmp_rr(SCR0, SCR3);
        a.jcc(Cc::Ne, miss);
    }
    let size = ibex_heap::closure_size(p.captures.len() as u16) as i32;
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, size + ibex_heap::closure_size(1) as i32);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(Gpr::R8, R_CAGE, SCR0, 1, 0);
    a.lea(Gpr::R9, Gpr::R8, size);
    a.lea(SCR2, SCR0, size);
    a.or_rr(SCR0, SCR3);
    a.or_rr(SCR2, SCR3);
    a.mov_mr64(REGS, offset(p.first), SCR0);
    a.mov_mr64(REGS, offset(p.second), SCR2);
    init(&mut a, Gpr::R8, p.first_id, p.captures.len());
    init(&mut a, Gpr::R9, p.second_id, 1);
    a.mov_mr32(Gpr::R9, CL_OFF_UPVALS as i32, SCR0);
    for (i, &r) in p.captures.iter().enumerate() {
        a.mov_rm32(SCR1, REGS, offset(r));
        a.mov_mr32(Gpr::R8, (CL_OFF_UPVALS + i * 4) as i32, SCR1);
    }
    // A miss before enqueuing can retry the builtin using the frame's
    // newly installed callbacks. Neither allocation may be repeated.
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.lea(Gpr::Rdx, REGS, offset(p.base));
    a.mov_ri32(Gpr::Rcx, 3);
    a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR1, SCR1, JitHelperId::TryAwait as i32 * 8);
    a.call_r(SCR1);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, slow);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    b.finish(id)
}

// Extract the verified success path of an await step. It calls a resumable
// driver with (value, 0), tests the result and forwards its value to resolve.
fn completion(code: &[DecodedInst]) -> Option<(u8, u8, u16, u16)> {
    let [get, mode, zero, run, test, load, branch, finish, ret, ..] = code else {
        return None;
    };
    let Op::GetUpvals { dst, start, count } = get.op else {
        return None;
    };
    let Op::Call2 {
        dst: record,
        callee: driver,
        a0: 0,
        a1: 1,
    } = run.op
    else {
        return None;
    };
    let Op::GetById {
        dst: done,
        obj: obj1,
        atom: done_key,
        ..
    } = test.op
    else {
        return None;
    };
    let Op::GetById {
        dst: value,
        obj: obj2,
        atom: value_key,
        ..
    } = load.op
    else {
        return None;
    };
    let Op::Call1 {
        callee: resolve,
        a0,
        ..
    } = finish.op
    else {
        return None;
    };
    if dst < 2
        || !matches!(mode.op, Op::JStrictEqI8 { a: 1, imm: 1, .. })
        || !matches!(zero.op, Op::LoadZero(1))
        || obj1 != record
        || obj2 != record
        || done == record
        || value == done
        || [record, done, value].contains(&resolve)
        || a0 != value
        || !matches!(branch.op, Op::JFalse { cond, .. } if cond == done)
        || !matches!(ret.op, Op::RetUndef)
    {
        return None;
    }
    let uv = |r: u8| {
        r.checked_sub(dst)
            .filter(|&v| v < count)
            .and_then(|v| start.checked_add(v))
    };
    Some((uv(driver)?, uv(resolve)?, done_key, value_key))
}

// The successful resume arm may only mark the captured state complete and
// return a fresh { value: argument, done: true } record, which cannot escape.
fn terminal(view: &ModuleView<'_>, meta: &FunctionMeta, done: u16, value: u16) -> Option<(u8, i8)> {
    use ibex_bc::format::LiteralConst;
    if meta.num_params != 2
        || meta.code_len > 256
        || meta.flags & (ibex_bc::FUNC_FLAG_CLASS_CTOR | ibex_bc::FUNC_FLAG_NEEDS_ARGC) != 0
    {
        return None;
    }
    let body = decode_all(view.function_code(meta)?).ok()?;
    let mut saved = [None; 256];
    let mut it = body.iter();
    let (state, cell) = loop {
        match it.next()?.op {
            Op::GetUpvals { dst, start, count } if dst >= 2 => {
                for j in 0..count {
                    saved[usize::from(dst.checked_add(j)?)] = Some(start.checked_add(j)?);
                }
            }
            Op::GetUpval { dst, idx } if dst >= 2 => saved[usize::from(dst)] = Some(idx),
            Op::LoadCell { dst, cell } if dst >= 2 && dst != cell => break (dst, cell),
            _ => return None,
        }
    };
    let Op::JStrictEqI8 { a, imm, target } = it.next()?.op else {
        return None;
    };
    let at = |pc| body.binary_search_by_key(&pc, |d| d.pc).ok();
    let Op::JFalse {
        cond: 1,
        target: pass,
    } = body[at(target)?].op
    else {
        return None;
    };
    if a != state || target <= it.as_slice().first()?.pc || pass <= target {
        return None;
    }
    let [end, write, alloc, put, ret, ..] = body.get(at(pass)?..)? else {
        return None;
    };
    let Op::LoadI8 { dst: neg, imm: -1 } = end.op else {
        return None;
    };
    let Op::NewObjectWithBuffer { dst: obj, tid } = alloc.op else {
        return None;
    };
    if neg == 0
        || neg == cell
        || obj == 0
        || !matches!(write.op, Op::StoreCell { cell: c, val } if c == cell && val == neg)
        || !matches!(put.op, Op::PutOwnBySlot { obj: o, slot: 0, val: 0 } if o == obj)
        || !matches!(ret.op, Op::Ret(r) if r == obj)
        || !matches!(view.obj_template(tid)?.as_slice(),
            [(v, LiteralConst::Undefined), (d, LiteralConst::Bool(true))]
            if *v == u32::from(value) && *d == u32::from(done))
    {
        return None;
    }
    Some((saved[usize::from(cell)]?, imm))
}

fn complete(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<CompiledCode> {
    use ibex_value::SmallValue;
    let (driver, resolve, done, value) = completion(code)?;
    if std::env::var_os("IBEX_JIT_NO_COMPLETE").is_some() {
        return None;
    }
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    if view.string_to_rust(u32::from(done))? != "done"
        || view.string_to_rust(u32::from(value))? != "value"
    {
        return None;
    }
    // Only previously verified functions can provide candidates. Bound
    // the decoding work even if many functions have been called.
    let mut choices = Vec::new();
    let mut slots = 0;
    for (i, _) in m
        .funcs
        .iter()
        .enumerate()
        .filter(|(_, f)| !f.code.is_null() && f.num_params == 2 && f.num_upvalues != 0)
        .take(64)
    {
        let meta = view.function_meta(i as u32)?;
        if let Some((cell, state)) = terminal(&view, &meta, done, value) {
            choices.push((i, cell, state));
            slots = slots.max(i32::from(meta.num_regs));
            if choices.len() == 8 {
                break;
            }
        }
    }
    if choices.is_empty() {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let miss = b.buf.new_label();
    let found = b.buf.new_label();
    let mut a = X64Asm::new(&mut b.buf);
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    // Finite grants can pause between the driver call and resolution.
    a.mov_rm64(SCR0, R_VM, VM_OFF_FUEL_REMAINING_U64 as i32);
    a.mov_ri64(SCR1, u64::MAX);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, miss);
    a.mov_rm64(SCR0, REGS, offset(1));
    a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    guard_call_stack(&mut a, miss, slots);
    const _: () = assert!(SV_TAG_OBJECT == 0);
    load_small_upval(&mut a, driver, None);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_CLOSURE as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, CL_OFF_MOD_ID as i32);
    a.cmp32_ri(SCR1, module as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
    for (i, uv, state) in choices {
        let next = a.buf.new_label();
        a.cmp32_ri(SCR1, i as i32);
        a.jcc(Cc::Ne, next);
        a.movzx_rm16_sib(SCR2, R_CAGE, SCR0, 1, 2);
        a.cmp32_ri(SCR2, i32::from(uv));
        a.jcc(Cc::Be, miss);
        a.mov_rm32_sib(
            SCR2,
            R_CAGE,
            SCR0,
            1,
            CL_OFF_UPVALS as i32 + 4 * i32::from(uv),
        );
        a.mov_ri32(SCR3, SmallValue::from_smi(i32::from(state))?.0 as i32);
        a.jmp(found);
        a.buf.bind(next);
    }
    a.jmp(miss);
    a.buf.bind(found);
    a.mov32_rr(SCR1, SCR2);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
    a.jcc(Cc::Ne, miss);
    a.and32_ri(SCR2, !SV_TAG_MASK);
    a.jcc(Cc::E, miss);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.cmp32_ri(SCR1, CELL_UPVAL_CELL as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 8);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, miss);
    // The existing resolver never runs JavaScript or collects. Preserve
    // the state-cell offset until it succeeds. A decline leaves the
    // driver suspended, so dispatch can retry the original call.
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);
    load_small_upval(&mut a, resolve, None);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, miss);
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, miss);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    guard_native_fn(&mut a, BuiltinId::PromiseResolveDirect as u32, miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, NF_OFF_BOUND_CAP as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, miss);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rr(Gpr::Rcx, REGS);
    a.mov_ri32(Gpr::R8, 1);
    a.lea(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm64(SCR1, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR1, SCR1, JitHelperId::TryResolve as i32 * 8);
    a.call_r(SCR1);
    a.cmp32_ri(SCR0, 2);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);
    a.mov_ri32(SCR1, SmallValue::from_smi(-1)?.0 as i32);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 8, SCR1);
    // One driver call tick. The direct native resolver costs no extra tick.
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    // A nonterminal resume takes the original frame and its handlers.
    a.buf.set_section(Section::Far);
    a.buf.bind(miss);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_FP);
    a.mov_rm64(Gpr::Rdx, R_VM, VM_OFF_FUNCS as i32);
    a.add_ri32(
        Gpr::Rdx,
        i32::try_from(id as usize * SIZE_FUNC_EXEC_META).ok()?,
    );
    a.mov_rr(Gpr::Rcx, OUT);
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::EnterInterpPrepared as i32 * 8);
    a.call_r(SCR0);
    a.jmp(b.epilogue);
    a.buf.set_section(Section::Hot);
    b.finish(id)
}

#[cfg(test)]
mod tests {
    use super::super::{Op, tests::run_probing};

    // The early return retains the driver whose completion the JIT inlines.
    // The other form goes straight to the queued reaction. Each bytecode
    // stream must agree with its own interpreter on every pause and debit.
    fn check_forwarders(src: &str, step: u64, stress: bool, check: fn(Op) -> bool) -> String {
        let run = |forward: &str, probe| {
            let program = format!("{forward}\n{src}");
            let expected = run_probing(&program, step, false, false, None);
            assert_eq!(run_probing(&program, step, true, stress, probe), expected);
            expected.0
        };
        let output = run(
            "async function forward(v) { if (v === undefined) return; return await v; }",
            Some(check),
        );
        assert_eq!(run("async function forward(v) { return await v; }", None), output);
        output
    }

    #[test]
    fn long_await_chain_keeps_fifo_and_fuel_across_batch_boundaries() {
        let src = r#"
            async function run() {
                let count = 0, order = '';
                for (let i = 0; i < 270; ++i) {
                    if (i === 31 || i === 127 || i === 128 || i === 255) {
                        queueMicrotask(() => { order += 'q'; });
                        Promise.resolve().then(() => { order += 'p'; });
                    }
                    const item = await forward({i});
                    if (item.i !== i) throw 'lost';
                    count += item.i;
                }
                print(count, order);
            }
            run();
        "#;
        for (step, stress) in [(113, false), (u64::MAX, false), (u64::MAX, true)] {
            let check = |op| matches!(op, Op::JStrictEqI8 { .. });
            let output = check_forwarders(src, step, stress, check);
            assert_eq!(output, "36315 qpqpqpqp");
        }
    }

    #[test]
    fn staged_handoff_alternates_queue_growth_and_single_awaits() {
        let src = r#"
            let order = '', count = 0;
            async function relay(value) { return forward(value); }
            async function run() {
                for (let i = 0; i < 48; ++i) {
                    const one = relay({i});
                    if (i === 6) queueMicrotask(() => { order += 'q'; });
                    one.then(v => { count += v.i; order += 't'; });
                    if (i === 16) await relay(0);
                }
                const value = { get then() { order += 'g'; throw 'x'; } };
                try { await relay(value); } catch (e) { order += e; }
                for (let i = 0; i < 15; ++i) count += (await relay({i})).i;
                print(count, order);
            }
            run();
        "#;
        for (step, stress) in [(31, false), (u64::MAX, false), (u64::MAX, true)] {
            let check = |op| matches!(op, Op::JStrictEqI8 { .. });
            let output = check_forwarders(src, step, stress, check);
            assert_eq!(output, format!("1233 q{}g{}x", "t".repeat(17), "t".repeat(31)));
        }
    }

    #[test]
    fn queued_await_steps_preserve_job_order_fuel_and_parent_frames() {
        let src = r#"
            async function run() {
                let seq = '';
                for (let i=0; i<24; ++i) {
                    const one = forward(i);
                    const two = forward(Promise.resolve(i+1));
                    if (i===6) {
                        queueMicrotask(() => { seq += "q"; });
                        Promise.resolve().then(() => { seq += "t"; });
                    }
                    const sum = (await one) + (await two);
                    seq += sum === i*2+1 ? 'x' : '!';
                    if (i===16) {
                        try { await forward(Promise.reject("r")); }
                        catch (e) { seq += e; }
                    }
                }
                print(seq);
            }
            run().then(() => print("ok"), e => print("err", e));
        "#;
        for (step, stress) in [(13, false), (u64::MAX, false), (u64::MAX, true)] {
            let check = |op| matches!(op, Op::JStrictEqI8 { .. });
            let output = check_forwarders(src, step, stress, check);
            assert_eq!(output, "xxxxxxqtxxxxxxxxxxxrxxxxxxxok");
        }
    }

    #[test]
    fn generator_request_during_promise_resolution_waits_for_the_active_step() {
        let src = r#"
            let log = '', second;
            async function* values() {
                try {
                    log += 'a'; yield 1;
                    log += 'b'; yield 2;
                    log += 'c'; yield 3;
                } finally { log += 'f'; }
            }
            const it = values();
            const first = it.next();
            Object.defineProperty(Object.prototype, 'then', { configurable: true, get() {
                if (this.done === false && this.value === 1) {
                    delete Object.prototype.then;
                    log += 'x';
                    second = it.next().then(x => { log += x.value; });
                    log += 'y';
                }
            }});
            first.then(x => { log += x.value; return second; })
                .then(() => it.next())
                .then(x => { log += x.value; return it.return(4); })
                .then(x => print(log + x.value));
        "#;
        for (step, stress) in [(7, false), (u64::MAX, false), (u64::MAX, true)] {
            let expected = run_probing(src, step, false, false, None);
            assert_eq!(expected.0, "axyb12c3f4");
            assert_eq!(run_probing(src, step, true, stress, None), expected);
        }
    }

    #[test]
    fn generator_jobs_handoff_keeps_fifo_roots_throw_and_fuel() {
        let src = r#"
            let log = '';
            async function* source(i) {
                try {
                    const p = await forward({ i });
                    yield p.i;
                    if (i === 6) throw 'x';
                    yield await forward(i + 1);
                } finally { log += 'f' + i; }
            }
            async function read(i) {
                try {
                    for await (const x of source(i)) {
                        log += 'v' + x;
                        queueMicrotask(() => { log += 'q' + x; });
                        if (i === 2) await Promise.resolve().then(() => { log += 't'; });
                    }
                } catch (e) { log += 'c' + e; }
            }
            let jobs = [];
            for (let i = 0; i < 12; ++i) jobs.push(read(i));
            Promise.all(jobs).then(() => print(log));
        "#;
        for (step, stress) in [(97, false), (u64::MAX, false), (u64::MAX, true)] {
            let check = |op| matches!(op, Op::JStrictEqI8 { .. });
            let output = check_forwarders(src, step, stress, check);
            assert!(output.contains("cx") && output.contains('t'));
            assert_eq!(output.matches('q').count(), 23);
        }
    }

    #[test]
    fn await_pairs_preserve_order_errors_and_fuel_pauses() {
        let src = r#"
            async function again(v) { let a = await v; return await (a + 1); }
            async function run() {
                let seq = '';
                for (let i = 0; i < 16; ++i) {
                    const value = { i };
                    const a = forward(value);
                    const b = forward(Promise.resolve(i));
                    a.then(v => { seq += v.i; });
                    if ((await a) !== value || await b !== i) throw 'lost';
                    if (await again(i) !== i + 1) throw 'resume';
                }
                print(seq);
                let calls = 0;
                let thenable = { get then() {
                    ++calls;
                    return (resolve) => resolve(42);
                } };
                print(await forward(thenable), calls);
                try { await forward(Promise.reject("bad")); }
                catch(e) { print(e); }
                print(await forward(-0.25));
                // Decline resolution after the driver has suspended.
                let n = 0;
                let tricky = { get then() {
                    if (++n === 2) throw "second";
                } };
                try { await forward(tricky); } catch (e) { print(e); }
            }
            run().then(() => print("ok"), e => print("err", e));
        "#;
        for (step, stress) in [(7, false), (31, false), (u64::MAX, false), (u64::MAX, true)] {
            let check = |op| matches!(op, Op::NewClosure1 { .. });
            let output = check_forwarders(src, step, stress, check);
            assert!(output.ends_with("secondok"), "{output:?}");
            if step == u64::MAX && !stress {
                let completion = |op| matches!(op, Op::JStrictEqI8 { .. });
                assert_eq!(check_forwarders(src, step, stress, completion), output);
            }
        }
    }
}
