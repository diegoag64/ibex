//! @ref LLP 0032.003#2.3 — specialize the dense array arm of a for-of
//! loop through a short string callback. Every exit names the first
//! instruction that still needs to run.
use super::*;

pub(super) fn compile(
    mut b: Baseline<'_>,
    id: u32,
    callback: Target,
    code: &[DecodedInst],
    pc: usize,
) -> Option<Region> {
    let [get, ret] = callback.body.as_slice() else {
        return None;
    };
    let Op::CallProp0 {
        dst: res,
        obj: 0,
        atom,
        ic,
    } = get.op
    else {
        return None;
    };
    // Both helpers return a primitive string on success. A miss can
    // replay the callback without repeating JS or an allocation.
    let bid = match b.view.string_to_rust(u32::from(atom))?.as_str() {
        "toLowerCase" => BuiltinId::StringToLower,
        "trim" => BuiltinId::StringTrim,
        _ => return None,
    };
    if ret.op != Op::Ret(res) || std::env::var_os("IBEX_JIT_NO_STRING_CALLBACK").is_some() {
        return None;
    }
    let pos = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    let (callee, arg, dst, argc) = match code[pos].op {
        Op::Call1 { callee, a0, dst } => (callee, a0, dst, 1),
        Op::Call2 {
            callee, a0, dst, ..
        } => (callee, a0, dst, 2),
        _ => return None,
    };
    // In f(normalize(x)), the global lookup of f can sit between
    // binding x and invoking normalize. Keep that lookup in order.
    let before = code.get(pos.checked_sub(1)?)?;
    let global = matches!(before.op, Op::GetGlobalById { .. });
    let first = code.get(pos.checked_sub(1 + usize::from(global))?)?;
    let Op::Mov { dst: r, src: item } = first.op else {
        return None;
    };
    if arg != r {
        return None;
    }

    // The compiler splits array iteration from general iterator steps.
    // Follow only the forward path to the common callback argument move.
    let i = code[..pos]
        .iter()
        .rposition(|d| matches!(d.op, Op::GetLength { .. }))?;
    let load = &code[i];
    let Op::GetLength { dst: len, obj } = load.op else {
        return None;
    };
    let (head, index, access, guards) = match code.get(i + 1)?.op {
        Op::JLessN {
            a: index,
            b,
            target,
        } if b == len => {
            let head = &code[i.checked_sub(1)?];
            let Op::JFalse { cond, .. } = head.op else {
                return None;
            };
            let [access, add, jump, ..] = code.get(i + 3..)? else {
                return None;
            };
            let Op::AddN { dst, a, b: one } = add.op else {
                return None;
            };
            if target != access.pc
                || jump.op != (Op::Jmp { target: first.pc })
                || first.pc <= jump.pc
                || (dst, a) != (index, index)
                || [item, len].contains(&one)
                || !code[pos..].iter().any(
                    |d| matches!(d.op, Op::Jmp {target}|Op::Jmp32 {target} if target == head.pc),
                )
            {
                return None;
            }
            (head, index, access, Some((cond, one)))
        }
        Op::JLeN {
            a,
            b: index,
            target,
        } if a == len && target > first.pc => {
            let [access, add, bind, ..] = code.get(i + 2..)? else {
                return None;
            };
            if bind.pc != first.pc
                || add.op
                    != (Op::AddI8N {
                        dst: index,
                        src: index,
                        imm: 1,
                    })
                || !code[pos..]
                    .iter()
                    .any(|d| matches!(d.op, Op::JTrue {target,..} if target == load.pc))
            {
                return None;
            }
            (load, index, access, None)
        }
        _ => return None,
    };
    if head.pc == 0
        || access.op
            != (Op::GetByVal {
                dst: item,
                obj,
                key: index,
            })
        || [obj, index].contains(&len)
        || index == item
    {
        return None;
    }

    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let miss = resume_at(&mut a, b.done, head.pc);
    // With a split latch, dispatch has already taken the fast edge and
    // the increment is immediate. The old header still needs both guards.
    if let Some((cond, one)) = guards {
        for (reg, bits) in [(cond, VAL_ETAG_TRUE), (one, 1.0f64.to_bits())] {
            a.mov_rm64(SCR0, REGS, offset(reg));
            a.mov_ri64(SCR1, bits);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::Ne, miss);
        }
    }
    guard_range(&mut a, index, obj, miss);
    a.cmp32_rr(INDEX, LIMIT);
    a.jcc(Cc::Ae, miss);
    values(&mut a, LIMIT, SCR2, miss);
    a.mov_rm32_sib(SCR0, SCR2, INDEX, 4, 0);
    unpack(&mut a, miss);

    // Publish in bytecode order. A hole missed before these stores.
    // A changed callback resumes after the increment with its argument.
    a.cvtsi2sd_r32(F_SCR0, LIMIT);
    a.movsd_mr(REGS, offset(len), F_SCR0);
    a.mov_mr64(REGS, offset(item), SCR0);
    a.add_ri32(INDEX, 1);
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.movsd_mr(REGS, offset(index), F_SCR0);
    a.mov_mr64(REGS, offset(arg), SCR0);
    if let Op::GetGlobalById { dst, ic, .. } = before.op {
        let slow = resume_at(&mut a, b.done, before.pc);
        forward::ObjectSlot::own(b.vm, b.module, id, ic)?.global(&mut a, slow);
        a.mov_mr64(REGS, offset(dst), SCR0);
    }
    let retry = resume_at(&mut a, b.done, pc);
    a.mov_rm64(SCR0, REGS, offset(callee));
    guard_closure(&mut a, callback.id, retry);
    guard_call_stack(&mut a, retry, i32::from(callback.regs).max(argc));
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::Be, retry);
    a.mov_rm64(Gpr::Rdx, REGS, offset(arg));
    data_property(&mut a, callback.id, atom, ic, false, retry)?;
    map_scan::native(&mut a, bid, arg, &[], retry);
    a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.mov_mr64(REGS, offset(dst), SCR0);

    let rest = code.get(pos + 1..)?;
    let next =
        array_test(&mut a, b.done, b.vm, b.module, id, dst, rest).unwrap_or(rest.first()?.pc);
    a.mov_ri32(SCR0, next as i32);
    a.jmp(b.done);
    Some((head.pc as u32, b.finish(id)?))
}

// A string cannot be an array. Check both the global and its current
// method before replacing the intrinsic call and its forward branch.
fn array_test(
    a: &mut X64Asm<'_>,
    done: Label,
    vm: &Vm,
    module: u32,
    id: u32,
    result: u8,
    rest: &[DecodedInst],
) -> Option<usize> {
    let [global, copy, call, branch, ..] = rest else {
        return None;
    };
    let Op::GetGlobalById { dst: g, ic: gi, .. } = global.op else {
        return None;
    };
    let Op::Mov { dst: arg, src } = copy.op else {
        return None;
    };
    let Op::CallProp1 {
        dst,
        obj,
        ic: mi,
        a0,
        ..
    } = call.op
    else {
        return None;
    };
    let Op::JFalse { cond, target } = branch.op else {
        return None;
    };
    if src != result
        || g == result
        || arg == g
        || obj != g
        || a0 != arg
        || dst != cond
        || target <= branch.pc
    {
        return None;
    }
    let gl = forward::ObjectSlot::own(vm, module, id, gi)?;
    let method = forward::ObjectSlot::own(vm, module, id, mi)?;
    let slow = resume_at(a, done, global.pc);
    gl.global(a, slow);
    a.mov_mr64(REGS, offset(g), SCR0);
    a.mov_rm64(SCR1, REGS, offset(result));
    a.mov_mr64(REGS, offset(arg), SCR1);
    let slow = resume_at(a, done, call.pc);
    method.static_method(a, slow);
    guard_native_fn(a, BuiltinId::ArrayIsArray as u32, slow);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.mov_mr64(REGS, offset(dst), SCR0);
    Some(target)
}

#[test]
fn string_callbacks_keep_the_index_across_fallbacks() {
    super::super::tests::compare(
        r#"
          function normalize(x) { return x.toLowerCase(); }
          function scan(tokens,pick) {
            for(const word of tokens) {
              const part = pick(word,tokens);
              if (Array.isArray(part)) print("array");
              else print(part);
            }
          }
          for(let n=0;n<6;n++) scan(["abc","ABC","İI","","çé"],normalize);
          scan(["a","b"], x=>[x]);
          let gets=0;
          scan(["A",{get toLowerCase(){gets++;return () => "ok";}}],normalize);
          print(gets);
          const arr = ["not used"];
          arr[Symbol.iterator]=function(){return ["Y","Z"][Symbol.iterator]();};
          scan(arr,normalize);
          const native = String.prototype.toLowerCase;
          String.prototype.toLowerCase=function(){return "different";};
          scan(["hello","world"],normalize);
          String.prototype.toLowerCase=native;
          Array.isArray = () => true;
          scan(["hello","world"],normalize);
        "#,
        false,
    );
}

#[test]
fn trim_resumes_on_a_hole_and_a_throwing_getter() {
    super::super::tests::compare(
        r#"
          function clean(x) { return x.trim(); }
          function visit(tokens, f) {
            try {
              for(const x of tokens) print(f(x));
            } catch(e) { print("caught"); }
          }
          for(let i=0;i<5;i++) visit([" A ", "b "," "],clean);
          visit(["first",,"last"],clean);
          visit(["before",{get trim(){print("getter");throw "stop";}}],clean);
        "#,
        false,
    );
}

#[test]
fn short_and_long_array_backedges_charge_once_and_enter_the_region() {
    // At the last element, entry at GetLength misses on exhaustion.
    // Eight consecutive misses retire the region only if dispatch enters
    // it. Keep the extra bytecode off the executed path of the long loop.
    for padding in [0, 40] {
        let source = format!(
            r#"
            function clean(x) {{ return x.trim(); }}
            function visit(items, f) {{
                for (const x of items) {{
                    const y = f(x, items);
                    if (y === "extra") {{ {} }}
                    print(y);
                }}
            }}
            visit([" a ", " b ", " c ", " d "], clean);
            {}
            "#,
            "print(y);".repeat(padding),
            "visit([' z '], clean);".repeat(12),
        );
        super::super::tests::compare(&source, true);
    }
}
