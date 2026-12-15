//! @ref LLP 0032.001#2.3 — the two lowest SmallValue tags share an expansion.

use super::*;

// SCR0 holds the compact value and SCR1 its tag. Leave both intact on a miss.
pub(super) fn combined(a: &mut X64Asm<'_>) {
    expand_pointer(a, |a| a.ret());
}

pub(in crate::arch) fn expand_pointer(a: &mut X64Asm<'_>, on_hit: impl FnOnce(&mut X64Asm<'_>)) {
    const {
        assert!(SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
        assert!((!SV_TAG_OBJECT as u64) << 49 == VAL_PTAG_OBJECT);
        assert!((!SV_TAG_STRING as u64) << 49 == VAL_PTAG_STRING);
    }
    let other = a.buf.new_label();
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32);
    a.jcc(Cc::A, other);
    a.and32_ri(SCR0, !SV_TAG_MASK);
    a.not32(SCR1);
    a.shl_imm(SCR1, 49);
    a.or_rr(SCR0, SCR1);
    on_hit(a);
    a.buf.bind(other);
}

pub(super) fn separate(a: &mut X64Asm<'_>) {
    for (small, full) in [(SV_TAG_OBJECT, VAL_PTAG_OBJECT), (SV_TAG_STRING, VAL_PTAG_STRING)] {
        let next = a.buf.new_label();
        a.cmp32_ri(SCR1, small as i32);
        a.jcc(Cc::Ne, next);
        a.and32_ri(SCR0, !SV_TAG_MASK);
        a.mov_ri64(SCR1, full);
        a.or_rr(SCR0, SCR1);
        a.ret();
        a.buf.bind(next);
    }
}

#[cfg(all(test, unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn pointer_tags_expand_and_other_tags_fall_through_unchanged() {
    let mut jit = crate::driver_jit::JitEngine::new(Default::default());
    for emit in [combined, separate] {
        let mut buf = CodeBuf::new();
        let mut a = X64Asm::new(&mut buf);
        a.mov_rr(SCR0, Gpr::Rdi);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        emit(&mut a);
        // On fallthrough return both the low word and the extracted tag.
        a.shl_imm(SCR1, 32);
        a.or_rr(SCR0, SCR1);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this leaf takes one word in RDI and returns a word in RAX,
        // touches only caller-saved registers and never dereferences a value.
        // The engine owns its code until all calls have returned.
        let expand: extern "C" fn(u64) -> u64 = unsafe { core::mem::transmute(entry) };
        for offset in [0_u64, 8, 0x7fff_fff8, 0x8000_0000, 0xffff_fff8] {
            for tag in 0..=u64::from(SV_TAG_MASK) {
                let expected = match tag {
                    0 => VAL_PTAG_OBJECT | offset,
                    1 => VAL_PTAG_STRING | offset,
                    _ => (tag << 32) | offset | tag,
                };
                assert_eq!(expand(offset | tag), expected);
                if tag <= 1 {
                    assert_eq!(expand(0xffff_ffff_0000_0000 | offset | tag), expected);
                }
            }
        }
    }
}
