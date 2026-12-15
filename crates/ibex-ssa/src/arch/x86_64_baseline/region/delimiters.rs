//! @ref LLP 0032.003#2.3 — scan one-byte strings up to a matching code unit.
use super::*;

enum Test {
    Constant(i8),
    Register(u8),
}

pub(super) fn compile(vm: &Vm, module: u32, id: u32, body: &[DecodedInst]) -> Option<CompiledCode> {
    use Op::*;
    let [header, exit, read, .., last, back] = body else {
        return None;
    };
    let (JLess {
        a: index,
        b: limit,
        target,
    }
    | JLessN {
        a: index,
        b: limit,
        target,
    }) = header.op
    else {
        return None;
    };
    let CallProp1 {
        obj: source,
        a0,
        dst: unit,
        atom,
        ic,
    } = read.op
    else {
        return None;
    };
    let n = if matches!(last.op, CallBuiltin { .. }) { 3 } else { 1 };
    let start = body.len().checked_sub(n + 1)?;
    let step = append::unit_step(&body[start..body.len() - 1], index)?;
    let entry = body[start].pc;
    if target != read.pc
        || a0 != index
        || [source, index, limit].contains(&unit)
        || step.temps().is_some_and(|regs| regs.iter().any(|r| [source, index, limit].contains(r)))
        || source == index
        || index == limit
    {
        return None;
    }
    // Follow forward inequalities to the increment. A hit resumes at the
    // matching successor, with the read and comparisons complete.
    let mut at = 3;
    let mut tests = Vec::new();
    while body.get(at)?.pc != entry {
        let d = &body[at];
        let after = d.pc + d.len;
        let (test, pc, hit) = match d.op {
            JStrictEqI8 { a, imm, target } if a == unit && target > d.pc => {
                (Test::Constant(imm), after, target)
            }
            JStrictNeqI8 { a, imm, target } if a == unit => (Test::Constant(imm), target, after),
            JStrictNeq { a, b, target } if a == unit && b != unit => {
                (Test::Register(b), target, after)
            }
            _ => return None,
        };
        if pc <= d.pc || pc > entry || tests.len() >= 12 {
            return None;
        }
        tests.push((test, hit));
        at = body.binary_search_by_key(&pc, |d| d.pc).ok()?;
    }
    if tests.is_empty() || std::env::var_os("IBEX_JIT_NO_DELIMITER_SCAN").is_some() {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let mut a = X64Asm::new(&mut b.buf);
    let miss = resume_at(&mut a, b.done, header.pc);
    let end = resume_at(&mut a, b.done, exit.pc);
    let replay = resume_at(&mut a, b.done, body[3].pc);
    let fuel = resume_at(&mut a, b.done, back.pc);
    ascii::guard_char_code_at(&mut a, id, atom, ic, (REGS, offset(source)), miss)?;
    one_byte(&mut a, limit, index, miss);
    let head = a.buf.new_label();
    a.buf.bind(head);
    a.cmp32_rr(INDEX, Gpr::R9);
    a.jcc(Cc::Ae, end);
    a.movzx_rm8_sib(SCR0, Gpr::R10, INDEX, 1, 0);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR1, F_SCR0);
    a.mov_mr64(REGS, offset(unit), SCR1);
    for (test, pc) in tests {
        let hit = resume_at(&mut a, b.done, pc);
        match test {
            Test::Constant(v) => a.cmp32_ri(SCR0, i32::from(v)),
            Test::Register(r) => {
                a.mov_rm64(SCR2, REGS, offset(r));
                a.mov_ri64(SCR3, VAL_FIRST_TAG_BITS);
                a.cmp_rr(SCR2, SCR3);
                a.jcc(Cc::Ae, replay);
                a.movq_xmm_gpr(F_SCR1, SCR2);
                a.ucomisd(F_SCR0, F_SCR1);
                a.jcc(Cc::P, replay);
            }
        }
        a.jcc(Cc::E, hit);
    }
    // Preserve all intermediate writes, including aliases with the code
    // unit. On a refill the VM resumes at the still-uncharged jump.
    step.save(&mut a, index);
    a.add_ri32(INDEX, 1);
    a.cvtsi2sd_r32(F_SCR0, INDEX);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_mr64(REGS, offset(index), SCR0);
    charge_backedge(&mut a, fuel);
    a.jmp(head);
    b.finish(id)
}

pub(super) fn one_byte(a: &mut X64Asm<'_>, limit: u8, index: u8, miss: Label) {
    // The string stays rooted in its source register. No helper or
    // safepoint runs while the inline or external pointer is live.
    let ready = a.buf.new_label();
    a.mov_rm32_sib(Gpr::R9, R_CAGE, SCR0, 1, 4);
    a.lea_sib(Gpr::R10, R_CAGE, SCR0, 1, STR_INLINE_OFF_DATA as i32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::E, ready);
    a.cmp32_ri(SCR1, CELL_STRING_EXTERNAL as i32);
    a.jcc(Cc::Ne, miss);
    let len = core::mem::offset_of!(ibex_heap::cell::StringExternalCell, byte_len);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, len as i32);
    a.cmp32_rr(SCR1, Gpr::R9);
    a.jcc(Cc::B, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, STR_EXT_OFF_EPT as i32);
    crate::arch::x86_64_mem::ept_entry(a, ibex_heap::ept_core::EPT_KIND_STRING, miss);
    a.mov_rm32(SCR1, SCR0, 8);
    a.cmp32_rr(SCR1, Gpr::R9);
    a.jcc(Cc::B, miss);
    a.mov_rm64(Gpr::R10, SCR0, 0);
    a.test_rr(Gpr::R10, Gpr::R10);
    a.jcc(Cc::E, miss);
    a.buf.bind(ready);
    a.mov_rm64(SCR0, REGS, offset(limit));
    guard_index(a, miss);
    a.cmp32_rr(INDEX, Gpr::R9);
    a.jcc(Cc::A, miss);
    a.mov32_rr(Gpr::R9, INDEX);
    a.mov_rm64(SCR0, REGS, offset(index));
    guard_index(a, miss);
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;

    #[test]
    fn code_unit_search_observes_each_stop_and_budget_pause() {
        compare(
            r#"
            function find(text, start, stop) {
                const n=text.length;
                for (let i=start; i<n; i++) {
                    const c=text.charCodeAt(i);
                    if (c===5 || c===33) return text.slice(start,i);
                    if (c===stop) return {text:text.slice(start,i),index:i};
                    if (c===9) return text.indexOf("x",i+1);
                }
            }
            for(let k=0;k<8;k++)print(find("abcde!xyz",0,120));
            print(find("ab\txyz",0,120));
            print(find("abéxyz",0,233).text);
            print(find("abx123",0,120).index);
            print(find("abc",0,0),find("a𝄞!",0,0));
            print(find("abc!",0.5,120));
            print(find("a".repeat(20000)+"xyz!",19997,120).index);
            const old=String.prototype.charCodeAt;
            Object.defineProperty(String.prototype,"charCodeAt", {
                get() { print("read"); return old; }
            });
            print(find("abc!",0,0));
        "#,
            false,
        );
    }
}
