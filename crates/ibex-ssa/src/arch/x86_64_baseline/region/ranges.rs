//! @ref LLP 0032.003#2.3 — classify byte-sized code units in a counted scan.
use super::*;

#[derive(Clone, Copy)]
enum Input {
    Unknown,
    Number(i32),
    Bool(bool),
}

// Evaluate the verified predicate over the entire input domain. All
// operations must be pure and every executed jump must go forward.
fn accepts(code: &[DecodedInst], unit: i32) -> Option<bool> {
    use Op::*;
    let mut regs = [Input::Unknown; INLINE_REGS as usize];
    regs[0] = Input::Number(unit);
    let mut i = 0;
    while let Some(d) = code.get(i) {
        i += 1;
        let number = |r: u8| match *regs.get(r as usize)? {
            Input::Number(x) => Some(x),
            _ => None,
        };
        let boolean = |r: u8| match *regs.get(r as usize)? {
            Input::Bool(x) => Some(x),
            _ => None,
        };
        let (dst, val) = match d.op {
            LoadI8 { dst, imm } => (dst, Input::Number(i32::from(imm))),
            Ge { dst, a, b } => (dst, Input::Bool(number(a)? >= number(b)?)),
            Le { dst, a, b } => (dst, Input::Bool(number(a)? <= number(b)?)),
            StrictEq { dst, a, b } => (dst, Input::Bool(number(a)? == number(b)?)),
            JTrue { cond, target } | JFalse { cond, target } if target > d.pc => {
                if boolean(cond)? == matches!(d.op, JTrue { .. }) {
                    i = code.binary_search_by_key(&target, |x| x.pc).ok()?;
                }
                continue;
            }
            Ret(r) => return boolean(r),
            _ => return None,
        };
        *regs.get_mut(dst as usize)? = val;
    }
    None
}

// @ref LLP 0032.003#2.3 — the compiler can move a copied binding into
// the outgoing frame. This only predicts the closure, the call guards it.
pub(in super::super) fn target(
    vm: &Vm,
    module: u32,
    id: u32,
    prefix: &[DecodedInst],
    callee: u8,
) -> Option<u32> {
    let fp = crate::snapshot::compiling_frame(vm, module, id)?;
    let mut source = callee;
    let mut element = None;
    for d in prefix.iter().rev() {
        let idx = match d.op {
            Op::Mov { dst, src } if dst == source => {
                source = src;
                continue;
            }
            Op::GetByIdx { dst, obj, idx } if dst == source && element.is_none() => {
                source = obj;
                element = Some(idx);
                continue;
            }
            Op::GetUpval { dst, idx } if dst == source => idx,
            Op::GetUpvals { dst, start, count } if source >= dst && source - dst < count => {
                start.checked_add(source - dst)?
            }
            _ => continue,
        };
        let sv = forward::sample_upval(vm, module, fp.closure, idx)?;
        let mut v = vm.unpack_small_value(sv);
        if let Some(n) = element {
            let ptr = ibex_vm::array_generic::is_array_cell(vm, v)?;
            v = ibex_vm::array::array_get(vm, ptr, n as usize);
        }
        return Some(forward::closure(vm, module, v)?.header.extra);
    }
    None
}

pub(super) fn compile(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Region> {
    use Op::*;
    let start = code.windows(3).position(|w| {
        matches!(w[0].op, CallProp1 { .. })
            && matches!(w[1].op, Call1 { .. })
            && matches!(w[2].op, JFalse { .. })
    })?;
    let [read, call, test, tail @ ..] = code.get(start..)? else {
        return None;
    };
    let CallProp1 {
        obj: source,
        dst: unit,
        a0: index,
        atom,
        ic,
    } = read.op
    else {
        return None;
    };
    let Call1 {
        dst: result,
        callee,
        a0,
    } = call.op
    else {
        return None;
    };
    let n = if matches!(tail.first()?.op, Mov { .. }) { 3 } else { 1 };
    let step = append::unit_step(tail.get(..n)?, index)?;
    let [back, exit, check, ..] = tail.get(n..)? else {
        return None;
    };
    let JLess {
        a,
        b: limit,
        target: head,
    } = check.op
    else {
        return None;
    };
    if a0 != unit
        || a != index
        || head != read.pc
        || test.op
            != (JFalse {
                cond: result,
                target: exit.pc,
            })
        || back.op != (Jmp { target: check.pc })
        || std::env::var_os("IBEX_JIT_NO_UNIT_PREDICATE").is_some()
    {
        return None;
    }
    let mut used = RegSet::EMPTY;
    for r in [source, callee, unit, result, index, limit].into_iter().chain(step.temps().into_iter().flatten()) {
        used.insert(r);
    }
    if used.len() != 6 + step.temps().map_or(0, |_| 2) {
        return None;
    }
    let child = target(vm, module, id, &code[..start], callee)?;
    let (slots, body) = verified_leaf(vm, module, child)?;
    let view = vm.modules.get(module as usize)?.view();
    if view.function_meta(child)?.num_params != 1 {
        return None;
    }
    let mut spans = Vec::new();
    let mut first = None;
    for v in 0..=256 {
        if v < 256 && accepts(&body, v)? {
            first.get_or_insert(v);
        } else if let Some(start) = first.take() {
            spans.push((start, v - 1));
        }
    }
    if !(1..=8).contains(&spans.len()) {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let miss = resume_at(&mut a, b.done, read.pc);
    let stop = resume_at(&mut a, b.done, exit.pc);
    let refill = resume_at(&mut a, b.done, check.pc);
    let end = resume_at(&mut a, b.done, check.pc + check.len);
    guard_call_stack(&mut a, miss, i32::from(slots));
    a.mov_rm64(SCR0, REGS, offset(callee));
    guard_closure(&mut a, child, miss);
    ascii::guard_char_code_at(&mut a, id, atom, ic, (REGS, offset(source)), miss)?;
    delimiters::one_byte(&mut a, limit, index, miss);
    a.cmp32_rr(INDEX, Gpr::R9);
    a.jcc(Cc::Ae, miss);
    let loop_head = a.buf.new_label();
    let matched = a.buf.new_label();
    a.buf.bind(loop_head);
    // A refill here can re-read the code unit. No user code has run.
    charge_backedge(&mut a, miss);
    a.movzx_rm8_sib(SCR0, Gpr::R10, INDEX, 1, 0);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR1, F_SCR0);
    a.mov_mr64(REGS, offset(unit), SCR1);
    for (lo, hi) in spans {
        if lo == hi {
            a.cmp32_ri(SCR0, lo);
            a.jcc(Cc::E, matched);
        } else {
            a.mov32_rr(SCR1, SCR0);
            a.sub_ri32(SCR1, lo);
            a.cmp32_ri(SCR1, hi - lo);
            a.jcc(Cc::Be, matched);
        }
    }
    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
    a.mov_mr64(REGS, offset(result), SCR1);
    a.jmp(stop);
    a.buf.bind(matched);
    a.mov_ri64(SCR1, VAL_ETAG_TRUE);
    a.mov_mr64(REGS, offset(result), SCR1);
    step.save(&mut a, index);
    a.add_ri32(INDEX, 1);
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(REGS, offset(index), SCR0);
    a.cmp32_rr(INDEX, Gpr::R9);
    a.jcc(Cc::Ae, end);
    charge_backedge(&mut a, refill);
    a.jmp(loop_head);
    Some((read.pc as u32, b.finish(id)?))
}

#[test]
fn scans_charge_predicates_and_jumps_separately() {
    let warm = r#"
        function word(c) {
            return c>=97&&c<=122 || c>=65&&c<=90 || c>=48&&c<=57 || c===95;
        }
        function finish(s,start,i,a,b) { return [s,start,i,a,b].length+i; }
        function make(tests) {
            return function scan(s,start) {
                const accept=tests[0],n=s.length;
                let i=start+1;
                while(i<n) {
                    const unit=s.charCodeAt(i);
                    if(accept(unit)) { i++; }else{ break; }
                }
                return finish(s,start,i,0,s.slice(start,i));
            }
        }
        const tests=[word],scan=make(tests);
        for(let k=0;k<8;k++)print(scan("Abc_79!",0));
    "#;
    for tail in [
        r#"print(scan("Abc",0),scan("aéz",0),scan("aλ",0),scan("A_",0));"#,
        r#"tests[0]=x=>{print(x);return x!==95}; print(scan("abc_d",0));"#,
        r#"Object.defineProperty(String.prototype,"charCodeAt",
            {get(){print("method");return ()=>33}});
            print(scan("abc",0));"#,
        r#"tests[0]=()=>{throw 1}; try{scan("abc",0)}catch(e){print(e)}"#,
    ] {
        super::tests::compare(&format!("{warm}{tail}"), false);
    }
}
