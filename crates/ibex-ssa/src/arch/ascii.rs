//! @ref LLP 0032.003#2.3 — verify an entire ASCII count or copy path at entry.
use crate::abi::C_BID_BIGINT_STEP;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_bc::format::ModuleView;

// Try these loops before SSA. The selector checks the complete hot path.
pub(crate) fn candidate(code: &[DecodedInst]) -> bool {
    code.len() >= 15
        && matches!(code[0].op, Op::GetLength { .. })
        && matches!(code[7].op, Op::CallThis1 { .. })
        && matches!(code[10].op, Op::JStrictNeqI8 { imm: 0, .. })
}

pub(crate) struct Scan {
    pub src: u8,
    pub atom: u16,
    #[cfg(target_arch = "x86_64")]
    pub ic: u8,
    pub copy: Option<(u8, u8)>,
}

// Follow the ASCII path from entry through the loop test and return. The
// non-ASCII arm can contain arbitrary code because the scan checks every byte
// before changing state. Reject any temporary that can overwrite a live value.
pub(crate) fn select(view: &ModuleView<'_>, code: &[DecodedInst]) -> Option<Scan> {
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
        #[cfg(target_arch = "x86_64")]
        ic,
        ..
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
            if start != len
                && ret == Op::RetUndef
                && code.len() >= 17
                && matches!(code[11].op, Op::IncDec { delta: 0, .. }) =>
        {
            let Op::IncDec {
                dst: old,
                old: from,
                delta: 0,
            } = code[11].op
            else {
                return None;
            };
            let Op::PutByVal {
                obj: array,
                key,
                val,
            } = code[13].op
            else {
                return None;
            };
            if (from, key, val) != (c, old, v)
                || [b, old].contains(&v)
                || code[12].op
                    != (Op::IncDec {
                        dst: c,
                        old,
                        delta: 1,
                    })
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
        #[cfg(target_arch = "x86_64")]
        ic,
        copy,
    })
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub(crate) fn emit(
    view: &ModuleView<'_>,
    meta: &ibex_bc::format::FunctionMeta,
    code: &[DecodedInst],
) -> Option<Vec<u8>> {
    use super::{CodeBuf, aarch64_enc::Arm64Asm};
    use ibex_vm::jit_rt::JitHelperId;

    if meta.flags != 0
        || meta.code_len > 512
        || meta.exc_count != 0
        || std::env::var_os("IBEX_JIT_NO_ASCII_SCAN").is_some()
    {
        return None;
    }
    let scan = select(view, code)?;
    let (array, start) = scan.copy.unwrap_or_default();
    if [scan.src, array, start]
        .iter()
        .any(|&r| u16::from(r) >= meta.num_params)
        || view.string_to_rust(u32::from(scan.atom))? != "charCodeAt"
    {
        return None;
    }
    // Preserve x0..x2 and the caller's LR. Embed only verified argument
    // registers and the module string index. Recheck the method on every call.
    let [lo, hi] = scan.atom.to_le_bytes();
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    a.mov_imm64(
        3,
        u64::from_le_bytes([
            scan.src,
            array,
            start,
            u8::from(scan.copy.is_some()),
            lo,
            hi,
            0,
            0,
        ]),
    );
    a.ldr_x(16, 0, crate::abi::VM_OFF_JIT_HELPERS as u32);
    a.ldr_x(16, 16, JitHelperId::AsciiScan as u32 * 8);
    a.buf.emit_u32(0xd61f_0200); // br x16
    #[cfg(test)]
    EMITTED.set(EMITTED.get() | if scan.copy.is_some() { 2 } else { 1 });
    Some(buf.finish().ok()?.0)
}

#[cfg(all(test, target_os = "macos", target_arch = "aarch64"))]
thread_local! {
    pub(crate) static EMITTED: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) const SCANS: &str = r#"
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
