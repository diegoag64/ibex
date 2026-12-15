//! @ref LLP 0032.002#2.4 — initialize every spare slot before publication.
use super::*;
const EMPTY_PAIR: u64 = SV_EMPTY_BITS as u64 * 0x1_0000_0001;

// @ref LLP 0032.002#2.4 — load the sentinel once for a long fill. The straight-line tail can retain
// the same XMM scratch until it finishes initializing the second, still-private receiver.
pub(super) fn initialize_record_slots(
    a: &mut X64Asm<'_>,
    index: Gpr,
    start: i32,
    end: i32,
    allow_wide: bool,
) -> bool {
    let [fp0, _] = a.buf.record_fp;
    let wide = end - start >= 32 && allow_wide && a.try_movddup_literal(fp0, EMPTY_PAIR);
    fill_spare_slots(a, index, start, end, wide);
    wide
}

pub(super) fn fill_spare_slots(
    a: &mut X64Asm<'_>,
    index: Gpr,
    mut start: i32,
    end: i32,
    wide: bool,
) {
    let [fp0, _] = a.buf.record_fp;
    if wide && end - start >= 16 {
        for offset in (start..=end - 16).step_by(16) {
            a.movdqu_mr_sib(R_CAGE, index, 1, offset, fp0);
        }
        // Cover a partial final group by overlapping the identical sentinel.
        if (end - start) % 16 != 0 {
            a.movdqu_mr_sib(R_CAGE, index, 1, end - 16, fp0);
        }
    } else {
        a.mov_ri64(SCR0, EMPTY_PAIR);
        if start % 8 != 0 {
            a.mov_mr32_sib(R_CAGE, index, 1, start, SCR0);
            start += 4;
        }
        for offset in (start..end).step_by(8) {
            a.mov_mr64_sib(R_CAGE, index, 1, offset, SCR0);
        }
    }
}

#[cfg(test)]
#[test]
fn empty_slot_fills_preserve_child_and_tail_canaries() {
    use crate::arch::CodeBuf;
    use crate::driver_jit::JitEngine;

    let mut jit = JitEngine::new(Default::default());
    let mut scalar = None;
    for (allow_wide, pool_len, expected_wide, low_scratch) in [
        (false, Some(0), false, false),
        (true, None, false, false),
        (true, Some(64), false, false),
        (true, Some(0), true, false),
        (true, Some(0), true, true),
    ] {
        let mut buf = CodeBuf::new();
        if low_scratch {
            buf.record_fp = [Xmm::Xmm7, Xmm::Xmm6];
        }
        buf.x86_literals = pool_len.map(|n| (0..n).map(|k| (k, buf.new_label())).collect());
        let mut a = X64Asm::new(&mut buf);
        a.push(R_CAGE);
        a.mov_rr(R_CAGE, Gpr::Rdi);
        a.xor32_rr(SCR2, SCR2);
        // The child's three live fields end at 64 + 28. The tail has two
        // live fields of its own. Both ranges require an overlapping last store.
        // The parent has one live field preceding its eleven spare slots.
        let wide = initialize_record_slots(&mut a, SCR2, 20, 64, allow_wide);
        fill_spare_slots(&mut a, SCR2, 64 + 28, 64 + 64, wide);
        assert_eq!(wide, expected_wide);
        a.mov_ri32(SCR1, 128);
        fill_spare_slots(&mut a, SCR1, 24, 64, wide);
        a.pop(R_CAGE);
        a.ret();

        let (bytes, hot) = buf.finish().unwrap();
        let load: &[u8] = if low_scratch {
            &[0xf2, 0x0f, 0x12, 0x3d]
        } else {
            &[0xf2, 0x44, 0x0f, 0x12, 0x35]
        };
        let duplicates = bytes[..hot].windows(load.len()).filter(|op| *op == load).count();
        assert_eq!(duplicates, usize::from(wide));
        if !wide {
            assert_eq!(
                scalar.get_or_insert_with(|| bytes[..hot].to_vec()),
                &bytes[..hot]
            );
        } else if !std::is_x86_feature_detected!("sse3") {
            continue;
        }
        let entry = jit.publish_code(&bytes).unwrap();
        // SAFETY: this fragment accepts a buffer pointer in RDI and preserves
        // its callee-saved cage register. Every other register used is scratch.
        let fill: unsafe extern "C" fn(*mut u32) = unsafe { std::mem::transmute(entry) };
        let mut words = [0x1234_5678_u32; 54];
        let mut expected = words;
        for offset in (20..64).chain(92..128).chain(152..192).step_by(4) {
            expected[1 + offset / 4] = SV_EMPTY_BITS;
        }
        // SAFETY: a one-word skew exercises unaligned stores within this array.
        unsafe { fill(words.as_mut_ptr().add(1)) };
        assert_eq!(words, expected);
    }
}

#[cfg(test)]
#[test]
fn child_tail_keeps_the_live_zero_and_the_following_empty_slot() {
    use crate::arch::CodeBuf;
    use crate::driver_jit::JitEngine;

    let mut jit = JitEngine::new(Default::default());
    for (tail, pool) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut buf = CodeBuf::new();
        buf.x86_literals = pool.then(Vec::new);
        let mut a = X64Asm::new(&mut buf);
        a.push(Gpr::Rbp);
        a.push(R_CAGE);
        a.mov_rr(R_CAGE, Gpr::Rdi);
        // Model the two saved parent words at offsets 144 and 136.
        a.lea(Gpr::Rbp, Gpr::Rdi, 144 - OFF_TMP_OUT);
        a.xor32_rr(SCR2, SCR2);
        Child::fill(&mut a, tail);
        let start = if tail { 96 } else { 92 };
        initialize_record_slots(&mut a, SCR2, start, 128, std::is_x86_feature_detected!("sse3"));
        a.pop(R_CAGE);
        a.pop(Gpr::Rbp);
        a.ret();

        let (bytes, _) = buf.finish().unwrap();
        let entry = jit.publish_code(&bytes).unwrap();
        // SAFETY: the fragment preserves both callee-saved registers and
        // only accesses the first 152 bytes of the supplied buffer.
        let fill: unsafe extern "C" fn(*mut u32) = unsafe { std::mem::transmute(entry) };
        let mut words = std::array::from_fn::<_, 40, _>(|i| 100 + i as u32);
        let mut expected = words;
        expected[1..3].copy_from_slice(&words[37..39]);
        expected[3..5].copy_from_slice(&words[35..37]);
        expected[5] = 64;
        expected[6..17].fill(SV_EMPTY_BITS);
        expected[21..24].fill(SV_TAG_SMI);
        expected[24..33].fill(SV_EMPTY_BITS);
        // SAFETY: skew the destination by one word, leaving 156 accessible bytes.
        unsafe { fill(words.as_mut_ptr().add(1)) };
        assert_eq!(words, expected, "tail={tail} pool={pool}");
    }
}
