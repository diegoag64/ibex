//! @ref LLP 0032.002#2.4 — sixteen completed walks in private registers.
use super::*;

pub(super) fn enabled() -> bool {
    std::is_x86_feature_detected!("avx512f") && std::env::var_os("IBEX_JIT_NO_WALK_LANES").is_none()
}

// A valid token covers both banks. Neither an aligned non-null input nor
// an output tagged with one can match zero. Unused payloads stay unread.
pub(super) fn clear(a: &mut X64Asm<'_>) {
    a.buf.emit_bytes(&[0x62, 0xa1, 0x55, 0x40, 0xef, 0xed]); // vpxord zmm21,zmm21,zmm21
    a.buf.emit_bytes(&[0x62, 0xa1, 0x4d, 0x40, 0xef, 0xf6]); // vpxord zmm22,zmm22,zmm22
}

// Keep the low lane of each original XMM register for the existing
// token checks and fuel debit. Move the old eighth lane across the bank
// boundary before inserting the new lane at position zero.
pub(super) fn prepend(a: &mut X64Asm<'_>, recent: Xmm) {
    match recent {
        TOKEN => {
            a.buf.emit_bytes(&[0x62, 0xe2, 0xfd, 0x48, 0x59, 0xc7]); // vpbroadcastq zmm16,xmm7
            a.buf
                .emit_bytes(&[0x62, 0xa3, 0xcd, 0x40, 0x03, 0xf5, 0x07]); // valignq zmm22,zmm22,zmm21,0x7
            a.buf
                .emit_bytes(&[0x62, 0xa3, 0xd5, 0x40, 0x03, 0xe8, 0x07]); // valignq zmm21,zmm21,zmm16,0x7
        }
        SPAN => {
            a.buf.emit_bytes(&[0x62, 0xe2, 0xfd, 0x48, 0x59, 0xc5]); // vpbroadcastq zmm16,xmm5
            a.buf
                .emit_bytes(&[0x62, 0x23, 0xbd, 0x40, 0x03, 0xc7, 0x07]); // valignq zmm24,zmm24,zmm23,0x7
            a.buf
                .emit_bytes(&[0x62, 0xa3, 0xc5, 0x40, 0x03, 0xf8, 0x07]); // valignq zmm23,zmm23,zmm16,0x7
        }
        COST => {
            a.buf.emit_bytes(&[0x62, 0xe2, 0xfd, 0x48, 0x59, 0xc4]); // vpbroadcastq zmm16,xmm4
            a.buf
                .emit_bytes(&[0x62, 0x03, 0xad, 0x40, 0x03, 0xd1, 0x07]); // valignq zmm26,zmm26,zmm25,0x7
            a.buf
                .emit_bytes(&[0x62, 0x23, 0xb5, 0x40, 0x03, 0xc8, 0x07]); // valignq zmm25,zmm25,zmm16,0x7
        }
        _ => unreachable!(),
    }
}

// R8 is an aligned, zero-extended input. Probe (input, input+1) against
// every (original, tagged output) pair. Either half selects the same
// 64-bit lane. Search the newer bank first, including on duplicate keys.
pub(super) fn probe(a: &mut X64Asm<'_>, miss: Label) {
    let older = a.buf.new_label();
    let found = a.buf.new_label();
    a.mov32_rr(SCR0, R8);
    a.shl_imm(SCR0, 32);
    a.lea(R9, R8, 1);
    a.or_rr(SCR0, R9);
    a.buf.emit_bytes(&[0x62, 0xe2, 0xfd, 0x48, 0x7c, 0xc0]); // vpbroadcastq zmm16,rax
    a.buf.emit_bytes(&[0x62, 0xb1, 0x55, 0x40, 0x76, 0xc8]); // vpcmpeqd k1,zmm21,zmm16
    a.buf.emit_bytes(&[0xc5, 0xf8, 0x93, 0xc1]); // kmovw eax,k1
    a.buf.emit_bytes(&[0x0f, 0xbc, 0xc0]); // bsf eax,eax
    a.jcc(Cc::E, older);
    a.shr32_imm(SCR0, 1);
    a.buf.emit_bytes(&[0x62, 0xe2, 0xfd, 0x48, 0x7c, 0xc0]); // vpbroadcastq zmm16,rax
    a.buf.emit_bytes(&[0x62, 0xa2, 0xfd, 0x40, 0x36, 0xcd]); // vpermq zmm17,zmm16,zmm21
    a.buf.emit_bytes(&[0x62, 0xa2, 0xfd, 0x40, 0x36, 0xd7]); // vpermq zmm18,zmm16,zmm23
    a.buf.emit_bytes(&[0x62, 0x82, 0xfd, 0x40, 0x36, 0xd9]); // vpermq zmm19,zmm16,zmm25
    a.jmp(found);
    a.buf.bind(older);
    a.buf.emit_bytes(&[0x62, 0xb1, 0x4d, 0x40, 0x76, 0xc8]); // vpcmpeqd k1,zmm22,zmm16
    a.buf.emit_bytes(&[0xc5, 0xf8, 0x93, 0xc1]); // kmovw eax,k1
    a.buf.emit_bytes(&[0x0f, 0xbc, 0xc0]); // bsf eax,eax
    a.jcc(Cc::E, miss);
    a.shr32_imm(SCR0, 1);
    a.buf.emit_bytes(&[0x62, 0xe2, 0xfd, 0x48, 0x7c, 0xc0]); // vpbroadcastq zmm16,rax
    a.buf.emit_bytes(&[0x62, 0xa2, 0xfd, 0x40, 0x36, 0xce]); // vpermq zmm17,zmm16,zmm22
    a.buf.emit_bytes(&[0x62, 0x82, 0xfd, 0x40, 0x36, 0xd0]); // vpermq zmm18,zmm16,zmm24
    a.buf.emit_bytes(&[0x62, 0x82, 0xfd, 0x40, 0x36, 0xda]); // vpermq zmm19,zmm16,zmm26
    a.buf.bind(found);
    a.buf.emit_bytes(&[0x62, 0xc1, 0x7d, 0x08, 0x7e, 0xc9]); // vmovd r9d,xmm17
    a.buf.emit_bytes(&[0x62, 0xe1, 0xfd, 0x08, 0x7e, 0xd2]); // vmovq rdx,xmm18
    a.buf.emit_bytes(&[0x62, 0xe1, 0xfd, 0x08, 0x7e, 0xd9]); // vmovq rcx,xmm19
    a.sub_ri32(R9, 1);
    a.mov_rr(SCR1, Rcx);
}

#[test]
fn both_keys_select_the_newest_span_and_cost_across_banks() {
    use crate::arch::CodeBuf;
    use crate::driver_jit::JitEngine;

    if !std::is_x86_feature_detected!("avx512f") {
        return;
    }
    let mut jit = JitEngine::new(Default::default());
    let mut buf = CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    let next = a.buf.new_label();
    let keep = a.buf.new_label();
    let miss = a.buf.new_label();
    a.push(Rcx);
    a.mov32_rr(SCR3, SCR3);
    clear(&mut a);
    a.buf.bind(next);
    a.cmp32_rr(SCR3, R8);
    a.jcc(Cc::Ne, keep);
    clear(&mut a);
    a.buf.bind(keep);
    for (offset, register) in [(0, TOKEN), (8, SPAN), (16, COST)] {
        a.mov_rm64(SCR0, Rdi, offset);
        a.movq_xmm_gpr(register, SCR0);
        prepend(&mut a, register);
    }
    a.lea(Rdi, Rdi, 24);
    a.sub_ri32(SCR3, 1);
    a.jcc(Cc::Ne, next);
    a.mov32_rr(R8, SCR2);
    probe(&mut a, miss);
    a.pop(Rdi);
    a.mov_mr64(Rdi, 0, SCR2);
    a.mov_mr64(Rdi, 8, Rcx);
    a.mov32_rr(SCR0, R9);
    a.ret();
    a.buf.bind(miss);
    a.pop(Rdi);
    a.xor32_rr(SCR0, SCR0);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: SysV arguments are rows, positive count, query, output, and
    // number of rows to keep after a reset. Only caller-saved registers change.
    let lookup: unsafe extern "C" fn(*const [u64; 3], u32, u32, *mut u64, u32) -> u32 =
        unsafe { core::mem::transmute(entry) };
    let mut rows: Vec<_> = (0..24u64)
        .map(|i| {
            let input = 0xff00_0000 + i * 8;
            let output = 0x8000_0000 + i * 32;
            [
                input << 32 | (output + 1),
                (1024 + 32 * i) << 32 | output,
                (i * 8) << 32 | (512 - i),
            ]
        })
        .collect();
    // Duplicate an input across banks and feed an earlier output back as an input.
    rows[22][0] = (rows[9][0] & !0xffff_ffff) | (rows[22][0] & 0xffff_ffff);
    rows[23][0] = (rows[10][0] - 1) << 32 | (rows[23][0] & 0xffff_ffff);
    for n in 1..=rows.len() {
        for reset in [0, 1, 7, 8, 9, 15, 16] {
            let count = if reset == 0 || reset > n {
                n.min(16)
            } else {
                reset
            };
            let live = &rows[n - count..n];
            for row in &rows {
                for key in [(row[0] >> 32) as u32, row[0] as u32 - 1] {
                    let expected = live
                        .iter()
                        .rev()
                        .find(|r| (r[0] >> 32) as u32 == key || r[0] as u32 == key + 1);
                    let mut out = [0u64; 2];
                    // SAFETY: n is nonzero and both slices cover the full access.
                    let result = unsafe {
                        lookup(rows.as_ptr(), n as u32, key, out.as_mut_ptr(), reset as u32)
                    };
                    assert_eq!(
                        (result, out),
                        expected.map_or((0, [0, 0]), |r| (r[0] as u32 - 1, [r[1], r[2]])),
                        "n={n} reset={reset} key={key}"
                    );
                }
            }
        }
    }
}
