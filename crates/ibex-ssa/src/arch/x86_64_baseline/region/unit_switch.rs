//! @ref LLP 0032.003#2.3 — resolve forward numeric switch trees over one-byte code units.
use super::*;
use ibex_bc::spec::{TYPEOF_TAG_NEGATE, TYPEOF_TAG_NUMBER};

// An accepted tree can change only the comparison register. Keep its final
// signed immediate beside the first unhandled bytecode PC in the table.
fn classify(code: &[DecodedInst], x: i32, arg: u8, literal: u8) -> Option<u32> {
    use Op::*;
    let mut at = 0;
    let mut value = None;
    for _ in 0..64 {
        let d = code.get(at)?;
        at += 1;
        let taken = match d.op {
            LoadI8 { dst, imm } if dst == literal => {
                value = Some(imm);
                continue;
            }
            JStrictEq { a, b, target } if a == arg && b == literal => {
                (x == i32::from(value?), target)
            }
            JLessN { a, b, target } if a == arg && b == literal => (x < i32::from(value?), target),
            JStrictEqI8 { a, imm, target } if a == arg => (x == i32::from(imm), target),
            Jmp { target } | Jmp32 { target } => (true, target),
            _ => {
                let pc = u32::try_from(d.pc).ok()?;
                if pc >= 1 << 24 {
                    return None;
                }
                return Some((pc << 8) | ((i32::from(value?) + 128) as u32));
            }
        };
        if taken.1 <= d.pc {
            return None;
        }
        if taken.0 {
            at = code.binary_search_by_key(&taken.1, |i| i.pc).ok()?;
        }
    }
    None
}

pub(super) fn compile(vm: &Vm, module: u32, id: u32, code: &[DecodedInst]) -> Option<Region> {
    use Op::*;
    let (end, back) = code
        .iter()
        .enumerate()
        .find(|(_, d)| matches!(d.op, JLess { target, .. } if target < d.pc))?;
    let JLess {
        a: index,
        b: limit,
        target,
    } = back.op
    else {
        return None;
    };
    let begin = code.binary_search_by_key(&target, |d| d.pc).ok()?;
    let [read, copy, ty, nan, first, ..] = code.get(begin..end)? else {
        return None;
    };
    let CallProp1 {
        obj: source,
        dst: unit,
        a0,
        ic,
        atom,
    } = read.op
    else {
        return None;
    };
    let Mov { dst: arg, src } = copy.op else {
        return None;
    };
    let LoadI8 { dst: literal, .. } = first.op else {
        return None;
    };
    if a0 != index
        || src != unit
        || !matches!(ty.op, JTypeOf { src, tag, .. } if src == arg && tag == (TYPEOF_TAG_NEGATE | TYPEOF_TAG_NUMBER))
        || !matches!(nan.op, JStrictNeq { a, b, .. } if a == arg && b == arg)
        || std::env::var_os("IBEX_JIT_NO_UNIT_SWITCH").is_some()
    {
        return None;
    }
    let mut used = RegSet::EMPTY;
    for r in [source, unit, index, limit, arg, literal] {
        if used.contains(r) {
            return None;
        }
        used.insert(r);
    }
    let tree = &code[begin + 4..];
    if tree
        .iter()
        .take(48)
        .filter(|d| matches!(d.op, JStrictEq { .. } | JStrictEqI8 { .. }))
        .count()
        < 6
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let miss = resume_at(&mut a, b.done, read.pc);
    ascii::guard_char_code_at(&mut a, id, atom, ic, (REGS, offset(source)), miss)?;
    delimiters::one_byte(&mut a, limit, index, miss);
    a.cmp32_rr(INDEX, Gpr::R9);
    a.jcc(Cc::Ae, miss);
    let table = a.buf.new_label();
    a.buf.set_section(Section::Far);
    a.buf.bind(table);
    for x in 0..256 {
        a.buf.emit_u32(classify(tree, x, arg, literal)?);
    }
    a.buf.set_section(Section::Hot);
    a.movzx_rm8_sib(SCR0, Gpr::R10, INDEX, 1, 0);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR1, F_SCR0);
    a.mov_mr64(REGS, offset(unit), SCR1);
    a.mov_mr64(REGS, offset(arg), SCR1);
    a.lea_rip_label(SCR1, table);
    a.mov_rm32_sib(SCR0, SCR1, SCR0, 4, 0);
    a.mov32_rr(SCR1, SCR0);
    a.shr32_imm(SCR0, 8);
    a.and32_ri(SCR1, 255);
    a.sub_ri32(SCR1, 128);
    a.cvtsi2sd_r32(F_SCR0, SCR1);
    a.movq_gpr_xmm(SCR1, F_SCR0);
    a.mov_mr64(REGS, offset(literal), SCR1);
    Some((read.pc as u32, b.finish(id)?))
}

#[test]
fn switch_reads_each_arm_and_replays_changed_methods() {
    let mut cases = String::new();
    for unit in [
        10, 13, 33, 37, 38, 40, 41, 46, 58, 61, 64, 91, 93, 123, 124, 125,
    ] {
        cases.push_str(&format!("case {unit}: return emit('{unit}:'+i);\n"));
    }
    let script = r#"
        function classify(s, i, emit) {
            const n = s.length;
            while (i < n) {
                const c = s.charCodeAt(i);
                switch (c) {
                    case 9: case 32: case 44: i++; continue;
                    CASES
                }
                return c;
            }
            return -i;
        }
        const id = x => x;
        for (let i=0; i<6; i++) print(classify(" ,  @",0,id));
        for (const x of "\n\r!%&().:=@[]{|} 0éλ") print(classify(" ,"+x,0,id));
        print(classify("",0,id), classify("A!",0.5,id));
        Object.defineProperty(String.prototype,"charCodeAt", {
            get() { print("method"); return () => 37; }
        });
        print(classify("xyz",0,id));
    "#;
    super::tests::compare(&script.replace("CASES", &cases), false);
}
