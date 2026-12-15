//! @ref LLP 0032.003#2.3 — count or copy a complete ASCII run before the next fuel poll.

use super::*;

pub(super) mod no_match;
mod text_push;
pub(super) use text_push::{compile as compile_text_push, visitor, Visitor};

// Try these loops before SSA. The selector checks the complete hot path.
pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    code.len() >= 15
        && matches!(code[0].op, Op::GetLength { .. })
        && matches!(code[7].op, Op::CallThis1 { .. })
        && matches!(code[10].op, Op::JStrictNeqI8 { imm: 0, .. })
}

pub(super) struct Scan {
    pub src: u8,
    pub atom: u16,
    ic: u8,
    pub copy: Option<(u8, u8)>,
}

// Follow the ASCII path from entry through the loop test and return. The
// non-ASCII arm can contain arbitrary code because the scan checks every byte
// before changing state. Reject any temporary that can overwrite a live value.
pub(super) fn select(view: &ModuleView<'_>, code: &[DecodedInst]) -> Option<Scan> {
    let Op::GetLength { dst: len, obj: src } = code[0].op else {
        return None;
    };
    let Op::LoadZero(i) = code[2].op else {
        return None;
    };
    let Op::GetById {
        dst: f,
        obj,
        atom,
        ic,
    } = code[4].op
    else {
        return None;
    };
    let Op::Mov { dst: t, src: r } = code[5].op else {
        return None;
    };
    let Op::CallThis1 {
        dst: v,
        callee,
        this_r,
        a0,
    } = code[7].op
    else {
        return None;
    };
    // The branch only observes the low byte of a single-byte code unit.
    let m = match code[8].op {
        Op::LoadI8 { dst, imm: -128 } => dst,
        Op::LoadI32 { dst, imm } if imm as u8 == 128 => dst,
        Op::LoadConstF64 { dst, idx } if view.const_f64(idx)? == f64::from(!0x7f_u32) => dst,
        _ => return None,
    };
    let Op::BitAnd { dst: b, a: x, b: y } = code[9].op else {
        return None;
    };
    let end = code[code.len() - 2].pc;
    let ret = code.last()?.op;
    if (r, obj, callee, this_r, a0, x, y) != (i, src, f, src, t, v, m)
        || f == t
        || v == m
        || code[3].op != (Op::Jmp { target: end })
        || code[6].op
            != (Op::AddI8N {
                dst: i,
                src: t,
                imm: 1,
            })
        || !matches!(code[10].op, Op::JStrictNeqI8 { a, imm: 0, .. } if a == b)
        || code[code.len() - 2].op
            != (Op::JLess {
                a: i,
                b: len,
                target: code[4].pc,
            })
    {
        return None;
    }
    let (acc, copy, extra_temps, back) = match code[1].op {
        Op::LoadZero(c)
            if code[11].op
                == (Op::AddI8N {
                    dst: c,
                    src: c,
                    imm: 1,
                })
                && ret == Op::Ret(c) =>
        {
            (c, None, None, 12)
        }
        // @ref LLP 0030.003#2 — the checked integer cursor makes
        // ToNumeric pure. Preserve the old index until the array write.
        Op::Mov { dst: c, src: start }
            if start != len && ret == Op::RetUndef && code.len() >= 17
                && matches!(code[11].op, Op::IncDec { delta: 0, .. }) =>
        {
            let Op::IncDec { dst: old, old: from, delta: 0 } = code[11].op else {
                return None;
            };
            let Op::PutByVal { obj: array, key, val } = code[13].op else {
                return None;
            };
            if (from, key, val) != (c, old, v)
                || [b, old].contains(&v)
                || code[12].op != (Op::IncDec { dst: c, old, delta: 1 })
            {
                return None;
            }
            (c, Some((array, start)), Some([old, old]), 14)
        }
        Op::Mov { dst: c, src: start }
            if start != len && ret == Op::RetUndef && code.len() >= 19 =>
        {
            let Op::Neg { dst: u, src: q } = code[11].op else {
                return None;
            };
            let Op::PutByVal {
                obj: array,
                key,
                val,
            } = code[15].op
            else {
                return None;
            };
            let k = u.checked_add(1)?;
            if (q, key, val) != (c, u, v)
                || [b, u, k].contains(&v)
                || code[12].op != (Op::Neg { dst: u, src: u })
                || code[13].op != (Op::LoadI8 { dst: k, imm: 1 })
                || code[14].op
                    != (Op::CallBuiltin {
                        dst: c,
                        bid: C_BID_BIGINT_STEP,
                        base: u,
                        argc: 2,
                    })
            {
                return None;
            }
            (c, Some((array, start)), Some([u, k]), 16)
        }
        _ => return None,
    };
    let regs = [src, len, i, acc, copy.map_or(0, |(array, _)| array)];
    let live = &regs[..4 + usize::from(copy.is_some())];
    if live.iter().enumerate().any(|(i, r)| {
        [f, t, v, m, b].contains(r)
            || extra_temps.is_some_and(|pair| pair.contains(r))
            || live[..i].contains(r)
    }) || code[back].op != (Op::Jmp { target: end })
    {
        return None;
    }
    Some(Scan {
        src,
        atom,
        ic,
        copy,
    })
}

pub(super) fn compile(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if meta.flags != 0
        || meta.code_len > 512
        || meta.exc_count != 0
        || std::env::var_os("IBEX_JIT_NO_ASCII_SCAN").is_some()
    {
        return None;
    }
    let view = vm.modules.get(module as usize)?.view();
    let scan = select(&view, code)?;
    let mut b = Baseline::new(vm, module, view);
    b.prologue(false, false);
    let miss = Baseline::emit_exit(&mut b.buf, 0, b.deopt);
    let fuel = Baseline::exit_with_reason(&mut b.buf, 0, b.deopt, JIT_EXIT_REASON_FUEL);
    b.exits = 2;
    let mut a = X64Asm::new(&mut b.buf);
    source_data(&mut a, id, &scan, (REGS, offset(scan.src)), miss)?;
    // R8 points into the cage. No helper calls or safepoints until return.
    // The taken JLess at the loop tail charges one tick per code unit.
    a.mov_rm32(Gpr::R10, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_rr(Gpr::R10, Gpr::R9);
    a.jcc(Cc::Be, fuel);
    a.sub32_rr(Gpr::R10, Gpr::R9);
    check_bytes(&mut a, miss);
    if let Some((out, start)) = scan.copy {
        copy_target(&mut a, (REGS, offset(out)), (REGS, offset(start)), miss);
        copy_bytes(&mut a);
        a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    } else {
        a.cvtsi2sd_r64(F_SCR0, Gpr::R9);
        a.movq_gpr_xmm(SCR0, F_SCR0);
    }
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Gpr::R10);
    b.finish(id)
}

// Check the method without running a getter and leave the string offset in SCR0.
pub(super) fn guard_char_code_at(
    a: &mut X64Asm<'_>,
    id: u32,
    atom: u16,
    ic: u8,
    source: (Gpr, i32),
    miss: Label,
) -> Option<()> {
    a.mov_rm64(SCR0, R_VM, VM_OFF_FUNCS as i32);
    a.add_ri32(SCR0, i32::try_from(id as usize * SIZE_FUNC_EXEC_META).ok()?);
    a.mov_mr64(Gpr::Rbp, OFF_FM_PTR, SCR0);
    a.mov_rm64(SCR0, source.0, source.1);
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR1, SCR0);
    a.mov_ri64(SCR2, VAL_PTAG_STRING);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    // A PIC hit on a data property cannot run a getter. Neither reading an
    // ASCII code unit nor a checked Uint8Array write can invalidate the hit.
    a.mov_ri32(SCR2, i32::from(ic) * SIZE_PIC4 as i32);
    a.mov_ri32(Gpr::Rdi, i32::from(atom));
    call_vm_stub(a, JitStubId::GetById, SCR1);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    guard_native_fn(a, BuiltinId::StringCharCodeAt as u32, miss);
    a.mov_rm32(SCR0, source.0, source.1);
    Some(())
}

// Select the scan's function metadata for GetById. R8 points at
// the inline bytes and R9 is their length until a clobber or a safepoint.
pub(super) fn source_data(
    a: &mut X64Asm<'_>,
    id: u32,
    scan: &Scan,
    source: (Gpr, i32),
    miss: Label,
) -> Option<()> {
    guard_char_code_at(a, id, scan.atom, scan.ic, source, miss)?;
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
    a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(Gpr::R9, R_CAGE, SCR0, 1, 4);
    a.lea_sib(Gpr::R8, R_CAGE, SCR0, 1, STR_INLINE_OFF_DATA as i32);
    Some(())
}

pub(super) fn check_bytes(a: &mut X64Asm<'_>, miss: Label) {
    a.xor32_rr(SCR0, SCR0);
    let head = a.buf.new_label();
    let done = a.buf.new_label();
    a.buf.bind(head);
    a.cmp32_rr(SCR0, Gpr::R9);
    a.jcc(Cc::Ae, done);
    a.movzx_rm8_sib(SCR1, Gpr::R8, SCR0, 1, 0);
    a.test32_ri(SCR1, 128);
    a.jcc(Cc::Ne, miss);
    a.add_ri32(SCR0, 1);
    a.jmp(head);
    a.buf.bind(done);
}

// Check the initial key by an exact signed i32 round trip. A 64-bit end
// offset must fit both the view and its already validated backing store.
pub(super) fn copy_target(a: &mut X64Asm<'_>, out: (Gpr, i32), start: (Gpr, i32), miss: Label) {
    a.mov_rm64(SCR0, start.0, start.1);
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(Gpr::Rcx, F_SCR0);
    a.cvtsi2sd_r32(F_SCR1, Gpr::Rcx);
    a.ucomisd(F_SCR0, F_SCR1);
    a.jcc(Cc::P, miss);
    a.jcc(Cc::Ne, miss);
    a.test32_rr(Gpr::Rcx, Gpr::Rcx);
    a.jcc(Cc::L, miss);
    a.mov_rm64(SCR0, out.0, out.1);
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR1, SCR0);
    a.mov_ri64(SCR2, VAL_PTAG_OBJECT);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::Ne, miss);
    a.mov32_rr(SCR2, SCR0);
    let kind = ibex_heap::cell::TypedArrayKind::Uint8;
    super::super::x86_64_mem::typed_array_data(a, kind as u8, miss);
    a.test_rr(SCR1, SCR1);
    a.jcc(Cc::E, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 0);
    a.test32_ri(SCR3, C_FLAG_FROZEN);
    a.jcc(Cc::Ne, miss);
    a.lea_sib(SCR0, Gpr::Rcx, Gpr::R9, 1, 0);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4);
    a.cmp_rr(SCR0, SCR3);
    a.jcc(Cc::A, miss);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_LEN as i32);
    a.cmp_rr(SCR0, SCR3);
    a.jcc(Cc::A, miss);
    a.lea_sib(Gpr::Rdi, SCR1, Gpr::Rcx, 1, 0);
}

pub(super) fn copy_bytes(a: &mut X64Asm<'_>) {
    a.mov_rr(Gpr::Rsi, Gpr::R8);
    a.mov_rr(Gpr::Rcx, Gpr::R9);
    a.buf.emit_bytes(&[0xf3, 0xa4]); // rep movsb
}

// @ref LLP 0032.002#2.4 — execute a short entry path through a guarded
// RegExp call. The other arm can contain arbitrary bytecode, including loops.
pub(super) fn regexp_return(
    vm: &Vm,
    module: u32,
    id: u32,
    meta: &FunctionMeta,
    code: &[DecodedInst],
) -> Option<CompiledCode> {
    if !ordinary_flags(meta) || meta.code_len > 512 {
        return None;
    }
    let pos = code
        .iter()
        .take(20)
        .position(|d| matches!(d.op, Op::CallProp1 { .. }))?;
    let Op::CallProp1 { dst, atom, .. } = code[pos].op else {
        return None;
    };
    let branch = code.get(pos + 1)?;
    let pc = match branch.op {
        Op::JTrue { cond, .. } if cond == dst => branch.pc + branch.len,
        Op::JFalse { cond, target } if cond == dst && target > branch.pc => target,
        _ => return None,
    };
    let ret = code.binary_search_by_key(&pc, |d| d.pc).ok()?;
    let view = vm.modules.get(module as usize)?.view();
    let (method, no_match) = match view.string_to_rust(u32::from(atom))?.as_str() {
        "test" => (BuiltinId::RegExpTest, VAL_ETAG_FALSE),
        "exec" => (BuiltinId::RegExpExec, VAL_ETAG_NULL),
        _ => return None,
    };
    let last = match code[ret].op {
        Op::Ret(_) => pc,
        Op::GetLength { dst, .. } if code.get(ret + 1)?.op == Op::Ret(dst) => code[ret + 1].pc,
        _ => return None,
    };
    // A cold loop can have its own catch or iterator cleanup. No
    // protected instruction may run in this entry path.
    if meta.exc_count > 0
        && view.function_handlers(id)?.iter().any(|h| {
            let start = h.try_start as usize;
            let end = h.try_end as usize;
            start <= branch.pc || (start <= last && pc < end)
        })
    {
        return None;
    }
    // Compile only forward edges within the prefix. Registers remain in
    // the guest frame, including any cells needed by the continuation.
    for d in &code[..pos] {
        if d.op
            .jump_target()
            .is_some_and(|t| t <= d.pc || t > code[pos].pc)
            || !matches!(
                d.op,
                Op::GetUpval { .. }
                    | Op::GetUpvals { .. }
                    | Op::LoadCell { .. }
                    | Op::NewCell { .. }
                    | Op::GetByIdx { .. }
                    | Op::LoadStr { .. }
                    | Op::Add { .. }
                    | Op::LoadUndef(_)
                    | Op::LoadZero(_)
                    | Op::Mov { .. }
                    | Op::JTypeOf { .. }
                    | Op::JTrue { .. }
                    | Op::JFalse { .. }
                    | Op::Ret(_)
            )
        {
            return None;
        }
    }
    if std::env::var_os("IBEX_JIT_NO_REGEXP_RETURN").is_some() {
        return None;
    }
    let mut b = Baseline::new(vm, module, view);
    b.scan = Some(super::Scan::RegExp(method));
    b.prologue(true, false);
    if let Some(plan) = no_match::select(vm, module, id, code) {
        let mut a = X64Asm::new(&mut b.buf);
        let slow = a.buf.new_label();
        a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
        plan.emit(&mut a, 0, slow, slow);
        a.mov_rm64(SCR0, REGS, offset(0));
        a.jmp(b.done);
        a.buf.bind(slow);
    }
    b.body(id, &code[..=pos], None, None)?;
    // The native helper may have updated lastIndex. A miss after success
    // must re-execute the branch with the original call result intact.
    let resume =
        Baseline::exit_with_reason(&mut b.buf, branch.pc, b.deopt, JIT_EXIT_REASON_COLD_OP);
    b.exits += 1;
    let mut a = X64Asm::new(&mut b.buf);
    a.mov_rm64(SCR0, REGS, offset(dst));
    a.mov_ri64(SCR1, no_match);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, resume);
    match code[ret].op {
        Op::Ret(value) => a.mov_rm64(SCR0, REGS, offset(value)),
        Op::GetLength { obj, .. } => {
            a.mov_rm64(SCR0, REGS, offset(obj));
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR1, SCR0);
            a.mov_ri64(SCR2, VAL_PTAG_STRING);
            a.cmp_rr(SCR1, SCR2);
            a.jcc(Cc::Ne, resume);
            a.mov32_rr(SCR0, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
            a.cvtsi2sd_r64(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
        }
        _ => return None,
    }
    b.finish(id)
}

// Only bump after the value and space checks. Dispatch handles stress
// collections and refill at the NewCell opcode with all prior captures live.
pub(super) fn undefined_cell(a: &mut X64Asm<'_>, src: u8, miss: Label) {
    a.mov_rm64(SCR0, REGS, offset(src));
    a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR1, SCR0, 16);
    a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR2);
    a.jcc(Cc::A, miss);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.mov_ri32(SCR1, CELL_UPVAL_CELL as i32);
    a.mov_mr64_sib(R_CAGE, SCR0, 1, 0, SCR1);
    a.mov_ri32(SCR1, SV_UNDEFINED_BITS as i32);
    a.mov_mr64_sib(R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32, SCR1);
    a.mov_ri64(SCR1, VAL_PTAG_CELL);
    a.or_rr(SCR0, SCR1);
}

#[cfg(test)]
mod tests {
    use super::super::tests::run_mode;
    use super::*;

    #[test]
    fn regexp_returns_preserve_captures_last_index_and_changed_methods() {
        let src = r#"
            const tests = [/[X]/g], execs = [/[<>&]/];
            function width(s) {
                if (!s) return 0;
                if (!tests[0].test(s)) return s.length;
                let n = 0;
                s.replace(/X/g, () => { ++n; return ""; });
                for (const c of s) ++n;
                return 100 + n;
            }
            function escape(s) {
                s = "" + s;
                const m = execs[0].exec(s);
                if (m) return "match " + m.index;
                return s;
            }
            for (let i = 0; i < 24; ++i) print(width("abc"), escape("no"));
            print(width(""), width("aX"), tests[0].lastIndex, escape("a&b"), escape(13));
            print(width("ab"), tests[0].lastIndex, width("界"));
            let calls = 0;
            Object.defineProperty(tests[0], "test", {
                get() { ++calls; return () => false; }
            });
            print(width({ get length() { ++calls; return 42; } }), calls);
            RegExp.prototype.exec = function() { ++calls; return { index: 99 }; };
            print(escape("clean"), calls);
        "#;
        for step in [u64::MAX, 2, 7, 31] {
            let width = |op| matches!(op, Op::NewCell { .. });
            let escape = |op| matches!(op, Op::JFalse { .. });
            let expected = run_mode(src, step, false, false, width);
            assert_eq!(expected, run_mode(src, step, true, false, width));
            assert_eq!(expected, run_mode(src, step, true, true, escape));
        }
    }

    const SCANS: &str = r#"
        function count(s) {
            const size = s.length;
            let n = 0, i = 0;
            while (i < size) {
                let v = s.charCodeAt(i++);
                if ((v & 0xffffff80) === 0) { n++; continue; }
                if (v > 127) n += 2;
            }
            return n;
        }
        function copy(s, a, start) {
            const size = s.length;
            let n = start, i = 0;
            while (i < size) {
                let v = s.charCodeAt(i++);
                if ((v & 0xffffff80) === 0) { a[n++] = v; continue; }
                a[n++] = 0;
            }
        }
        const raw = new Uint8Array(8), a = raw.subarray(2, 7);
        function show() {
            print(raw[1], raw[2], raw[3], raw[4], raw[5], raw[6], raw[7]);
        }
        for (let i = 0; i < 16; ++i) {
            copy("abc", a, i & 1);
            print(count("abc"));
        }
        show();
    "#;

    fn compare(tail: &str) {
        compare_mask(tail, "0xffffff80");
    }

    fn compare_mask(tail: &str, mask: &str) {
        let source = format!("{SCANS}{tail}").replace("0xffffff80", mask);
        for step in [u64::MAX, 1, 7] {
            let expected = run_mode(&source, step, false, false, |_| false);
            let actual = run_mode(&source, step, true, true, |op| {
                matches!(op, Op::PutByVal { .. })
            });
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn checked_ascii_copy_and_refill() {
        compare(
            r#"
            const dst = new Uint8Array(24);
            for (const s of ["", "1234567", "12345678", "123456789", "123456789abcdefg"]) {
                const i = s.length;
                copy(s, dst, 1); print(count(s), dst[i], dst[i+1]);
            }
            copy("0123456789ébcdef", dst, 1);
            print(count("0123456789ébcdef"), dst[11]);
            "#,
        );
    }

    #[test]
    fn ascii_scan_accepts_equivalent_masks_on_single_byte_strings() {
        for mask in ["128", "65408"] {
            compare_mask(r#"copy("ef", a, 0); print(count("hi")); show();"#, mask);
        }
    }

    #[test]
    fn ascii_scan_exits_before_a_partial_write() {
        compare(
            r#"
            copy("abcé", a, 1); print(count("abcé")); show();
            copy("🌐", a, 1); print(count("🌐")); show();
            copy("xy", a, 4); show();
            copy("fg", a, 0.5); show();
            copy("jl", a, -1); show();
            copy("qr", a, -0); show();
            let arr = [];
            copy("ef", arr, 0); print(arr[0], arr[1]);
        "#,
        );
    }

    #[test]
    fn ascii_scan_replays_changed_method_and_getter() {
        compare(
            r#"
            let gets = 0, calls = 0;
            Object.defineProperty(String.prototype, "charCodeAt", {
                get() { ++gets; return function () { ++calls; return 128; }; }
            });
            copy("abc", a, 1); print(count("efg"), gets, calls); show();
        "#,
        );
    }
}
