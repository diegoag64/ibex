//! @ref LLP 0032.002#2.2 — initialize the exact register window before publishing a call.
use super::*;
use crate::arch::Label;

// SCR1 points at the callee registers. SCR0 is argc and RDI is the
// register count, including arguments. Only the unused suffix is writable.
pub(super) fn fill(a: &mut X64Asm<'_>) {
    a.mov_ri64(SCR3, VAL_ETAG_UNDEFINED);
    let lbl_fill_done = a.buf.new_label();
    let lbl_fill_16 = a.buf.new_label();
    let lbl_fill_tail = a.buf.new_label();
    a.cmp32_rr(Gpr::Rdi, SCR0);
    a.jcc(Cc::Be, lbl_fill_done);
    let wide = std::env::var_os("IBEX_JIT_NO_WIDE_FILL").is_none();
    #[cfg(all(unix, target_arch = "x86_64"))]
    let vector = wide
        && std::is_x86_feature_detected!("avx512f")
        && std::env::var_os("IBEX_JIT_NO_ZMM_FILL").is_none();
    #[cfg(not(all(unix, target_arch = "x86_64")))]
    let vector = false;
    #[cfg(all(unix, target_arch = "x86_64"))]
    if vector {
        fill_vectors(a, lbl_fill_done);
    }
    a.movq_xmm_gpr(F_SCR0, SCR3);
    a.punpcklqdq(F_SCR0, F_SCR0); // F_SCR0 = [ETAG_UNDEFINED, ETAG_UNDEFINED]
    fill_short_frame(a, lbl_fill_done);
    // @ref LLP 0032.002#2.2 — initialize exactly the unused callee registers
    // Step backwards eight slots at a time until fewer than eight
    // remain. The existing pair and odd tail handle that remainder.
    if wide && !vector {
        let fill_eight = a.buf.new_label();
        a.lea(SCR2, SCR0, 8);
        a.cmp32_rr(Gpr::Rdi, SCR2);
        a.jcc(Cc::B, lbl_fill_16);
        a.buf.bind(fill_eight);
        a.sub_ri32(Gpr::Rdi, 8);
        for i in [0, 16, 32, 48] {
            a.movdqu_mr_sib(SCR1, Gpr::Rdi, 8, i, F_SCR0);
        }
        a.cmp32_rr(Gpr::Rdi, SCR2);
        a.jcc(Cc::Ae, fill_eight);
        a.cmp32_rr(Gpr::Rdi, SCR0);
        a.jcc(Cc::E, lbl_fill_done);
    }
    a.buf.bind(lbl_fill_16);
    a.lea(SCR2, SCR0, 2); // argc + 2 (uses SCR2 as scratch; reloaded right below)
    a.cmp32_rr(Gpr::Rdi, SCR2);
    a.jcc(Cc::B, lbl_fill_tail);
    a.sub_ri32(Gpr::Rdi, 2);
    a.movdqu_mr_sib(SCR1, Gpr::Rdi, 8, 0, F_SCR0);
    a.cmp32_rr(Gpr::Rdi, SCR0);
    a.jcc(Cc::A, lbl_fill_16);
    a.jmp(lbl_fill_done);
    a.buf.bind(lbl_fill_tail);
    a.sub_ri32(Gpr::Rdi, 1);
    a.mov_mr64_sib(SCR1, Gpr::Rdi, 8, 0, SCR3);
    a.buf.bind(lbl_fill_done);
}

// @ref LLP 0032.002#2.2 — fill the first eight slots, then work back
// from the end. Only identical undefined values can overlap.
#[cfg(all(unix, target_arch = "x86_64"))]
fn fill_vectors(a: &mut X64Asm<'_>, done: Label) {
    const _: () = {
        assert!(SCR0 as u8 == Gpr::Rax as u8);
        assert!(SCR1 as u8 == Gpr::R11 as u8);
        assert!(SCR3 as u8 == Gpr::Rsi as u8);
    };
    let short = a.buf.new_label();
    let more = a.buf.new_label();
    a.lea(SCR2, SCR0, 8);
    a.cmp32_rr(Gpr::Rdi, SCR2);
    a.jcc(Cc::B, short);
    // VPBROADCASTQ zmm16,rsi and VMOVDQU64 [r11+rax*8],zmm16 preserve flags.
    a.buf.emit_bytes(&[0x62, 0xe2, 0xfd, 0x48, 0x7c, 0xc6]);
    a.buf
        .emit_bytes(&[0x62, 0xc1, 0xfe, 0x48, 0x7f, 0x04, 0xc3]);
    a.jcc(Cc::E, done);
    a.buf.bind(more);
    a.sub_ri32(Gpr::Rdi, 8);
    // VMOVDQU64 [r11+rdi*8],zmm16
    a.buf
        .emit_bytes(&[0x62, 0xc1, 0xfe, 0x48, 0x7f, 0x04, 0xfb]);
    a.cmp32_rr(Gpr::Rdi, SCR2);
    a.jcc(Cc::A, more);
    a.jmp(done);
    a.buf.bind(short);
}

// @ref LLP 0032.002#2.2 — SCR1 points at the callee registers. The unused
// range [SCR0, rdi) contains four to eight slots on this path. Its first
// and last four slots cover it exactly, even when the stores overlap.
fn fill_short_frame(a: &mut X64Asm<'_>, done: Label) {
    if std::env::var_os("IBEX_JIT_NO_SHORT_FILL").is_some() {
        return;
    }
    let other = a.buf.new_label();
    a.lea(SCR2, SCR0, 4);
    a.cmp32_rr(Gpr::Rdi, SCR2);
    a.jcc(Cc::B, other);
    a.lea(SCR2, SCR0, 8);
    a.cmp32_rr(Gpr::Rdi, SCR2);
    a.jcc(Cc::A, other);
    for i in [0, 16] {
        a.movdqu_mr_sib(SCR1, SCR0, 8, i, F_SCR0);
        a.movdqu_mr_sib(SCR1, Gpr::Rdi, 8, i - 32, F_SCR0);
    }
    a.jmp(done);
    a.buf.bind(other);
}

#[cfg(all(test, unix, target_arch = "x86_64"))]
#[test]
fn frame_fill_keeps_arguments_and_next_frame_intact() {
    // The first two words describe the range. Leave canaries on both sides.
    let mut buf = crate::arch::CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    a.mov_rm32(SCR0, Gpr::Rdx, 0);
    a.mov_rm32(Gpr::Rdi, Gpr::Rdx, 8);
    a.lea(SCR1, Gpr::Rdx, 16);
    fill(&mut a);
    a.xor32_rr(SCR0, SCR0);
    a.ret();
    let mut engine = crate::driver_jit::JitEngine::new(crate::CompileConfig::default());
    let entry = engine.publish_code(&buf.finish().unwrap().0).unwrap();
    for argc in 0..=96 {
        for regs in argc..=96 {
            let mut words = [42u64; 100];
            words[0] = argc as u64;
            words[1] = regs as u64;
            let mut expected = words;
            expected[2 + argc..2 + regs].fill(VAL_ETAG_UNDEFINED);
            // SAFETY: this leaf only accesses words through argument three.
            // Neither VM pointer is read and the engine owns the executable page.
            unsafe {
                entry(
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    words.as_mut_ptr(),
                )
            };
            assert_eq!(words, expected, "argc={argc} regs={regs}");
        }
    }
}
