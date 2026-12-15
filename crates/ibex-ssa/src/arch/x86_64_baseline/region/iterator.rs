//! Compile the non-array arm of a for-of loop up to its first effectful operation.
//! @ref LLP 0032.003#2.3 — a completed iterator step is never replayed
//! @ref LLP 0032.004#2.2 — share epoch, tombstone and iterator guards with dispatch

use super::*;

pub(super) struct Filter<'a> {
    header: &'a DecodedInst,
    step: &'a DecodedInst,
    back: usize,
    gate: u8,
    ops: Vec<DecodedInst>,
    lookup: bool,
}

// Follow taken forward branches only. An unexpected value resumes at
// that branch, with all earlier register writes already visible. Stop at
// the first unsupported operation. A call needs a separate read-only proof.
fn lookups(arm: &[DecodedInst], view: &ModuleView<'_>) -> Option<Vec<DecodedInst>> {
    let mut ops = Vec::new();
    let mut count = 0;
    let mut call = false;
    let mut i = 0usize;
    while i < arm.len() && ops.len() < 28 {
        let di = arm[i];
        let mut next = i + 1;
        match di.op {
            Op::Mov { .. }
            | Op::GetByVal { .. }
            | Op::LoadI8 { .. }
            | Op::LoadFalse(_)
            | Op::LoadUndef(_)
            | Op::GetById { .. } => {}
            Op::Call { argc, .. } if (1..=8).contains(&argc) && count >= 2 && !call => call = true,
            Op::Mul { .. } | Op::Add { .. } | Op::Div { .. } | Op::Sub { .. } if call => {}
            Op::CallProp1 { atom, .. } if lookup_id(view, atom).is_some() => count += 1,
            Op::JTrue { target, .. } | Op::JFalse { target, .. } if target > di.pc => {
                let Ok(k) = arm.binary_search_by_key(&target, |d| d.pc) else {
                    break;
                };
                next = k;
            }
            _ => break,
        }
        ops.push(di);
        i = next;
    }
    // A single lookup is unlikely to amortize another native entry.
    (count >= 2 && i < arm.len() && std::env::var_os("IBEX_JIT_NO_ITER_LOOKUP").is_none())
        .then_some(ops)
}

pub(super) fn lookup_id(view: &ModuleView<'_>, atom: u16) -> Option<BuiltinId> {
    match view.string_to_rust(u32::from(atom))?.as_str() {
        "has" => Some(BuiltinId::MapHas),
        "get" => Some(BuiltinId::MapGet),
        _ => None,
    }
}

// Only skip an unconditional forward jump over the dense-array arm.
pub(in super::super) fn after_step(tail: &[DecodedInst]) -> Option<&[DecodedInst]> {
    let first = tail.first()?;
    match first.op {
        Op::Jmp { target } | Op::Jmp32 { target } if target > first.pc => {
            Some(&tail[tail.binary_search_by_key(&target, |d| d.pc).ok()?..])
        }
        _ => Some(tail),
    }
}

// Prefer a filter that can skip directly to the backedge. Otherwise
// try a run of lookups that cannot call guest code on the guarded path.
pub(super) fn select<'a>(body: &'a [DecodedInst], view: &ModuleView<'_>) -> Option<Filter<'a>> {
    let header = body.first()?;
    // The original loop tests the array flag at entry. The split loop
    // starts directly at the slow step and retests it at the latch.
    let (arm, back, gate) = match header.op {
        Op::JFalse { cond, target } => {
            let start = body.binary_search_by_key(&target, |di| di.pc).ok()?;
            (&body[start..], body.last()?.pc, cond)
        }
        Op::LoadTrue(_) => {
            let [.., gate, jump] = body else { return None };
            let Op::JTrue { cond, .. } = gate.op else {
                return None;
            };
            if !matches!(jump.op, Op::Jmp {target} | Op::Jmp32 {target} if target == header.pc) {
                return None;
            }
            (body, gate.pc, cond)
        }
        _ => return None,
    };
    let [open, step, close, ..] = arm else {
        return None;
    };
    let (
        Op::LoadTrue(flag),
        Op::IterNext {
            target: exhausted, ..
        },
        Op::LoadFalse(end_flag),
    ) = (open.op, step.op, close.op)
    else {
        return None;
    };
    if flag != end_flag || exhausted <= step.pc {
        return None;
    }
    let tail = after_step(&arm[3..])?;
    let mut skips = false;
    let mut n = 0;
    for di in tail.iter().take(23) {
        match di.op {
            Op::LoadFalse(_)
            | Op::LoadTrue(_)
            | Op::LoadZero(_)
            | Op::LoadNull(_)
            | Op::LoadUndef(_)
            | Op::Mov { .. }
            | Op::GetByVal { .. }
            | Op::GetByIdx { .. } => {}
            Op::JStrictEq { target, .. } | Op::JStrictNeq { target, .. } if target > di.pc => {
                skips |= target == back;
            }
            _ => break,
        }
        n += 1;
    }
    let pair = matches!((step.op, tail.first()?.op),
        (Op::IterNext { dst, .. }, Op::IterOpen { src, .. }) if dst == src && dst != flag);
    let mut ops = vec![*close];
    if pair {
        ops.push(tail[0]);
    } else if skips {
        ops.extend_from_slice(&tail[..n]);
    } else {
        ops.extend(lookups(tail, view)?);
    }
    Some(Filter {
        header,
        gate,
        step,
        back,
        ops,
        lookup: !skips && !pair,
    })
}

pub(super) fn emit(
    baseline: Baseline<'_>,
    id: u32,
    f: Filter<'_>,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if matches!(f.ops.last()?.op, Op::IterOpen { .. })
        && std::env::var_os("IBEX_JIT_NO_PAIR_COLLECT").is_none()
        && code.iter().any(|d| {
            d.pc > f.header.pc && d.pc < f.back && matches!(d.op, Op::NewObjectWithBuffer { .. })
        })
    {
        let extended = Baseline::new(baseline.vm, baseline.module, baseline.view);
        if let Some(compiled) = emit_path(extended, id, &f, code, None, true) {
            if std::env::var_os("IBEX_JIT_TRACE").is_some() {
                eprintln!("[ibex-jit] pair collection fn#{id}@{}", f.header.pc);
            }
            return Some(compiled);
        }
    }
    // The callback can require feedback that is not available yet. Preserve
    // the original lookup region if the extended path cannot be emitted.
    if let Some((pc, target)) = f.ops.iter().find_map(|di| {
        let Op::Call { base, argc, .. } = di.op else {
            return None;
        };
        let prefix = &code[..code.binary_search_by_key(&di.pc, |d| d.pc).ok()?];
        Some((di.pc, numeric_target(&baseline, id, prefix, base, argc)?))
    }) {
        let extended = Baseline::new(baseline.vm, baseline.module, baseline.view);
        if let Some(compiled) = emit_path(extended, id, &f, code, Some(&target), false) {
            if std::env::var_os("IBEX_JIT_TRACE").is_some() {
                eprintln!(
                    "[ibex-jit] iterator callback fn#{id}@{pc} -> fn#{}",
                    target.id
                );
            }
            return Some(compiled);
        }
    }
    emit_path(baseline, id, &f, code, None, false)
}

fn emit_path(
    mut baseline: Baseline<'_>,
    id: u32,
    f: &Filter<'_>,
    code: &[DecodedInst],
    callback: Option<&Target>,
    collect: bool,
) -> Option<CompiledCode> {
    let split = matches!(f.header.op, Op::LoadTrue(_));
    let Op::IterNext {
        iter,
        next,
        dst,
        target,
    } = f.step.op
    else {
        return None;
    };
    let Op::LoadFalse(flag) = f.ops[0].op else {
        return None;
    };
    let pair = matches!(f.ops.last()?.op, Op::IterOpen { .. });
    baseline.prologue(!pair, pair);
    if let Some(t) = callback {
        // A numeric callback always has a full indexed frame. The log cache
        // belongs to the region and survives only until it returns to dispatch.
        if pair {
            return None;
        }
        leaf::init_log_cache(&mut X64Asm::new(&mut baseline.buf));
        // Once the callback returns, Map.set reuses its scratch for the
        // outgoing pointer and two arguments. Keep all three words below
        // the cached logarithm and the stack aligned for every call.
        let bytes = (i32::from(t.regs).max(3) * 8 + 15) & !15;
        X64Asm::new(&mut baseline.buf).sub_ri32(Gpr::Rsp, bytes);
    }
    if f.lookup {
        baseline.set_metadata(id)?;
    }
    let done = baseline.done;
    let mut a = X64Asm::new(&mut baseline.buf);
    let start = resume_at(&mut a, done, f.header.pc);
    let exhausted = resume_at(&mut a, done, target);
    let retry = resume_at(&mut a, done, f.step.pc);
    let back = a.buf.new_label();
    let head = a.buf.new_label();
    a.buf.bind(head);
    a.mov_rm64(SCR0, REGS, offset(f.gate));
    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, start);

    // Raw step cannot invoke JS or collect. It checks the captured next
    // method and iterator every time. On miss dispatch needs the "done"
    // marker set, so that a throwing next() does not close the iterator.
    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    a.mov_mr64(REGS, offset(flag), SCR0);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rm64(Gpr::Rdx, REGS, offset(iter));
    a.mov_rm64(Gpr::Rcx, REGS, offset(next));
    a.lea(Gpr::R8, REGS, offset(dst));
    a.mov_rm64(SCR0, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(SCR0, SCR0, JitHelperId::TryIterNextRaw as i32 * 8);
    a.call_r(SCR0);
    a.cmp32_ri(SCR0, 2);
    a.jcc(Cc::E, exhausted);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Ne, retry);
    let mut fallthrough = 0;
    let mut after_callback = false;
    for di in &f.ops {
        fallthrough = di.pc + di.len;
        let dst = match di.op {
            Op::IterOpen { .. } => {
                let miss = resume_at(&mut a, done, di.pc);
                fallthrough =
                    pair::emit(&mut a, baseline.vm, baseline.module, id, code, di.pc, miss)?;
                if collect {
                    let start = code.binary_search_by_key(&fallthrough, |d| d.pc).ok()?;
                    let end = code.binary_search_by_key(&f.back, |d| d.pc).ok()?;
                    collect::emit(
                        &mut a,
                        baseline.vm,
                        (baseline.module, id),
                        code.get(start..=end)?,
                        back,
                        done,
                    )?;
                }
                break;
            }
            Op::Call { base, dst, .. } => {
                let Some(t) = callback else {
                    fallthrough = di.pc;
                    break;
                };
                let miss = resume_at(&mut a, done, di.pc);
                baseline.numeric_callback(id, miss, base, dst, t)?;
                after_callback = true;
                a = X64Asm::new(&mut baseline.buf);
                continue;
            }
            Op::Mul { .. } | Op::Add { .. } | Op::Div { .. } | Op::Sub { .. } => {
                let miss = resume_at(&mut a, done, di.pc);
                leaf::numeric_value(&mut a, &baseline.view, di.op, REGS, miss)?
            }
            Op::JTrue { cond, target } | Op::JFalse { cond, target } => {
                let miss = resume_at(&mut a, done, di.pc);
                a.mov_rm64(SCR0, REGS, offset(cond));
                let ok = a.buf.new_label();
                // Admit only the common values with the expected truthiness.
                let tags = if matches!(di.op, Op::JTrue { .. }) {
                    &[VAL_ETAG_TRUE, 1.0f64.to_bits()][..]
                } else {
                    &[VAL_ETAG_UNDEFINED, VAL_ETAG_NULL, VAL_ETAG_FALSE][..]
                };
                for &tag in tags {
                    a.mov_ri64(SCR1, tag);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, ok);
                }
                a.jmp(miss);
                a.buf.bind(ok);
                fallthrough = target;
                continue;
            }
            Op::LoadI8 { dst, imm } => {
                a.mov_ri64(SCR0, f64::from(imm).to_bits());
                dst
            }
            Op::GetById { dst, obj, ic, atom }
            | Op::CallProp1 {
                dst, obj, ic, atom, ..
            } => {
                let miss = resume_at(&mut a, done, di.pc);
                a.mov_rm64(SCR0, REGS, offset(obj));
                // Feedback identifies a candidate slot only. The receiver,
                // holder and the actual native function are guarded afresh.
                let method = if let Op::CallProp1 { a0, .. } = di.op {
                    let bid = lookup_id(&baseline.view, atom)?;
                    Some((bid, a0))
                } else {
                    None
                };
                let slot = if let Some((bid, _)) = method {
                    forward::ObjectSlot::prototype(baseline.vm, baseline.module, id, ic, bid)
                } else {
                    forward::ObjectSlot::own(baseline.vm, baseline.module, id, ic)
                };
                if let Some(slot) = slot {
                    if method.is_none() && callback.is_some() {
                        slot.read_value(&mut a, miss);
                    } else {
                        map_scan::read_slot(&mut a, slot, method.is_some(), miss);
                    }
                } else {
                    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
                    a.mov_ri32(Gpr::Rdi, i32::from(atom));
                    call_vm_stub(&mut a, JitStubId::GetById, SCR1);
                    a.test32_rr(SCR1, SCR1);
                    a.jcc(Cc::E, miss);
                }
                if let Some((bid, a0)) = method {
                    if slot.is_some() && std::env::var_os("IBEX_JIT_NO_INLINE_MAP").is_none() {
                        map_scan::inline_lookup(&mut a, bid, obj, a0, miss);
                    } else {
                        map_scan::native(&mut a, bid, obj, &[a0], miss);
                    }
                }
                dst
            }
            Op::GetByVal { dst, obj, .. } | Op::GetByIdx { dst, obj, .. } => {
                let miss = resume_at(&mut a, done, di.pc);
                a.mov_rm64(SCR0, REGS, offset(obj));
                match di.op {
                    Op::GetByVal { key, .. } => a.mov_rm64(SCR1, REGS, offset(key)),
                    Op::GetByIdx { idx, .. } => a.mov_ri64(SCR1, f64::from(idx).to_bits()),
                    _ => unreachable!(),
                }
                call_vm_stub(&mut a, JitStubId::GetByVal, Gpr::Rdi);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::E, miss);
                dst
            }
            Op::JStrictEq { a: x, b: y, target } | Op::JStrictNeq { a: x, b: y, target } => {
                let taken = if target == f.back {
                    back
                } else {
                    resume_at(&mut a, done, target)
                };
                a.mov_rm64(SCR0, REGS, offset(x));
                a.mov_rm64(SCR1, REGS, offset(y));
                call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                a.test32_rr(SCR0, SCR0);
                let eq = matches!(di.op, Op::JStrictEq { .. });
                a.jcc(if eq { Cc::Ne } else { Cc::E }, taken);
                continue;
            }
            op => move_or_literal(&mut a, op)?,
        };
        a.mov_mr64(REGS, offset(dst), SCR0);
        if after_callback
            && matches!(di.op, Op::CallProp1 { .. })
            && let Some(pc) = update::emit(
                &mut a,
                baseline.vm,
                (baseline.module, id),
                code,
                fallthrough,
                (f.back, back),
                done,
            )
        {
            fallthrough = pc;
            if let Some(target) =
                push_tail(&baseline.view, code, id, pc, (f.back, back), done, &mut a)
            {
                a.jmp(target);
            }
            break;
        }
    }
    let exit = resume_at(&mut a, done, fallthrough);
    a.jmp(exit);
    a.buf.bind(back);
    let refill = resume_at(&mut a, done, f.back);
    if split {
        // Even a binding may have overwritten the selector. Leave its
        // actual branch to dispatch before charging a taken slow edge.
        a.mov_rm64(SCR0, REGS, offset(f.gate));
        a.mov_ri64(SCR1, VAL_ETAG_FALSE);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::Ne, refill);
    }
    charge_backedge(&mut a, refill);
    a.jmp(head);
    baseline.finish(id)
}

// @ref LLP 0032.003#2.3 — inline one read-only callback, with all exits resuming the call.
fn numeric_target(
    b: &Baseline<'_>,
    id: u32,
    prefix: &[DecodedInst],
    base: u8,
    argc: u8,
) -> Option<Target> {
    if std::env::var_os("IBEX_JIT_NO_ITER_NUMERIC").is_some() {
        return None;
    }
    let child = leaf::candidate(b.vm, b.module, id, prefix, base)?;
    let meta = b.view.function_meta(child)?;
    if meta.num_params != u16::from(argc)
        || meta.num_regs > 32
        || meta.exc_count != 0
        || meta.flags
            & (ibex_bc::FUNC_FLAG_ASYNC
                | ibex_bc::FUNC_FLAG_GENERATOR
                | ibex_bc::FUNC_FLAG_NEEDS_ARGC
                | ibex_bc::FUNC_FLAG_CLASS_CTOR)
            != 0
        || meta.code_len > 160
        || b.vm
            .modules
            .get(b.module as usize)?
            .funcs
            .get(child as usize)?
            .code
            .is_null()
    {
        return None;
    }
    let body = decode_all(b.view.function_code(&meta)?).ok()?;
    if !body.iter().all(|di| {
        matches!(
            di.op,
            Op::Mov { .. }
                | Op::Ret(_)
                | Op::LoadZero(_)
                | Op::LoadI8 { .. }
                | Op::LoadConstF64 { .. }
                | Op::RequireObject { .. }
                | Op::GetGlobalById { .. }
                | Op::GetById { .. }
                | Op::CallThis1 { .. }
                | Op::Add { .. }
                | Op::Mul { .. }
                | Op::Div { .. }
                | Op::Sub { .. }
        )
    }) {
        return None;
    }
    Some(Target {
        id: child,
        regs: meta.num_regs,
        body,
    })
}

// @ref LLP 0032.003#2.3 — a conditional push can reach the existing
// backedge either directly or via forward jumps around the other arms.
fn push_tail(
    view: &ModuleView<'_>,
    code: &[DecodedInst],
    id: u32,
    pc: usize,
    (back, label): (usize, Label),
    done: Label,
    a: &mut X64Asm<'_>,
) -> Option<Label> {
    let pos = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    let [test, call, after, ..] = code.get(pos..)? else {
        return None;
    };
    let Op::JFalse { cond, .. } = test.op else {
        return None;
    };
    let Op::CallProp1 {
        dst,
        obj,
        atom,
        ic,
        a0,
    } = call.op
    else {
        return None;
    };
    if cond != obj
        || view.string_to_rust(u32::from(atom))? != "push"
        || std::env::var_os("IBEX_JIT_NO_ITER_PUSH").is_some()
    {
        return None;
    }
    let mut next = after.pc;
    for _ in 0..2 {
        if next == back {
            break;
        }
        let at = code.binary_search_by_key(&next, |d| d.pc).ok()?;
        let (Op::Jmp { target } | Op::Jmp32 { target }) = code[at].op else {
            return None;
        };
        if target <= next {
            return None;
        }
        next = target;
    }
    if next != back {
        return None;
    }
    // An object takes the truthy edge. Repeat a failed lookup or
    // declined native push at the call without repeating the prior store.
    let retry = resume_at(a, done, test.pc);
    a.mov_rm64(SCR0, REGS, offset(obj));
    forward::untag_object(a, retry);
    let miss = resume_at(a, done, call.pc);
    a.mov_rm64(Gpr::Rdx, REGS, offset(obj));
    data_property(a, id, atom, ic, false, miss)?;
    map_scan::native(a, BuiltinId::ArrayPush, obj, &[a0], miss);
    a.mov_mr64(REGS, offset(dst), SCR0);
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;

    #[test]
    fn arithmetic_saves_live_values_across_math_and_replays_conversions_once() {
        compare(
            r#"
            function score(a, b, weight, delta) {
                const x = (a - b) * weight + delta;
                const y = Math.sqrt((a + 0.5) / (b + 0.5));
                return 1 / (x - (y * (1 + b) / weight));
            }
            function run(m, other, calc, weight) {
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = other.get(k);
                    const n = calc(x, y, weight, 2);
                    print(n);
                }
            }
            const m = new Map([[0, 3], [1, 0], [2, -0.5]]);
            const other = new Map([[0, 4], [1, 0], [2, -0.5]]);
            for (let i=0; i<10; ++i) run(m, other, score, 2);
            run(m, other, score, -0);
            run(m, other, score, Infinity);
            let conversions = 0;
            other.set(1, {valueOf(){ ++conversions; return 3; }});
            run(m, other, score, 1);
            print(conversions);
            "#,
            false,
        );
    }

    #[test]
    fn repeated_log_checks_inputs_and_the_live_method_on_each_call() {
        compare(
            r#"
            function score(x,y,a,b) { return Math.log(x + 1) * a + y - b; }
            function run(m, rows, calc, values, tag) {
                for (const k of m.keys()) {
                    const x = m.get(k);
                    const y = m.get(k);
                    const n = calc(x, y, 3, 2);
                    const row = rows.get(k);
                    if (row) {
                        row.score += n;
                        if (values) values.push(tag); else print("missing");
                    }
                }
            }
            const m = new Map([[0,1],[1,1],[2,4],[3,4]]);
            const r = {score:0}, values = [];
            const rows = new Map([[0,r],[1,r],[2,r],[3,r]]);
            for (let i=0; i<10; i++) run(m,rows,score,values,i);
            print(r.score,values.length);
            let calls = 0;
            const log = Math.log;
            Math.log = x => { calls++; return x; };
            run(m,rows,score,values,10);
            print(r.score,calls);
            Math.log = log;
            m.set(0, undefined);
            m.set(2, {valueOf(){ ++calls; return 3; }});
            run(m,rows,score,values,11);
            print(r.score,calls,values.length);
            "#,
            false,
        );
    }
}
