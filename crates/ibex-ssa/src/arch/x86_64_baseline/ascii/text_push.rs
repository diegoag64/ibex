//! @ref LLP 0032.002#2.4 — an array push after a guarded text conversion.
use super::*;
use ibex_value::Value;

#[derive(Clone, Copy)]
enum Part {
    Unknown,
    Arg(u8),
    Capture(u8),
    Filter(u8),
    Literal(i32),
    Transformed(u8),
    Push(u8),
}

struct Writer {
    args: Vec<Part>,
    slot: forward::ObjectSlot,
    capture: u8,
    through_cell: bool,
    child: u32,
    regs: u16,
    search: no_match::Search,
}

// Follow the path for a string in the last parameter. Calls and reads
// must contribute directly to the push. In particular a generic GetById
// cannot be discarded, since it may be a getter.
fn select(vm: &Vm, module: u32, id: u32, code: &[DecodedInst], closure: Value) -> Option<Writer> {
    use Part::*;
    use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_STRING};

    let mut regs = [Unknown; 256];
    for i in 0..3u8 {
        regs[i as usize] = Arg(i);
    }
    let mut read = false;
    let mut called = false;
    let mut loaded = false;
    let mut literals = Vec::new();
    let mut i = 0;
    for _ in 0..24 {
        let d = code.get(i)?;
        i += 1;
        let (dst, v) = match d.op {
            Op::GetUpval { dst, idx } if i == 1 => (dst, Capture(idx)),
            Op::JTypeOf { src, tag, target }
                if matches!(regs[src as usize], Arg(2)) && target > d.pc =>
            {
                if (tag & !TYPEOF_TAG_NEGATE == TYPEOF_TAG_STRING) != (tag & TYPEOF_TAG_NEGATE != 0)
                {
                    i = code.binary_search_by_key(&target, |x| x.pc).ok()?;
                }
                continue;
            }
            Op::Mov { dst, src } => (dst, regs[src as usize]),
            Op::GetById { dst, obj, ic, .. } if matches!(regs[obj as usize], Arg(0)) && !read => {
                read = true;
                (dst, Push(ic))
            }
            Op::LoadStr { dst, sid } => {
                let slot = i32::try_from(sid.checked_mul(4)?).ok()?;
                literals.push(slot);
                (dst, Literal(slot))
            }
            Op::LoadCell { dst, cell } if !loaded && !called => {
                loaded = true;
                let Capture(uv) = regs[cell as usize] else {
                    return None;
                };
                (dst, Filter(uv))
            }
            Op::Call1 { dst, callee, a0 } if matches!(regs[a0 as usize], Arg(2)) && !called => {
                // @ref LLP 0032.002#2.4 — a copied binding calls the capture directly.
                let uv = match regs[callee as usize] {
                    Filter(uv) => uv,
                    Capture(uv) if !loaded => uv,
                    _ => return None,
                };
                called = true;
                (dst, Transformed(uv))
            }
            Op::Call {
                base,
                argc: argc @ 2..=6,
                ..
            } if i + 1 == code.len() && code[i].op == Op::RetUndef => {
                let base = base as usize;
                let [Push(ic), Arg(0), args @ ..] = regs.get(base..base + 2 + usize::from(argc))?
                else {
                    return None;
                };
                let mut transform = None;
                // A lazy string load can allocate. Only skip loads that
                // the outgoing arguments recheck for materialization.
                let mut expected = literals.into_iter();
                for arg in args {
                    match *arg {
                        Literal(slot) if expected.next() == Some(slot) => {}
                        Arg(1 | 2) => {}
                        Transformed(uv) => transform = Some(uv),
                        _ => return None,
                    }
                }
                if expected.next().is_some() {
                    return None;
                }
                let capture = transform?;
                let slot =
                    forward::ObjectSlot::prototype(vm, module, id, *ic, BuiltinId::ArrayPush)?;
                let binding = forward::sample_upval(vm, module, closure, capture)?;
                let mut fun = vm.unpack_small_value(binding);
                if loaded {
                    fun = forward::sample_cell(vm, fun)?;
                }
                let child = forward::closure(vm, module, fun)?.header.extra;
                let (regs, search) = no_match::child(vm, module, child)?;
                return Some(Writer {
                    args: args.to_vec(),
                    slot,
                    capture,
                    through_cell: loaded,
                    child,
                    regs,
                    search,
                });
            }
            _ => return None,
        };
        regs[dst as usize] = v;
    }
    None
}

pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if meta.num_params != 3
        || !ordinary_frame(meta)
        || code.len() > 24
        || !matches!(code.first()?.op, Op::GetUpval { .. })
        || !matches!(code.get(1)?.op, Op::JTypeOf { .. })
        || std::env::var_os("IBEX_JIT_NO_TEXT_TEST").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let bytes = view.function_code(meta)?;
    if code.last()?.pc + code.last()?.len != bytes.len()
        || !ibex_bc::decode::distinct_inline_caches(bytes, code)
    {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    let plan = select(vm, module, id, code, fp.closure)?;
    let mut b = Baseline::new(vm, module, view);
    // Keep outgoing arguments below every shared scratch slot.
    b.prologue(true, true);
    let fail = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    let grow = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits += 3;
    let mut a = X64Asm::new(&mut b.buf);
    guard_call_stack(&mut a, fail, i32::from(plan.regs));
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1);
    a.jcc(Cc::Be, fuel);
    emit(&mut a, &plan, [0, 1, 2], None, fail, fuel)?;
    let declined = a.buf.new_label();
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, declined);
    a.buf.set_section(Section::Far);
    a.buf.bind(declined);
    // The noncollecting helper leaves the array unchanged on a miss.
    // Handle growth as a cold allocation path. All other failures
    // still count towards de-specializing this writer.
    a.mov_rm32(SCR0, REGS, offset(0));
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, ARR_OFF_STORAGE as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, grow);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR0, 1, 4);
    a.add_ri32(SCR2, plan.args.len() as i32);
    a.jcc(Cc::B, fail);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR1, 1, 4);
    a.cmp32_rr(SCR2, SCR1);
    a.jcc(Cc::A, grow);
    a.jmp(fail);
    a.buf.set_section(Section::Hot);
    // Only a successful push commits the conversion and its scan.
    no_match::charge_miss(&mut a, 2);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    b.finish(id)
}

fn captured_function(a: &mut X64Asm<'_>, child: u32, through_cell: bool, fail: Label) {
    if through_cell {
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
        a.jcc(Cc::Ne, fail);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        forward::cell_value(a, fail);
    }
    a.test32_ri(SCR0, SV_TAG_MASK);
    a.jcc(Cc::Ne, fail);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    guard_closure(a, child, fail);
}

fn emit(
    a: &mut X64Asm<'_>,
    plan: &Writer,
    [array, key, value]: [u8; 3],
    frame: Option<Inline>,
    fail: Label,
    fuel: Label,
) -> Option<()> {
    forward::array_prototype(a, array, fail);
    a.mov32_rr(SCR0, SCR2);
    plan.slot.read(a, fail);
    guard_native_fn(a, BuiltinId::ArrayPush as u32, fail);
    load_small_upval(a, plan.capture, frame);
    captured_function(a, plan.child, plan.through_cell, fail);
    a.mov32_rr(SCR0, SCR0);
    plan.search.emit(a, value, fail, fuel);
    a.mov_rm64(Gpr::R10, R_VM, VM_OFF_MOD_STRINGS as i32);
    for (i, &part) in plan.args.iter().enumerate() {
        match part {
            Part::Arg(reg) => {
                a.mov_rm64(SCR0, REGS, offset(if reg == 1 { key } else { value }));
                check_tag(a, VAL_PTAG_STRING);
                a.jcc(Cc::Ne, fail);
            }
            Part::Transformed(_) => a.mov_rm64(SCR0, REGS, offset(value)),
            Part::Literal(disp) => {
                a.mov_rm32(SCR0, Gpr::R10, disp);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, fail);
                a.mov_ri64(SCR1, VAL_PTAG_STRING);
                a.or_rr(SCR0, SCR1);
            }
            _ => return None,
        }
        a.mov_mr64(Gpr::Rsp, 8 + 8 * i as i32, SCR0);
    }
    a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr64(Gpr::Rsp, 0, SCR0);
    a.mov_rm64(Gpr::Rcx, REGS, offset(array));
    invoke_native(a, BuiltinId::ArrayPush as u32, plan.args.len());
    Some(())
}

// @ref LLP 0032.003#2.3 — the first switch arm of a property visitor
// can rename its key and pass all three arguments to a text writer.
pub(in super::super) struct Visitor {
    id: u32,
    regs: i32,
    callee: u8,
    dst: u8,
    args: [u8; 3],
    case: i32,
    writer: u32,
    capture: u8,
    plan: Writer,
}

fn sample(vm: &Vm, module: u32, closure: Value, get: Op, cell: u8) -> Option<(u8, Value)> {
    let Op::GetUpvals { dst, start, count } = get else {
        return None;
    };
    let off = cell.checked_sub(dst)?;
    if off >= count {
        return None;
    }
    let idx = start.checked_add(off)?;
    let c = forward::sample_upval(vm, module, closure, idx)?;
    Some((idx, forward::sample_cell(vm, vm.unpack_small_value(c))?))
}

pub(in super::super) fn visitor(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
    pos: usize,
) -> Option<Visitor> {
    use Op::*;
    let Call3 {
        callee,
        dst,
        a0,
        a1,
        a2,
    } = code[pos].op
    else {
        return None;
    };
    if std::env::var_os("IBEX_JIT_NO_TEXT_VISITOR").is_some()
        || std::env::var_os("IBEX_JIT_NO_TEXT_TEST").is_some()
    {
        return None;
    }
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    // Use sampled closures only for prediction. Recheck all three
    // function identities and reload their captures in the emitted path.
    let cell = code[..pos].iter().rev().find_map(|d| match d.op {
        LoadCell { dst, cell } if dst == callee => Some(cell),
        _ => None,
    })?;
    let (_, visit) = sample(vm, module, fp.closure, code[0].op, cell)?;
    let id = forward::closure(vm, module, visit)?.header.extra;
    let m = vm.modules.get(module as usize)?;
    let view = m.view();
    let body = |f, limit| {
        let meta = view.function_meta(f)?;
        let exec = m.funcs.get(f as usize)?;
        if meta.num_params != 3
            || meta.num_regs < 3
            || !ordinary_frame(&meta)
            || meta.code_len > limit
            || exec.code.is_null()
            || exec.aot_fn.is_some()
        {
            return None;
        }
        let bytes = view.function_code(&meta)?;
        let insts = decode_all(bytes).ok()?;
        ibex_bc::decode::distinct_inline_caches(bytes, &insts).then_some((meta.num_regs, insts))
    };
    let (visit_regs, insts) = body(id, 2048)?;
    let [get, load, test, ..] = &insts[..] else {
        return None;
    };
    let GetUpvals { dst: base, .. } = get.op else {
        return None;
    };
    let LoadStr { dst: temp, sid } = load.op else {
        return None;
    };
    let JStrictEq { a: 1, b, target } = test.op else {
        return None;
    };
    if base < 3 || temp < 3 || b != temp || target <= test.pc {
        return None;
    }
    let at = insts.binary_search_by_key(&target, |d| d.pc).ok()?;
    let [bind, name, call, jump, ..] = insts.get(at..)? else {
        return None;
    };
    let LoadCell { dst: fun, cell } = bind.op else {
        return None;
    };
    let LoadStr {
        dst: key,
        sid: rename,
    } = name.op
    else {
        return None;
    };
    let Call3 {
        callee: f,
        a0: 0,
        a1: k,
        a2: 2,
        ..
    } = call.op
    else {
        return None;
    };
    let Jmp { target: ret } = jump.op else {
        return None;
    };
    if cell == temp
        || fun < 3
        || key < 3
        || key == fun
        || f != fun
        || k != key
        || ret <= jump.pc
        || insts[insts.binary_search_by_key(&ret, |d| d.pc).ok()?].op != RetUndef
    {
        return None;
    }
    let (capture, live) = sample(vm, module, visit, get.op, cell)?;
    let writer = forward::closure(vm, module, live)?.header.extra;
    let (slots, writer_body) = body(writer, 256)?;
    if writer_body.len() > 24 {
        return None;
    }
    let mut plan = select(vm, module, writer, &writer_body, live)?;
    let rename = i32::try_from(rename.checked_mul(4)?).ok()?;
    let mut used = false;
    for arg in &mut plan.args {
        if matches!(arg, Part::Arg(1)) {
            *arg = Part::Literal(rename);
            used = true;
        }
    }
    if !used {
        return None;
    }
    let regs = i32::from(slots) + i32::from(visit_regs) + i32::from(plan.regs);
    let case = i32::try_from(sid.checked_mul(4)?).ok()?;
    Some(Visitor {
        id,
        regs,
        callee,
        dst,
        args: [a0, a1, a2],
        case,
        writer,
        capture,
        plan,
    })
}

impl Visitor {
    pub(in super::super) fn case_offset(&self) -> i32 {
        self.case
    }

    pub(in super::super) fn emit(&self, a: &mut X64Asm<'_>, miss: Label) -> Option<()> {
        // Every guard precedes the only visible effect. A budget exit
        // therefore resumes at the visitor with no call ticks spent.
        guard_stack_space(a, miss, 3, self.regs);
        a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 3);
        a.jcc(Cc::Be, miss);
        a.mov_rm64(SCR0, R_VM, VM_OFF_MOD_STRINGS as i32);
        a.mov_rm32(SCR1, SCR0, self.case);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, miss);
        a.mov_ri64(SCR2, VAL_PTAG_STRING);
        a.or_rr(SCR1, SCR2);
        a.mov_rm64(SCR0, REGS, offset(self.args[1]));
        call_vm_stub(a, JitStubId::StrictEq, Gpr::Rdi);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.mov_rm64(SCR0, REGS, offset(self.callee));
        guard_closure(a, self.id, miss);
        let mut frame = Inline {
            miss,
            closure: (REGS, offset(self.callee)),
            numeric: false,
        };
        load_small_upval(a, self.capture, Some(frame));
        captured_function(a, self.writer, true, miss);
        // Keep the live writer in an inline local above the outgoing
        // argument area. No guard or call here can collect.
        const {
            assert!(INLINE_REGS >= 9);
        }
        frame.closure = (Gpr::Rsp, 64);
        a.mov_mr64(Gpr::Rsp, 64, SCR0);
        emit(a, &self.plan, self.args, Some(frame), miss, miss)?;
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        no_match::charge_miss(a, self.args[2]);
        a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        a.sub_ri32(SCR0, 3);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
        a.mov_mr64(REGS, offset(self.dst), SCR0);
        Some(())
    }
}

#[test]
fn push_after_search_checks_both_methods_and_live_captures() {
    use super::super::tests::run_probing;
    let src = r#"
        function make(rx) {
            function clean(s) {
                if (typeof s === "number") return "" + s;
                s = "" + s;
                const m = rx[0].exec(s);
                if (m) return "at " + m.index;
                return s;
            }
            return function append(out, name, value) {
                if (typeof value !== "boolean")
                    out.push("[", name, ":", clean(value), "]");
            };
        }
        let tests = [/[<>&]/], out = [], count = 0;
        const append = make(tests), other = make([/[A-Z]/]);
        for (let i=0; i<28; ++i) append(out, "k", "word");
        other(out, "key", "xY");
        append(out, "k", "left&right");
        append(out, "k", "界");
        append(out, "k", 27);
        print(out.length, out.slice(-20).join("/"));

        const push = out.push;
        Object.defineProperty(out, "push", {configurable:true, get(){++count;return push;}});
        append(out,"ok","next");
        delete out.push;
        tests[0] = { exec(){++count;out.push=()=>{count+=100;};return null;} };
        append(out,"ok","x");
        append(out,"other","y");
        print(count,out.length,out.slice(-10).join("/"));
    "#;
    let writer = |op| matches!(op, Op::Call { argc: 5, .. });
    let probe = std::env::var_os("IBEX_JIT_NO_TEXT_TEST")
        .is_none()
        .then_some(writer as fn(Op) -> bool);
    let mutable = src
        .replace(
            "return function append",
            "rx.set = f => { clean = f; }; return function append",
        )
        .replace(
            "const push = out.push;",
            r#"tests.set(s => "new" + s); append(out, "k", "word"); print(out.pop(), out.pop());
               const push = out.push;"#,
        );
    for source in [src, mutable.as_str()] {
        for step in [1, 7, 17, u64::MAX] {
            let expected = run_probing(source, step, false, false, None);
            for stress in [false, true] {
                assert_eq!(expected, run_probing(source, step, true, stress, probe));
            }
        }
    }
}
