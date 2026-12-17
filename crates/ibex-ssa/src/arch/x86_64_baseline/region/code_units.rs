//! @ref LLP 0032.003#2.3 — collect one-byte code units into a string.
use super::*;

pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    code.len() >= 16
        && code.iter().take(5).any(|d| matches!(d.op, Op::NewArrayWithBuffer { .. }))
        && code.iter().rev().take(8).any(|d| {
            matches!(d.op, Op::CallBuiltin { bid, argc: 2, .. } if bid == BuiltinId::ArrayAppendIterable as u16)
        })
}

#[derive(Clone, Copy)]
struct Site {
    atom: u16,
    ic: u8,
}
struct Collect {
    source: u8,
    start: u8,
    count: u8,
    limit: Option<(u8, bool)>,
    ascii: bool,
    push: u8,
    global: Site,
    method: Site,
    apply: Option<Site>,
}

fn unique(regs: &[u8]) -> bool {
    let mut set = RegSet::EMPTY;
    for &r in regs {
        set.insert(r)
    }
    set.len() == regs.len()
}

fn select(view: &ModuleView<'_>, meta: &FunctionMeta, code: &[DecodedInst]) -> Option<Collect> {
    use Op::*;
    let mut input = code;
    let mut limit_cell = false;
    let limit = if let [get, load, rest @ ..] = input
        && let GetUpval { dst, idx } = get.op
    {
        limit_cell = load.op == (LoadCell { dst, cell: dst });
        input = if limit_cell { rest } else { &input[1..] };
        Some((dst, idx))
    } else {
        None
    };
    let [init, bound, array, rest @ ..] = input else {
        return None;
    };
    let Mov { dst: i, src: start } = init.op else {
        return None;
    };
    let Add {
        dst: end,
        a,
        b: count,
    } = bound.op
    else {
        return None;
    };
    let NewArrayWithBuffer { dst: out, tid } = array.op else {
        return None;
    };
    if a != i || !view.arr_template(tid)?.is_empty() {
        return None;
    }
    let (acc, rest) = if let [load, rest @ ..] = rest
        && let LoadStr { dst, sid } = load.op
        && view.string_to_rust(sid)?.is_empty()
    {
        (Some(dst), rest)
    } else {
        (None, rest)
    };
    let [jump, convert, rest @ ..] = rest else {
        return None;
    };
    let Jmp { target: head } = jump.op else {
        return None;
    };
    // @ref LLP 0032.009#15 — preserve the old numeric key for the load.
    // The pair of IncDec instructions needs no temporary for the one.
    let (t, scratch, read, mut_body) = match convert.op {
        IncDec {
            dst: t,
            old,
            delta: 0,
        } if old == i => {
            let [step, read, body @ ..] = rest else {
                return None;
            };
            if step.op
                != (IncDec {
                    dst: i,
                    old: t,
                    delta: 1,
                })
            {
                return None;
            }
            (t, None, read, body)
        }
        Neg { dst: t, src } if src == i => {
            let [positive, one, step, read, body @ ..] = rest else {
                return None;
            };
            let u = t.checked_add(1)?;
            if positive.op != (Neg { dst: t, src: t })
                || one.op != (LoadI8 { dst: u, imm: 1 })
                || step.op
                    != (CallBuiltin {
                        dst: i,
                        bid: C_BID_BIGINT_STEP,
                        base: t,
                        argc: 2,
                    })
            {
                return None;
            }
            (t, Some(u), read, body)
        }
        _ => return None,
    };
    let GetByVal {
        dst: unit,
        obj: source,
        key,
    } = read.op
    else {
        return None;
    };
    let mut live = vec![source, start, count, i, end, out];
    if let Some((r, _)) = limit {
        live.push(r);
    }
    if let Some(r) = acc {
        live.push(r);
    }
    if !unique(&live)
        || [source, start, count]
            .iter()
            .any(|r| u16::from(*r) >= meta.num_params)
        || key != t
        || scratch.is_some_and(|r| live.contains(&r))
        || [t, unit].iter().any(|r| live.contains(r))
    {
        return None;
    }
    // Trace only the path that appends the input unit unmodified. Any
    // high-bit input can replay the original arbitrary conversion instead.
    let mut body = mut_body;
    let mut ascii = false;
    if let [mask, test, rest @ ..] = body
        && let BitAndU16N { dst, src, imm: 128 } = mask.op
        && !live.contains(&dst)
        && dst != unit
        && src == unit
        && matches!(test.op, JStrictNeqI8 { a, imm: 0, .. } if a == dst)
    {
        ascii = true;
        body = rest;
    }
    let [append, rest @ ..] = body else {
        return None;
    };
    let CallProp1 {
        dst,
        obj,
        a0,
        ic: push,
        atom,
    } = append.op
    else {
        return None;
    };
    if obj != out
        || a0 != unit
        || live.contains(&dst)
        || view.string_to_rust(atom.into())? != "push"
    {
        return None;
    }
    let at = |pc| code.get(code.binary_search_by_key(&pc, |d| d.pc).ok()?..);
    let mut tail = rest;
    if let [d, ..] = rest
        && let Jmp { target } = d.op
        && target > d.pc
    {
        tail = at(target)?;
    }
    if let Some((r, _)) = limit {
        let [len, rest @ ..] = tail else {
            return None;
        };
        let GetLength { dst: n, obj } = len.op else {
            return None;
        };
        // The bound may be copied directly, or loaded from its cell
        // either before the loop or at the comparison.
        let (r, check) = if !limit_cell
            && let [load, tail @ ..] = rest
            && let LoadCell { dst, cell } = load.op
        {
            limit_cell = true;
            if cell != r || dst == n || live.contains(&dst) {
                return None;
            }
            (dst, tail)
        } else {
            (r, rest)
        };
        let [test, branch, ..] = check else {
            return None;
        };
        if obj != out || live.contains(&n) || branch.pc >= head {
            return None;
        }
        match test.op {
            Ge { dst, a, b }
                if a == n
                    && b == r
                    && !live.contains(&dst)
                    && branch.op
                        == (JFalse {
                            cond: dst,
                            target: head,
                        }) => {}
            JLeN { a, b, .. } if a == r && b == n && branch.op == (Jmp { target: head }) => {}
            _ => return None,
        }
        tail = at(head)?;
    }
    let [check, rest @ ..] = tail else {
        return None;
    };
    if check.pc != head
        || check.op
            != (JLess {
                a: i,
                b: end,
                target: convert.pc,
            })
    {
        return None;
    }
    let finish = if let Some(acc) = acc {
        let [length, zero, test, _, rest @ ..] = rest else {
            return None;
        };
        let GetLength { dst: n, obj } = length.op else {
            return None;
        };
        let LoadZero(z) = zero.op else { return None };
        if obj != out
            || !unique(&[out, acc, n, z])
            || test.op
                != (JLessN {
                    a: z,
                    b: n,
                    target: rest.first()?.pc,
                })
        {
            return None;
        }
        rest
    } else {
        rest
    };
    let [global, get, create, copy, append, tail @ ..] = finish else {
        return None;
    };
    let GetGlobalById { dst: g, atom, ic } = global.op else {
        return None;
    };
    let global = Site { atom, ic };
    let GetById {
        dst: f,
        obj,
        atom,
        ic,
    } = get.op
    else {
        return None;
    };
    let method_site = Site { atom, ic };
    let NewArray { dst: args, cap: 0 } = create.op else {
        return None;
    };
    let CallBuiltin {
        dst: s,
        bid,
        base,
        argc: 2,
    } = append.op
    else {
        return None;
    };
    let v = args.checked_add(1)?;
    if !unique(&[out, g, f, args, v])
        || obj != g
        || copy.op != (Mov { dst: v, src: out })
        || bid != BuiltinId::ArrayAppendIterable as u16
        || base != args
        || [g, f, args].contains(&s)
    {
        return None;
    }
    // @ref LLP 0032.003#2.3 — spread uses a private argument array.
    // Only the older lowering performs an observable .apply lookup.
    let (apply, res, end) = match tail {
        [call, end @ ..]
            if let CallBuiltin { dst, bid, base, argc: 3 } = call.op
                && bid == BuiltinId::ReflectApply as u16
                && base == f && f.checked_add(1) == Some(g) && g.checked_add(1) == Some(args) =>
        {
            (None, dst, end)
        }
        [method, call, end @ ..]
            if let GetById { dst: m, obj, atom, ic } = method.op
                && obj == f && ![g, f, args].contains(&m) && Some(m) != acc
                && let CallThis2 { dst, callee, this_r, a0, a1 } = call.op
                && (callee, this_r, a0, a1) == (m, f, g, args) =>
        {
            (Some(Site { atom, ic }), dst, end)
        }
        _ => return None,
    };
    match (acc, end) {
        (None, [ret]) if ret.op == Ret(res) => {}
        (Some(text), [add, ret])
            if ![out, g, f, args, v, s, res].contains(&text)
                && add.op
                    == (Add {
                        dst: text,
                        a: text,
                        b: res,
                    })
                && ret.op == Ret(text) => {}
        _ => return None,
    }
    Some(Collect {
        source,
        start,
        count,
        limit: limit.map(|(_, idx)| (idx, limit_cell)),
        ascii,
        push,
        global,
        method: method_site,
        apply,
    })
}

type Location = (Gpr, i32);

pub(super) struct Collector {
    plan: Collect,
    push: forward::ObjectSlot,
    id: u32,
}

pub(super) fn collector(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<Collector> {
    if !candidate(code)
        || meta.flags != 0
        || meta.exc_count != 0
        || std::env::var_os("IBEX_JIT_NO_CODE_UNITS").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let plan = select(&view, meta, code)?;
    let push = forward::ObjectSlot::prototype(vm, module, id, plan.push, BuiltinId::ArrayPush)?;
    Some(Collector { plan, push, id })
}

pub(in super::super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    let collector = collector(vm, module, id, meta, code)?;
    let view = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits = 2;
    collector.emit(
        &mut X64Asm::new(&mut b.buf),
        |reg| (REGS, offset(reg)),
        (R_FP, FP_OFF_CLOSURE as i32),
        0,
        miss,
        fuel,
    )?;
    b.finish(id)
}

impl Collector {
    pub(super) fn emit(
        self,
        a: &mut X64Asm<'_>,
        arg: impl Fn(u8) -> Location,
        closure: Location,
        ticks: i32,
        miss: Label,
        fuel: Label,
    ) -> Option<()> {
        let Self { plan, push, id } = self;
        a.mov_rm32(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32(SCR0, R_VM, VM_OFF_PROTO_EPOCH as i32);
        for off in [VM_OFF_ARRAY_PUSH_CLEAN_EPOCH, VM_OFF_FAST_ARRAY_VALID_EPOCH] {
            a.mov_rm32(SCR1, R_VM, off as i32);
            a.cmp32_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
        }
        a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
        push.read(a, miss);
        guard_native_fn(a, BuiltinId::ArrayPush as u32, miss);
        a.mov_rm32(Gpr::Rdx, R_VM, VM_OFF_GLOBAL_OBJ as i32);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(Gpr::Rdx, SCR1);
        data_property(a, id, plan.global.atom, plan.global.ic, true, miss)?;
        a.mov_rr(Gpr::Rdx, SCR0);
        data_property(a, id, plan.method.atom, plan.method.ic, false, miss)?;
        guard_native_fn(a, BuiltinId::StringFromCharCode as u32, miss);
        if let Some(apply) = plan.apply {
            a.mov_rr(Gpr::Rdx, SCR0);
            data_property(a, id, apply.atom, apply.ic, false, miss)?;
            guard_native_fn(a, BuiltinId::FunctionApply as u32, miss);
        } else {
            // @ref LLP 0019.003#35-large-argument-lists — the VM owns
            // the host stack check for a deeply nested Reflect.apply.
            let (depth, threshold) = Vm::SPREAD_STACK_GUARD;
            a.mov_rm64(SCR0, R_VM, core::mem::offset_of!(VmState, vm_ptr) as i32);
            a.test_rr(SCR0, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm32(SCR0, SCR0, depth as i32);
            a.cmp32_ri(SCR0, threshold as i32);
            a.jcc(Cc::Ae, miss);
        }
        byte_search::index_at(a, arg(plan.count), Gpr::R9, true, miss);
        a.cmp32_ri(Gpr::R9, 128);
        a.jcc(Cc::A, miss);
        if let Some((idx, cell)) = plan.limit {
            a.mov_rm32(SCR0, closure.0, closure.1);
            byte::captured_smi(a, idx, cell, miss);
            a.sar32_imm(SCR0, 3);
            a.cmp32_rr(SCR0, Gpr::R9);
            a.jcc(Cc::Le, miss);
        }
        byte_search::index_at(a, arg(plan.start), Gpr::Rcx, false, miss);
        let (base, disp) = arg(plan.source);
        a.mov_rm64(SCR0, base, disp);
        forward::untag_object(a, miss);
        byte_search::view(a, true, miss);
        a.lea_sib(Gpr::R8, SCR1, Gpr::Rcx, 1, 0);
        if plan.ascii {
            ascii::check_bytes(a, miss);
        }
        // @ref LLP 0001#8 — dispatch charges each taken loop backedge
        // against its slice. Native apply bills its arguments separately
        // against the reserve and increments the completed tick count.
        use ibex_vm::abi::VmState;
        const BASE: i32 = core::mem::offset_of!(VmState, reg_stack_base) as i32;
        const SPENT: i32 = core::mem::offset_of!(VmState, fuel_spent) as i32;
        a.mov_rm64(SCR0, R_VM, BASE);
        a.lea_sib(SCR0, SCR0, Gpr::R9, 8, 0);
        a.mov_rm64(SCR1, R_VM, VM_OFF_REG_STACK_END as i32);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        a.mov_rm32(Gpr::R10, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        if ticks > 0 {
            a.cmp32_ri(Gpr::R10, ticks);
            a.jcc(Cc::Be, fuel);
            a.sub_ri32(Gpr::R10, ticks);
        }
        a.cmp32_rr(Gpr::R10, Gpr::R9);
        a.jcc(Cc::Be, fuel);
        a.sub32_rr(Gpr::R10, Gpr::R9);
        a.mov_rm64(Gpr::Rcx, R_VM, VM_OFF_FUEL_REMAINING_U64 as i32);
        a.cmp_rr(Gpr::Rcx, Gpr::R9);
        a.jcc(Cc::B, fuel);
        a.mov_ri64(SCR0, u64::MAX);
        a.cmp_rr(Gpr::Rcx, SCR0);
        let unlimited = a.buf.new_label();
        a.jcc(Cc::E, unlimited);
        a.sub_rr(Gpr::Rcx, Gpr::R9);
        a.buf.bind(unlimited);
        a.mov_rm64(Gpr::Rdi, R_VM, SPENT);
        a.add_rr(Gpr::Rdi, Gpr::R9);
        a.jcc(Cc::B, fuel);
        a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
        a.lea(SCR0, Gpr::R9, 23);
        a.and32_ri(SCR0, !7u32);
        a.add_rr(SCR0, SCR1);
        a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
        a.cmp_rr(SCR0, SCR2);
        a.jcc(Cc::A, miss);
        a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR0);
        a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Gpr::R10);
        a.mov_mr64(R_VM, VM_OFF_FUEL_REMAINING_U64 as i32, Gpr::Rcx);
        a.mov_mr64(R_VM, SPENT, Gpr::Rdi);
        a.lea_sib(SCR2, R_CAGE, SCR1, 1, 0);
        a.mov_ri32(SCR0, CELL_STRING_INLINE as i32);
        a.mov_mr32(SCR2, 0, SCR0);
        a.mov_mr32(SCR2, 4, Gpr::R9);
        a.xor32_rr(SCR0, SCR0);
        a.mov_mr32(SCR2, 8, SCR0);
        a.mov_mr32(SCR2, 12, Gpr::R9);
        a.lea(Gpr::Rdi, SCR2, STR_INLINE_OFF_DATA as i32);
        ascii::copy_bytes(a);
        a.mov_ri64(SCR0, VAL_PTAG_STRING);
        a.or_rr(SCR0, SCR1);
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::tests::run_mode;
    use super::*;
    fn compare(src: &str) {
        for step in [1, 5, 11, 29, u64::MAX] {
            let run = |jit, stress| {
                run_mode(
                    src,
                    step,
                    jit,
                    stress,
                    |op| matches!(op, Op::CallBuiltin { bid, .. } if bid == BuiltinId::ArrayAppendIterable as u16),
                )
            };
            let expected = run(false, false);
            assert_eq!(expected, run(true, false), "step={step}");
            assert_eq!(expected, run(true, true), "step={step}, stress");
        }
    }

    #[test]
    fn collecting_bytes_rechecks_the_limit_and_the_non_ascii_path() {
        compare(
            r#"
            let batch=16;
            function decode(input, pos, len) {
                let i=pos;
                const end=i+len;
                const out=[];
                let text="";
                while(i<end) {
                    const x=input[i++];
                    if((x & 128)===0) out.push(x);
                    else out.push(32);
                    if(out.length>=batch) {
                        text+=String.fromCharCode(...out);
                        out.length=0;
                    }
                }
                if(out.length>0) text+=String.fromCharCode(...out);
                return text;
            }
            const bytes=new Uint8Array([99,3,72,101,108,108,111,255]).subarray(1);
            for(let k=0;k<5;k++)print(decode(bytes,1,5));
            print(decode(bytes,3,4),decode(bytes,0,0));
            batch=3;
            print(decode(bytes,1,5));
            batch={valueOf(){print("limit");return 2;}};
            print(decode(bytes,1,5));
        "#,
        )
    }

    #[test]
    fn eliminating_the_temporary_array_preserves_observable_lookups() {
        let warm = r#"
            function build(input, pos, len) {
                let i=pos;
                const end=i+len;
                const out=[];
                while(i<end) {
                    const x=input[i++];
                    out.push(x);
                }
                return String.fromCharCode(...out);
            }
            const bytes=new Uint8Array([99,72,0,233,10,255]);
            for(let k=0;k<5;k++)print(build(bytes,1,5));
        "#;
        for tail in [
            r#"print(build(bytes,-1,2),build(bytes,0.5,2),build(bytes,4,4),
               build(new Uint16Array([456,1234]),0,2));"#,
            r#"const old=String.fromCharCode;
               Object.defineProperty(String,"fromCharCode",{get(){ print("from");return old; }});
               print(build(bytes,1,3));"#,
            r#"String.fromCharCode.apply=function(_,a){print(a.length);return "changed";};
               print(build(bytes,1,3));"#,
            r#"Object.defineProperty(String.fromCharCode,"apply",{get(){throw "read apply";}});
               Reflect.apply=function(){throw "read Reflect.apply";};
               print(build(bytes,1,3));"#,
            r#"Array.prototype[Symbol.iterator]=function*(){ print("iter"); yield 87; };
               print(build(bytes,1,3));"#,
            r#"Array.prototype.push=function(x){this[this.length]=x+1;print(x);};
               print(build(bytes,1,3));"#,
        ] {
            compare(&format!("{warm}{tail}"));
        }
    }
}
