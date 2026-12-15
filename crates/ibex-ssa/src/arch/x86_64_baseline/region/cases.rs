//! @ref LLP 0032.003#23-selective-same-frame-loop-header-osr-cratesibex-ssasrcosrrs-dispatch_fast_w26c-dispatchc — hash cached string cases
use super::*;
mod tail;
mod arguments;
pub(super) use arguments::prepare;

const MIN_CASES: usize = 8;
const MAX_CASES: usize = 128;

struct Case {
    sid: u32,
    target: usize,
    key: u32,
}

struct Chain {
    start: usize,
    end: usize,
    input: u8,
    literal: u8,
    cases: Vec<Case>,
}

// The interpreter checks for a native continuation after a long strict
// branch falls through. Each skipped load must already have materialized
// its string. These roots can move during GC, but only a template reset
// can make them lazy again. Reset invalidates the affected entries.
fn select(vm: &Vm, module: u32, view: &ModuleView<'_>, code: &[DecodedInst]) -> Option<Chain> {
    let strings = vm.roots.mod_strings.get(module as usize)?;
    let mut best = None;
    let mut i = 2;
    while i + 2 < code.len() {
        let start = i;
        i += 1;
        let Op::LoadStr { dst, .. } = code[start - 2].op else {
            continue;
        };
        if code[start - 1].opcode != ibex_bc::Opcode::JStrictEq
            || !matches!(code[start - 1].op, Op::JStrictEq { b, .. } if b == dst)
        {
            continue;
        }
        let Op::JStrictEq {
            a: input,
            b: literal,
            ..
        } = code[start + 1].op
        else {
            continue;
        };
        if input == literal {
            continue;
        }
        let mut cases = Vec::new();
        let mut k = start;
        while k + 2 < code.len() && cases.len() < MAX_CASES {
            let Op::LoadStr { dst, sid } = code[k].op else {
                break;
            };
            let Op::JStrictEq { a, b, target } = code[k + 1].op else {
                break;
            };
            if dst != literal
                || a != input
                || b != literal
                || target <= code[k + 1].pc
                || strings.get(sid as usize)?.is_null()
            {
                break;
            }
            let s = view.string_entry(sid)?;
            cases.push(Case {
                sid,
                target,
                key: key(s.raw, s.is_two_byte),
            });
            k += 2;
        }
        if cases.len() >= MIN_CASES
            && best
                .as_ref()
                .is_none_or(|b: &Chain| b.cases.len() < cases.len())
        {
            best = Some(Chain {
                start: code[start].pc,
                end: code[k].pc,
                input,
                literal,
                cases,
            });
        }
        i = i.max(k);
    }
    best
}

// The last two code units and the length select a bucket. The low bytes
// suffice because the shared equality stub checks the whole string.
const MIX: u32 = 0x9e37_79b9;

fn key(bytes: &[u8], two_byte: bool) -> u32 {
    let width = if two_byte { 2 } else { 1 };
    let len = bytes.len() / width;
    let suffix = match len {
        0 => 0,
        1 => u32::from(bytes[0]),
        _ => u32::from(bytes[(len - 2) * width]) | (u32::from(bytes[(len - 1) * width]) << 8),
    };
    (len as u32 ^ suffix).wrapping_mul(MIX)
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<(u32, CompiledCode)> {
    if code.len() < MIN_CASES * 2 + 3 {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let mut chain = select(vm, module, &view, code)?;
    if std::env::var_os("IBEX_JIT_NO_CASES").is_some() {
        return None;
    }
    let extend = vm.profiler.is_none() && std::env::var_os("IBEX_JIT_NO_SWITCH_TAIL").is_none();
    // The existing capture hook can enter before the first comparison.
    // Include its literal only when it obeys every guard of the same chain.
    if extend
        && code[0].pc == 0
        && matches!(code[0].op, Op::GetUpvals { .. })
        && code[3].pc == chain.start
        && chain.cases.len() < MAX_CASES
        && let Op::LoadStr { dst, sid } = code[1].op
        && let Op::JStrictEq { a, b, target } = code[2].op
        && (dst, a, b) == (chain.literal, chain.input, chain.literal)
        && target > code[2].pc
        && !vm
            .roots
            .mod_strings
            .get(module as usize)?
            .get(sid as usize)?
            .is_null()
    {
        let s = view.string_entry(sid)?;
        chain.start = code[1].pc;
        chain.cases.insert(
            0,
            Case {
                sid,
                target,
                key: key(s.raw, s.is_two_byte),
            },
        );
    }
    let last = chain.cases.last()?.sid;
    let buckets = chain.cases.len().next_power_of_two();
    let shift = (32 - buckets.ilog2()) as u8;
    // A stable order gives duplicate cases their original first-match semantics.
    chain.cases.sort_by_key(|case| case.key >> shift);

    let extension = if extend {
        tail::select(vm, module, id, code, chain.end)
    } else {
        None
    };
    let build = |arm: Option<usize>| {
        let mut b = Baseline::new(vm, module, view);
        b.prologue(arm.is_some(), arm.is_some());
        if arm.is_some() {
            b.set_metadata(id)?;
        }
        emit(&mut b, id, &chain, code, arm, last, shift)?;
        b.finish(id)
    };
    let compiled = extension
        .and_then(|i| build(Some(i)))
        .or_else(|| build(None))?;
    Some((chain.start as u32, compiled))
}

fn emit(
    b: &mut Baseline<'_>,
    id: u32,
    chain: &Chain,
    code: &[DecodedInst],
    arm: Option<usize>,
    last: u32,
    shift: u8,
) -> Option<()> {
    let buckets = chain.cases.len().next_power_of_two();
    let mut a = X64Asm::new(&mut b.buf);
    let other = a.buf.new_label();
    let retry = a.buf.new_label();
    let hash = a.buf.new_label();
    let one = a.buf.new_label();
    let probe = a.buf.new_label();
    let hit = a.buf.new_label();
    let index = a.buf.new_label();
    let entries = a.buf.new_label();

    // The equality stub preserves these four registers. The code only embeds
    // IDs and bytecode offsets. Reload the current module table on every entry.
    let input = Gpr::R8;
    let strings = Gpr::R9;
    let cursor = Gpr::R10;
    let end = Gpr::Rcx;
    a.mov_rm64(strings, R_VM, VM_OFF_MOD_STRINGS as i32);
    a.mov_rm64(input, REGS, offset(chain.input));
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR1, input);
    a.mov_ri64(SCR2, VAL_PTAG_STRING);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, other);
    a.mov32_rr(SCR0, input);
    a.lea_sib(SCR0, R_CAGE, SCR0, 1, 0);
    a.mov_rm32(SCR1, SCR0, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, retry);
    a.mov_rm32(SCR1, SCR0, 4);
    a.cmp32_ri(SCR1, 1);
    a.jcc(Cc::B, hash);
    a.jcc(Cc::E, one);
    a.movzx_rm16_sib(SCR2, SCR0, SCR1, 1, STR_INLINE_OFF_DATA as i32 - 2);
    a.xor32_rr(SCR1, SCR2);
    a.jmp(hash);
    a.buf.bind(one);
    a.movzx_rm8(SCR2, SCR0, STR_INLINE_OFF_DATA as i32);
    a.xor32_rr(SCR1, SCR2);

    a.buf.bind(hash);
    a.imul32_rri(SCR1, SCR1, MIX);
    a.shr32_imm(SCR1, shift);
    a.lea_rip_label(SCR0, index);
    a.movzx_rm8_sib(cursor, SCR0, SCR1, 1, 0);
    a.movzx_rm8_sib(end, SCR0, SCR1, 1, 1);
    a.cmp32_rr(cursor, end);
    a.jcc(Cc::E, other);
    a.lea_rip_label(SCR0, entries);
    a.lea_sib(cursor, SCR0, cursor, 8, 0);
    a.lea_sib(end, SCR0, end, 8, 0);
    a.buf.bind(probe);
    a.mov_rm32(SCR0, cursor, 0);
    a.mov_rm32_sib(SCR1, strings, SCR0, 4, 0);
    a.mov_ri64(SCR2, VAL_PTAG_STRING);
    a.or_rr(SCR1, SCR2);
    a.mov_mr64(REGS, offset(chain.literal), SCR1);
    a.mov_rr(SCR0, input);
    call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, hit);
    a.add_ri32(cursor, 8);
    a.cmp_rr(cursor, end);
    a.jcc(Cc::Ne, probe);

    // Fallthrough leaves the last literal in its register.
    a.buf.bind(other);
    a.mov_rm32(SCR1, strings, i32::try_from(last.checked_mul(4)?).ok()?);
    a.mov_ri64(SCR2, VAL_PTAG_STRING);
    a.or_rr(SCR1, SCR2);
    a.mov_mr64(REGS, offset(chain.literal), SCR1);
    if let Some(i) = arm {
        tail::emit(&mut a, (b.vm, b.module, id), b.done, code, i)?;
    } else {
        a.mov_ri32(SCR0, chain.end as i32);
    }
    a.jmp(b.done);
    a.buf.bind(hit);
    a.mov_rm32(SCR0, cursor, 4);
    a.jmp(b.done);
    a.buf.set_section(Section::Far);
    a.buf.bind(retry);
    a.mov_ri32(SCR0, chain.start as i32);
    a.jmp(b.done);

    // One byte per bucket boundary, then (string ID, target PC) pairs.
    a.buf.bind(index);
    let mut pos = 0;
    for bucket in 0..=buckets {
        while pos < chain.cases.len() && (chain.cases[pos].key >> shift) < bucket as u32 {
            pos += 1;
        }
        a.buf.emit_u8(pos as u8);
    }
    a.buf.bind(entries);
    for case in &chain.cases {
        a.buf.emit_u32(case.sid);
        a.buf.emit_u32(case.target as u32);
    }
    a.buf.set_section(Section::Hot);
    Some(())
}

// Keep the input live across comparisons with registers, array elements
// and captured bindings. Resume at the first failed read so a getter
// sees exactly the original frame.
pub(super) fn compile_dynamic(
    vm: &Vm,
    module: u32,
    id: u32,
    code: &[DecodedInst],
) -> Option<(u32, CompiledCode)> {
    for (i, d) in code.iter().enumerate() {
        let Op::JStrictEq { a: input, .. } = d.op else {
            continue;
        };
        if d.opcode != ibex_bc::Opcode::JStrictEq8 {
            continue;
        }
        let start = i + 1;
        let mut j = start;
        let mut count = 0;
        // Limit the unrolled code per function, including array guards.
        while j + 1 < code.len() && count < 20 {
            let at = if let Op::GetByIdx { dst, .. } | Op::LoadCell { dst, .. } = code[j].op {
                if dst == input
                    || j + 2 >= code.len()
                    || !matches!(code[j + 1].op, Op::JStrictEq { b, .. } if b == dst)
                {
                    break;
                }
                j + 1
            } else {
                j
            };
            let Op::JStrictEq { a, target, .. } = code[at].op else {
                break;
            };
            if a != input || target <= code[at].pc {
                break;
            }
            j = at + 1;
            count += 1;
        }
        if count < 5 {
            continue;
        }
        if std::env::var_os("IBEX_JIT_NO_LIVE_CASES").is_some() {
            return None;
        }
        let mut b = Baseline::new(vm, module, vm.modules.get(module as usize)?.view());
        b.prologue(false, false);
        emit_dynamic(&mut b, input, &code[start..j], code[j].pc, |_| None)?;
        return Some((code[start].pc as u32, b.finish(id)?));
    }
    None
}

pub(super) fn emit_dynamic(
    b: &mut Baseline<'_>,
    input: u8,
    body: &[DecodedInst],
    end: usize,
    redirect: impl Fn(usize) -> Option<Label>,
) -> Option<()> {
    let mut a = X64Asm::new(&mut b.buf);
    let x = Gpr::R8;
    let len = Gpr::R9;
    let tag = Gpr::R10;
    let mask = Gpr::Rcx;
    let retry = resume_at(&mut a, b.done, body[0].pc);
    a.mov_rm64(SCR0, REGS, offset(input));
    a.mov_ri64(mask, VAL_PTAG_MASK);
    a.mov_ri64(tag, VAL_PTAG_STRING);
    a.mov_rr(SCR1, SCR0);
    a.and_rr(SCR1, mask);
    a.cmp_rr(SCR1, tag);
    a.jcc(Cc::Ne, retry);
    a.mov_rr(x, SCR0);
    a.mov32_rr(SCR0, x);
    a.mov_rm32_sib(len, R_CAGE, SCR0, 1, 4);

    let mut loaded = false;
    for di in body {
        let (dst, miss) = match di.op {
            // @ref LLP 0032.003#2.3 — read each captured case only when reached.
            Op::LoadCell { dst, cell } => {
                let miss = resume_at(&mut a, b.done, di.pc);
                a.mov_rm64(SCR0, REGS, offset(cell));
                forward::load_small_cell(&mut a, miss);
                (dst, miss)
            }
            Op::GetByIdx { dst, obj, idx } => {
                let miss = resume_at(&mut a, b.done, di.pc);
                a.mov_ri32(SCR3, i32::from(idx) + 1);
                storage(&mut a, obj, SCR3, SCR2, miss);
                a.mov_rm32(SCR0, SCR2, i32::from(idx) * 4);
                (dst, miss)
            }
            Op::JStrictEq { b: rhs, target, .. } => {
                let hit = redirect(target).unwrap_or_else(|| resume_at(&mut a, b.done, target));
                let next = a.buf.new_label();

                if !loaded {
                    a.mov_rm64(SCR1, REGS, offset(rhs));
                    a.mov_rr(SCR2, SCR1);
                    a.and_rr(SCR2, mask);
                    a.cmp_rr(SCR2, tag);
                    a.jcc(Cc::Ne, next);
                }
                loaded = false;
                a.cmp_rr(SCR1, x);
                a.jcc(Cc::E, hit);
                a.mov32_rr(SCR2, SCR1);
                a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
                a.cmp32_rr(SCR0, len);
                a.jcc(Cc::Ne, next);
                a.mov_rr(SCR0, x);
                call_vm_stub(&mut a, JitStubId::StrictEq, Gpr::Rdi);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::Ne, hit);
                a.buf.bind(next);
                continue;
            }
            _ => return None,
        };
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.or_rr(SCR0, tag);
        a.mov_mr64(REGS, offset(dst), SCR0);
        a.mov_rr(SCR1, SCR0);
        loaded = true;
    }
    a.mov_ri32(SCR0, end as i32);
    a.jmp(b.done);
    Some(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::compare;

    #[test]
    fn repeated_non_string_inputs_retire_dynamic_cases() {
        compare(
            r#"
            function choose(x, a, b, c, d, e, f) {
                switch (x) {
                    case a: case b: case c: case d: case e: return -1;
                    case f: return 1;
                    default: return 0;
                }
            }
            let sum = 0;
            for (let i = 0; i < 40; ++i) sum += choose(7, 'a', 'b', 'c', 'd', 'e', 7);
            print(sum);
            "#,
            true,
        );
    }

    #[test]
    fn switch_reloads_mutable_cases_and_resumes_at_non_strings() {
        compare(
            r#"
            function run() {
                let a, b, c, d, e, f;
                function choose(x) {
                    switch (x) {
                        case a: return 1;
                        case b: return 2;
                        case c: return 3;
                        case d: return 4;
                        case e: return 5;
                        case f: return 6;
                        default: return 7;
                    }
                }
                let sum = 0;
                for (let i = 0; i < 70; ++i) {
                    a = 'a'; b = 'b'; c = i % 2 ? 'β' : 'c';
                    d = i % 3 ? 'd' : null; e = 'β'; f = 'β';
                    sum += choose(i % 7 === 0 ? 5 : 'β');
                }
                print(sum);
            }
            run();
            "#,
            false,
        );
    }

    #[test]
    fn switch_reads_each_dynamic_case_in_program_order() {
        compare(
            r#"
            function choose(x, a, b, c, d, e, f, g, h) {
                switch (x) {
                    case a: return 1;
                    case b[0]: return 2;
                    case c: return 3;
                    case d[0]: return 4;
                    case e: return 5;
                    case f[0]: return 6;
                    case g: return 7;
                    case h[0]: return 8;
                    default: return -1;
                }
            }
            const b = ['second'], f = ['sixth'], h = ['last'];
            let reads = 0, sum = 0;
            const d = {get 0() {
                reads++;
                f[0] = 'changed';
                if (reads % 5 === 0) throw 20;
                return 'fourth';
            }};
            const keys = ['first', 'second', 'third', 'fourth', 'changed', 'last', 'missing', 7, 'β'];
            for (let i=0; i<80; i++) {
                b[0] = i % 2 ? 'second' : 'third';
                f[0] = 'sixth';
                try {
                    sum += choose(keys[i%9], 'first', b, 'third', i<16 ? ['fourth'] : d,
                        'β', f, 7, h);
                } catch (e) { sum += e; }
            }
            print(sum, reads);
            "#,
            false,
        );
    }

    #[test]
    fn string_cases_preserve_first_match_and_fallthrough() {
        let mut src = String::from("function select(k) { switch (k) {");
        for i in 0..44 {
            src.push_str(&format!("case 'key{i}': return {i};"));
        }
        src.push_str(
            r#"
                case 'key17': return 999;
                case '': return 55;
                case 'β': return 56;
                case '🙂': return 57;
                case 'x': case 'y': return 58;
                // Keep mixed-type case tests in source order so the cached literal chain is exercised.
                case null: default: return -1;
            }}
            let result = select('missing');
            const keys = ['key0', 'key17', 'key43', 'key' + 23, 'key77', 'β', '🙂',
                '', 'y', 'x', 17, null, {}, Symbol('key17'), 3n, 'xxkey11'.slice(2)];
            for (let i=0;i<80;i++) {
                result += select(keys[i % keys.length]);
            }
            print(result);
        "#,
        );
        compare(&src, false);
        // Only the prefix through key24 is cached when the JIT first runs.
        compare(&src.replace("select('missing')", "select('key24')"), false);
    }
}
