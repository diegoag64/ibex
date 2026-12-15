//! Continue from a successful classifier through a conditional visitor.
//! @ref LLP 0032.003#2.3 — the classifier and the pop have already committed.
use super::*;

// Keep the live predicate closure above the inline register scratch,
// between the repeated field read and the current function metadata.
const PREDICATE: i32 = leaf::SAVED_READ - 8;
const _: () = assert!(PREDICATE > OFF_FM_PTR);

struct Visitor {
    call_pc: usize,
    next: usize,
    callee: u8,
    arg: u8,
    result: u8,
    wrapper: u32,
    regs: u16,
    action: Action,
}

enum Action {
    Checks(Vec<Check>),
    Predicate {
        flag: u8,
        callback: u8,
        child: Target,
    },
}

// Only follow the path where the captured flag is false and the predicate
// returns undefined. The alternate path may have arbitrary effects.
fn captures(body: &[DecodedInst]) -> Option<(u8, u8)> {
    let [get, load, branch, ..] = body else {
        return None;
    };
    let Op::GetUpvals { dst, start, count } = get.op else {
        return None;
    };
    let Op::LoadCell { dst: cond, cell } = load.op else {
        return None;
    };
    let Op::JFalse { cond: test, target } = branch.op else {
        return None;
    };
    let index = body.binary_search_by_key(&target, |i| i.pc).ok()?;
    if test != cond || index < 3 {
        return None;
    }
    let [inner, undef, compare, .., ret] = &body[index..] else {
        return None;
    };
    let Op::Call1 {
        dst: out,
        callee,
        a0: 0,
    } = inner.op
    else {
        return None;
    };
    let Op::LoadUndef(temp) = undef.op else {
        return None;
    };
    // Argument zero must be intact. The compare needs the original
    // result and the load of the flag must leave the closure untouched.
    if dst == 0
        || cond == 0
        || cond == callee
        || out == temp
        || ret.op != Op::RetUndef
        || compare.op
            != (Op::JStrictEq {
                a: out,
                b: temp,
                target: ret.pc,
            })
    {
        return None;
    }
    let uv = |r: u8| start.checked_add(r.checked_sub(dst).filter(|&i| i < count)?);
    Some((uv(cell)?, uv(callee)?))
}

fn read_only(i: &DecodedInst) -> bool {
    matches!(
        i.op,
        Op::GetUpval { .. }
            | Op::GetUpvals { .. }
            | Op::GetById { .. }
            | Op::LoadCell { .. }
            | Op::LoadTrue(_)
            | Op::LoadFalse(_)
            | Op::JFalse { .. }
            | Op::JTrue { .. }
            | Op::JStrictNeq { .. }
            | Op::JStrictEq { .. }
            | Op::Ret(_)
            | Op::RetUndef
    ) && i.op.jump_target().is_none_or(|t| t > i.pc)
}

fn select(b: &Baseline<'_>, id: u32, code: &[DecodedInst], value: u8) -> Option<Visitor> {
    let Op::JTrue { cond, target } = code.first()?.op else {
        return None;
    };
    if cond != value || target <= code[0].pc {
        return None;
    }
    let start = code.binary_search_by_key(&target, |i| i.pc).ok()?;
    let [check, call, ..] = &code[start..] else {
        return None;
    };
    let Op::Call1 { callee, .. } = call.op else {
        return None;
    };
    if !matches!(check.op, Op::JNullish { cond, .. } if cond == callee) {
        return None;
    }
    visitor(b.vm, b.module, id, call)
}

fn visitor(vm: &Vm, module: u32, id: u32, call: &DecodedInst) -> Option<Visitor> {
    let Op::Call1 {
        dst: result,
        callee,
        a0: arg,
    } = call.op
    else {
        return None;
    };
    if std::env::var_os("IBEX_JIT_NO_VISITOR").is_some() {
        return None;
    }
    // Sampling only selects candidates. Check live identities at execution
    // and reload captures even if the IDs are unchanged.
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    if u32::from(callee) >= fp.argc || fp.argc > u32::from(fp.num_regs) {
        return None;
    }
    let stack = &vm.roots.reg_stack;
    let base = (fp.regs as usize).checked_sub(stack.as_ptr() as usize)? / 8;
    let live = *stack.get(base + usize::from(callee))?;
    let wrapper = forward::closure(vm, module, live)?.header.extra;
    let (regs, body) = verified_leaf(vm, module, wrapper)?;
    let action = if let Some(tests) = checks(&body) {
        Action::Checks(tests)
    } else {
        let (flag, callback) = captures(&body)?;
        let ptr = forward::sample_upval(vm, module, live, callback)?;
        let child_id = forward::closure(vm, module, vm.unpack_small_value(ptr))?
            .header
            .extra;
        let (slots, body) = verified_leaf(vm, module, child_id)?;
        if !body.iter().all(read_only) || !matches!(body.last()?.op, Op::Ret(_) | Op::RetUndef) {
            return None;
        }
        let child = Target {
            id: child_id,
            regs: slots,
            body,
        };
        Action::Predicate {
            flag,
            callback,
            child,
        }
    };
    if std::env::var_os("IBEX_JIT_TRACE").is_some() {
        match &action {
            Action::Checks(_) => eprintln!(
                "[ibex-jit] guarded visitor fn#{id}@{} via fn#{wrapper}",
                call.pc
            ),
            Action::Predicate { child, .. } => eprintln!(
                "[ibex-jit] visitor fn#{id}@{} via fn#{wrapper} to fn#{}",
                call.pc, child.id
            ),
        }
    }
    Some(Visitor {
        call_pc: call.pc,
        next: call.pc + call.len,
        callee,
        arg,
        result,
        wrapper,
        regs,
        action,
    })
}

// @ref LLP 0032.003#2.3 — follow only the nonmatching path of a
// visitor whose effects are guarded by comparisons with live captures.
struct Check {
    atom: u16,
    ic: u8,
    capture: u8,
    cell: bool,
}

fn checks(body: &[DecodedInst]) -> Option<Vec<Check>> {
    let (dst, start, count) = match body.first()?.op {
        Op::GetUpvals { dst, start, count } => (dst, start, count),
        Op::GetUpval { dst, idx } => (dst, idx, 1),
        _ => return None,
    };
    if dst == 0 {
        return None;
    }
    // Preserve argument zero and the whole capture range. Only temporaries
    // above the range may be written on the path through the tests.
    let scratch = |r: u8| r >= dst && r - dst >= count;
    let mut checks = Vec::new();
    let mut next = &body[1..];
    while next.first()?.op != Op::RetUndef {
        let [read, rest @ ..] = next else { return None };
        let Op::GetById {
            obj: 0,
            dst: left,
            ic,
            atom,
        } = read.op
        else {
            return None;
        };
        if !scratch(left) {
            return None;
        }
        let (cell, rest) = match rest {
            [
                DecodedInst {
                    op: Op::LoadCell { dst, cell },
                    ..
                },
                rest @ ..,
            ] if scratch(*dst) && *dst != left => (Some((*dst, *cell)), rest),
            _ => (None, rest),
        };
        let [test, rest @ ..] = rest else { return None };
        let (right, target, pc) = match test.op {
            Op::JStrictNeq { a, b, target } if a == left => (b, target, test.pc),
            Op::StrictEq { a, b, dst: d } if a == left && scratch(d) => {
                let branch = rest.first()?;
                let Op::JFalse { cond, target } = branch.op else {
                    return None;
                };
                if cond != d {
                    return None;
                }
                (b, target, branch.pc)
            }
            _ => return None,
        };
        let source = match cell {
            None => right,
            Some((r, src)) if r == right => src,
            _ => return None,
        };
        let capture = start.checked_add(source.checked_sub(dst).filter(|&i| i < count)?)?;
        if target <= pc {
            return None;
        }
        checks.push(Check {
            atom,
            ic,
            capture,
            cell: cell.is_some(),
        });
        next = &body[body.binary_search_by_key(&target, |i| i.pc).ok()?..];
    }
    if checks.is_empty() || std::env::var_os("IBEX_JIT_NO_VISITOR_CHECKS").is_some() {
        return None;
    }
    Some(checks)
}

// @ref LLP 0032.003#2.3 — compare the live cell contents with the
// saved data read. A string cannot strictly equal a different tag or
// length. Equal lengths still need full string equality.
fn load_comparable_cell(a: &mut X64Asm<'_>, miss: Label, next: Label) {
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
    a.jcc(Cc::Ne, miss);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    forward::cell_value(a, miss);
    let unpack = a.buf.new_label();
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
    a.jcc(Cc::Ne, unpack);
    a.mov_rm64(SCR1, Gpr::Rsp, 0);
    a.mov_ri64(SCR2, VAL_PTAG_MASK);
    a.and_rr(SCR2, SCR1);
    a.mov_ri64(SCR3, VAL_PTAG_STRING);
    a.cmp_rr(SCR2, SCR3);
    a.jcc(Cc::Ne, next);
    a.mov32_rr(SCR2, SCR0);
    a.and32_ri(SCR2, !SV_TAG_MASK);
    a.cmp32_rr(SCR2, SCR1);
    a.jcc(Cc::E, miss);
    a.mov32_rr(SCR3, SCR1);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, 4);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR3, 1, 4);
    a.cmp32_rr(SCR2, SCR3);
    a.jcc(Cc::Ne, next);
    a.buf.bind(unpack);
    call_vm_stub(a, JitStubId::UnpackSv, SCR1);
}

fn compare_captures(
    a: &mut X64Asm<'_>,
    arg: u8,
    wrapper: u32,
    frame: Inline,
    checks: &[Check],
) -> Option<()> {
    let fast = std::env::var_os("IBEX_JIT_NO_COMPARE_CAPTURE").is_none();
    let miss = frame.miss;
    let mut previous = None;
    for check in checks {
        // No intervening write or call into JS can change a data hit.
        if previous != Some(check.atom) {
            a.mov_rm64(Gpr::Rdx, REGS, offset(arg));
            data_property(a, wrapper, check.atom, check.ic, false, miss)?;
            a.mov_mr64(Gpr::Rsp, 0, SCR0);
            previous = Some(check.atom);
        }
        load_small_upval(a, check.capture, Some(frame));
        let next = a.buf.new_label();
        if fast && check.cell {
            load_comparable_cell(a, miss, next);
        } else {
            call_vm_stub(a, JitStubId::UnpackSv, SCR1);
            if check.cell {
                forward::load_cell(a, miss);
            }
        }
        a.mov_rm64(SCR1, Gpr::Rsp, 0);
        call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(next);
    }
    Some(())
}

impl Visitor {
    // All reads are side-effect free. A failed check, a getter, or an
    // equality hit replays the original call without publishing scratch.
    fn emit_checks(&self, a: &mut X64Asm<'_>, checks: &[Check], miss: Label) -> Option<()> {
        guard_call_stack(a, miss, i32::from(self.regs.max(1)));
        let frame = Inline {
            miss,
            closure: (REGS, offset(self.callee)),
            numeric: false,
        };
        compare_captures(a, self.arg, self.wrapper, frame, checks)?;
        // A successful call consumes one tick, just like a backedge.
        charge_backedge(a, miss);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        a.mov_mr64(REGS, offset(self.result), SCR0);
        Some(())
    }
}

pub(super) struct Leave {
    read: DecodedInst,
    visitor: Visitor,
    backedge: usize,
}

// A marker may select a second pop followed by a visitor and a continue.
// Both the forward jump and the backedge must be unconditional.
pub(super) fn leave(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    header: usize,
) -> Option<Leave> {
    let [get, call, jump, ..] = code else {
        return None;
    };
    let Op::CallProp0 { atom, .. } = get.op else {
        return None;
    };
    if vm
        .modules
        .get(module as usize)?
        .view()
        .string_to_rust(atom as u32)?
        != "pop"
    {
        return None;
    }
    let Op::Jmp { target } = jump.op else {
        return None;
    };
    let edge = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    if target <= jump.pc
        || !matches!(code[edge].op, Op::Jmp { target } | Op::Jmp32 { target } if target == header)
    {
        return None;
    }
    let visitor = visitor(vm, module, id, call)?;
    if !matches!(visitor.action, Action::Checks(_)) {
        return None;
    }
    Some(Leave {
        read: *get,
        visitor,
        backedge: target,
    })
}

impl Leave {
    pub(super) fn emit(
        &self,
        a: &mut X64Asm<'_>,
        site: (&Vm, u32, u32),
        done: Label,
        again: Label,
    ) -> Option<()> {
        let Op::CallProp0 { dst, .. } = self.read.op else {
            return None;
        };
        let Action::Checks(tests) = &self.visitor.action else {
            return None;
        };
        let retry = resume_at(a, done, self.read.pc);
        pop(a, site, self.read.op, retry)?;
        a.mov_mr64(REGS, offset(dst), SCR0);
        // From here on replay starts after the second pop.
        let call = resume_at(a, done, self.visitor.call_pc);
        a.mov_rm64(SCR0, REGS, offset(self.visitor.callee));
        guard_closure(a, self.visitor.wrapper, call);
        self.visitor.emit_checks(a, tests, call)?;
        let refill = resume_at(a, done, self.backedge);
        charge_backedge(a, refill);
        a.jmp(again);
        Some(())
    }
}

pub(super) fn extend(
    b: &mut Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    value: u8,
    header: usize,
    again: Label,
) -> Option<()> {
    let Some(s) = select(b, id, code, value) else {
        return chain(b, id, code, None, header, again);
    };
    let mut a = X64Asm::new(&mut b.buf);
    // A nonempty string takes the truthy branch. A checked callback is
    // necessarily non-nullish, so the optional call executes.
    let fail = resume_at(&mut a, b.done, code[0].pc);
    a.mov_rm64(SCR0, REGS, offset(value));
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR1, SCR0);
    a.mov_ri64(SCR2, VAL_PTAG_STRING);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, fail);
    a.mov32_rr(SCR0, SCR0);
    a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, fail);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, fail);
    a.mov_rm64(SCR0, REGS, offset(s.callee));
    guard_closure(&mut a, s.wrapper, fail);
    let miss = resume_at(&mut a, b.done, s.call_pc);
    let (flag, callback, child) = match &s.action {
        Action::Checks(tests) => {
            s.emit_checks(&mut a, tests, miss)?;
            return chain(b, id, code, Some(&s), header, again);
        }
        Action::Predicate {
            flag,
            callback,
            child,
        } => (flag, callback, child),
    };
    let outer = Inline {
        miss,
        closure: (REGS, offset(s.callee)),
        numeric: false,
    };
    load_small_upval(&mut a, *flag, Some(outer));
    call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
    forward::load_cell(&mut a, miss);
    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, miss);
    load_small_upval(&mut a, *callback, Some(outer));
    call_vm_stub(&mut a, JitStubId::UnpackSv, SCR1);
    guard_closure(&mut a, child.id, miss);
    a.mov_mr64(Gpr::Rbp, PREDICATE, SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 2);
    a.jcc(Cc::Be, miss);
    guard_stack_space(
        &mut a,
        miss,
        2,
        i32::from(s.regs.max(1)) + i32::from(child.regs.max(1)),
    );
    // The child may itself return undefined on a sequence of unequal
    // captures. Keep the full inlined body as the fallback for a match,
    // a getter or a different predicate. Neither path publishes scratch.
    let ok = a.buf.new_label();
    if std::env::var_os("IBEX_JIT_NO_NESTED_CHECK").is_none()
        && let Some(tests) = checks(&child.body)
    {
        let fallback = a.buf.new_label();
        let frame = Inline {
            miss: fallback,
            closure: (Gpr::Rbp, PREDICATE),
            numeric: false,
        };
        compare_captures(&mut a, s.arg, child.id, frame, &tests)?;
        a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        a.jmp(ok);
        a.buf.bind(fallback);
    }
    a.mov_rm64(SCR0, REGS, offset(s.arg));
    a.mov_mr64(Gpr::Rsp, 0, SCR0);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    for r in 1..child.regs {
        a.mov_mr64(Gpr::Rsp, i32::from(r) * 8, SCR0);
    }
    // The predicate sees its own captures and a fresh argument window.
    // No instruction on this path runs JS or can collect.
    let outer_return = b.done;
    b.done = b.buf.new_label();
    b.body(
        child.id,
        &child.body,
        None,
        Some(Inline {
            miss,
            closure: (Gpr::Rbp, PREDICATE),
            numeric: false,
        }),
    )?;
    b.buf.bind(b.done);
    b.done = outer_return;
    let mut a = X64Asm::new(&mut b.buf);
    a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::E, ok);
    // The inline return charged one tick. For a defined result, undo
    // that tick and let dispatch replay the whole visitor, including
    // its effectful arm. No guest register has changed since the call.
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.add_ri32(SCR0, 1);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.jmp(miss);
    // The predicate tick has been charged on either successful path.
    a.buf.bind(ok);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_mr64(REGS, offset(s.result), SCR0);
    chain(b, id, code, Some(&s), header, again)
}

fn chain(
    b: &mut Baseline<'_>,
    id: u32,
    code: &[DecodedInst],
    s: Option<&Visitor>,
    header: usize,
    again: Label,
) -> Option<()> {
    let mut a = X64Asm::new(&mut b.buf);
    if std::env::var_os("IBEX_JIT_NO_POP_SWITCH").is_none()
        && let Some(switch) = continuation(code, s, header)
    {
        if let Some(temp) = switch.temp {
            a.mov_ri64(SCR0, VAL_ETAG_FALSE);
            a.mov_mr64(REGS, offset(temp), SCR0);
        }
        let pass = a.buf.new_label();
        let copy = if std::env::var_os("IBEX_JIT_NO_REVERSE_CASE").is_none() {
            switch
                .body
                .iter()
                .filter_map(|di| di.op.jump_target())
                .find_map(|pc| reverse::case(b.view, code, pc, switch.edge))
        } else {
            None
        };
        let children = a.buf.new_label();
        cases::emit_dynamic(b, switch.input, switch.body, switch.end, |target| {
            if copy.as_ref().is_some_and(|c| c.pc == target) {
                Some(children)
            } else {
                (target == switch.arm).then_some(pass)
            }
        })?;
        let mut a = X64Asm::new(&mut b.buf);
        a.buf.bind(pass);
        // The arm can skip its whole body on a falsy value. Specialize
        // only the empty string and replay the test for every other value.
        if let Some((cond, pc)) = switch.test {
            let miss = resume_at(&mut a, b.done, pc);
            a.mov_rm64(SCR0, REGS, offset(cond));
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR1, SCR0);
            a.mov_ri64(SCR2, VAL_PTAG_STRING);
            a.cmp_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, miss);
            a.mov32_rr(SCR0, SCR0);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, miss);
        }
        let commit = a.buf.new_label();
        a.buf.bind(commit);
        if let Some((dst, obj)) = switch.length {
            let miss = resume_at(&mut a, b.done, switch.edge);
            array(&mut a, obj, miss);
            a.test32_rr(SCR2, SCR2);
            a.jcc(Cc::E, miss);
            a.cvtsi2sd_r64(F_SCR0, SCR2);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.mov_mr64(REGS, offset(dst), SCR0);
        }
        let refill = resume_at(&mut a, b.done, switch.backedge);
        charge_backedge(&mut a, refill);
        a.jmp(again);
        a.buf.bind(children);
        if let Some(copy) = copy {
            // The classifier and visitor have finished. The reverse loop
            // can reuse the visitor scratch while it borrows R_FP.
            a.mov_mr64(Gpr::Rbp, PREDICATE, R_FP);
            copy.emit(b, id)?;
            let mut a = X64Asm::new(&mut b.buf);
            a.mov_rm64(R_FP, Gpr::Rbp, PREDICATE);
            a.jmp(commit);
        }
    } else {
        a.mov_ri32(SCR0, s.map_or(code.first()?.pc, |v| v.next) as i32);
        a.jmp(b.done);
    }
    Some(())
}

struct Switch<'a> {
    temp: Option<u8>,
    test: Option<(u8, usize)>,
    input: u8,
    body: &'a [DecodedInst],
    end: usize,
    arm: usize,
    edge: usize,
    length: Option<(u8, u8)>,
    backedge: usize,
}

// @ref LLP 0032.003#2.3 — follow a classifier or a completed visitor
// into an ordered switch. A visitor returned undefined, so the comparison
// against false falls through if the result survives the literal load.
fn continuation<'a>(
    code: &'a [DecodedInst],
    s: Option<&Visitor>,
    header: usize,
) -> Option<Switch<'a>> {
    let at = |pc| code.binary_search_by_key(&pc, |d| d.pc).ok();
    let (temp, rest) = if let Some(s) = s {
        let Op::Jmp { target } = code[at(s.next)?].op else {
            return None;
        };
        if target <= s.next {
            return None;
        }
        let [load, compare, rest @ ..] = &code[at(target)?..] else {
            return None;
        };
        let Op::LoadFalse(temp) = load.op else {
            return None;
        };
        if temp == s.result
            || !matches!(compare.op, Op::JStrictEq { a, b, target } if a == s.result && b == temp && target > compare.pc)
        {
            return None;
        }
        (Some(temp), rest)
    } else {
        (None, code)
    };
    let Op::JStrictEq { a: input, .. } = rest.first()?.op else {
        return None;
    };
    let mut selected = None;
    let mut count = 0;
    for d in rest.iter().take(20) {
        let Op::JStrictEq { a, target, .. } = d.op else {
            break;
        };
        if a != input || target <= d.pc {
            break;
        }
        if selected.is_none() {
            let (test, edge) = match code[at(target)?].op {
                Op::JFalse { cond, target: jump } if jump > target => (Some((cond, target)), jump),
                _ => (None, target),
            };
            if let Op::Jmp { target: next } = code[at(edge)?].op
                && next > edge
            {
                let mut backedge = next;
                let mut length = None;
                // An empty stack can run more JS before the backedge.
                // Keep only the nonempty branch of that length test.
                if std::env::var_os("IBEX_JIT_NO_REVERSE_CASE").is_none()
                    && let Op::GetLength { dst, obj } = code[at(next)?].op
                    && let Some(di) = code.get(at(next)? + 1)
                    && let Op::JStrictNeqI8 { a, imm: 0, target } = di.op
                    && a == dst
                    && target > di.pc
                {
                    backedge = target;
                    length = Some((dst, obj));
                }
                if matches!(code[at(backedge)?].op, Op::Jmp { target } | Op::Jmp32 { target } if target == header)
                {
                    selected = Some((target, test, next, length, backedge));
                }
            }
        }
        count += 1;
    }
    let (arm, test, edge, length, backedge) = selected?;
    Some(Switch {
        temp,
        test,
        input,
        body: &rest[..count],
        end: rest.get(count)?.pc,
        arm,
        edge,
        length,
        backedge,
    })
}

#[test]
fn guarded_string_arm_resumes_nonempty_values_and_changed_cases() {
    super::super::tests::compare(
        r#"
        function classify(v) { return v.kind; }
        function scan(stack, pick, word, other) {
            let count = 0;
            for (; stack.length !== 0;) {
                const {value, item} = stack.pop();
                const kind = pick(item);
                switch (kind) {
                    case word:
                        if (value) ++count;
                        break;
                    case other:
                        count += 2;
                        break;
                    default:
                        count += 3;
                }
            }
            print(count, stack.length);
        }
        function row(value, kind) { return {value, item: {kind}}; }
        const empty = row("", "word"), one = row("abc", "word"), two = row("", "other");
        for (let i = 0; i < 5; ++i) {
            scan([empty, empty, one, empty, two, empty], classify, "word", "other");
        }
        scan([row([], "word"), empty, row("", 7), row("", true)], classify, "word", 7);
        scan([empty, one, empty], classify, "other", "word");
        "#,
        false,
    );
}

#[test]
fn nested_visitors_preserve_pops_and_replay_only_uncommitted_calls() {
    super::super::tests::compare(
        r#"
        function classify(o) { return o.kind; }
        function make(key) {
            return function check(row) {
                if (row.id === key) return true;
            };
        }
        function scan(input, visitor, classify, first="other", skip="item") {
            let count = 0;
            try {
                for (; input.length !== 0;) {
                    const item = input.pop();
                    const kind = classify(item);
                    if (!kind) throw "missing";
                    if (visitor?.(item) !== false) {
                        switch (kind) {
                            case first: ++count; break;
                            case skip: break;
                            default: count += 2;
                        }
                    }
                }
            } catch (e) { print(e); }
            print(count, input.length);
        }
        function visit(input, check, first) {
            let found = false, value;
            function inspect(item) {
                if (found) return false;
                let v = check(item);
                v !== undefined && (found = true, value = v);
            }
            scan(input, inspect, classify, first);
            print(found, value);
        }
        const a = {kind: "item", id: 1}, b = {kind: "item", id: 2};
        for (let i=0; i<5; ++i) visit([a,b,a,b], make(3));
        visit([a,{kind: "other", id: 1},{kind: "new", id: 2},b], make(3));
        visit([a,b], make(3), "item");
        visit([a,b,a,b], make(1));
        let calls = 0;
        visit([a,{kind: "item", get id() { ++calls; return 2; }},a],make(2));
        visit([a,{kind: "item", get id() { ++calls; throw "stop"; }},b],make(1));
        visit([a,b], () => { ++calls; return 17; });
        visit([a,{kind: "", id: 2}], make(3));
        scan([a,b], null, classify);
        scan([a,b], () => { ++calls; return false; }, classify);
        print(calls);
        "#,
        false,
    );
}

#[test]
fn guarded_visitors_keep_both_pops_and_replay_getters_once() {
    super::super::tests::compare(
        r#"
        function classify(item) { return item.kind; }
        let hit = 0, reads = 0;
        function make(first, second) {
            return function visit(item) {
                if (item.tag === first) ++hit;
                if (item.tag === second) hit += 2;
            };
        }
        let x = "x", y = "y";
        function enter(item) {
            item.tag === x && ++hit;
            item.tag === y && (hit += 2);
        }
        const marker = null;
        function scan(stack, leave, enter, pick) {
            let count = 0;
            try {
                for (; stack.length !== 0;) {
                    const item = stack.pop();
                    if (item === marker) {
                        leave(stack.pop());
                        continue;
                    }
                    if (leave) stack.push(item, marker);
                    const kind = pick(item);
                    if (!kind) throw "missing";
                    if (enter?.(item) !== false) ++count;
                }
            } catch (e) { print(e); }
            print(count, hit, stack.length);
        }
        const a = {kind: "word", tag: "regular"}, b = {kind: "word", tag: "x"};
        const leave = make("unused", "z");
        for (let i = 0; i < 4; i++) scan([a, a, b], leave, enter, classify);
        x = "other"; y = "regular";
        scan([a, b], make("x", "regular"), enter, classify);
        scan([a, {kind: "a", get tag() { ++reads; return "x"; } }], leave, enter, classify);
        scan([a, {kind: "a", get tag() { ++reads; throw "enter"; } }], leave, enter, classify);
        scan([a, {get tag() { ++reads; throw "leave"; } }, marker], leave, enter, classify);
        scan([a, b], () => { ++reads; }, () => false, classify);
        scan([b], undefined, null, classify);
        print(reads);
        "#,
        false,
    );
}

#[test]
fn nested_capture_comparisons_and_length_pop_recheck_mutable_inputs() {
    super::super::tests::compare(
        r#"
        let hits = 0, calls = 0, a = "miss", b = "word";
        function classify(item) { return item.kind; }
        function check(item) {
            if (item.key === a) return true;
            if (item.key === b && item.enabled) return true;
        }
        function scan(input, visitor, pick, setup) {
            const stack = [input[0], input[1], input[2]];
            if (setup) setup(stack);
            try {
                for (;stack.length > 0;) {
                    const item = stack.pop();
                    const kind = pick(item);
                    if (!kind) throw "missing";
                    if (visitor?.(item) !== false) hits++;
                }
            } catch (e) { calls++; }
            return stack.length;
        }
        function run(stack, test, setup) {
            let found = false, value;
            function inspect(item) {
                if (found) return false;
                let v = test(item);
                v !== undefined && (found = true, value = v);
            }
            const left = scan(stack, inspect, classify, setup);
            if (value) hits += 7;
            hits += left * 100;
        }
        const row = {kind: "item", key: "work"};
        const other = {kind: "item", key: "other"};
        for (let i=0; i<5; i++) run([row, other, row], check);
        a = "other".slice(0,2) + "her";
        run([row, other, row], check);
        a = 3; b = "work";
        run([row, other, {kind: "item", key: 3}], check);
        run([row,{kind: "item", key: "work", enabled: true}, other], check);
        run([row,{kind: "item", get key() { calls++; return 3; }}, other], check);
        run([row,{kind: "item", get key() { calls++; throw 0; }}, other], check);
        const pop = Array.prototype.pop;
        Array.prototype.pop = function () { calls++; return pop.call(this); };
        run([row, other, row], check);
        Array.prototype.pop = pop;
        run([row, other, row], check, xs => {
            Object.defineProperty(xs, "pop", { get() { calls++; return pop; } });
        });
        run([row, other, row], check, xs => { delete xs[2]; });
        run([row, other, row], check, xs => { Object.freeze(xs); });
        print(hits, calls);
        "#,
        false,
    );
}
