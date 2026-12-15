use super::*;
use crate::{arch::CodeBuf, driver_jit::JitEngine};

type Read = unsafe extern "C" fn(*const u64) -> u64;
const MISS: u64 = 0xfeed_1234_9876_6543;

fn reader(jit: &mut JitEngine, untag: bool, compact: bool, section: Section) -> Read {
    let mut buf = CodeBuf::new();
    buf.offset_number_tags = untag;
    buf.compact_immediates = compact;
    let [body, miss, done] = std::array::from_fn(|_| buf.new_label());
    let mut a = X64Asm::new(&mut buf);
    a.push(R_CAGE);
    a.mov_rr(R_CAGE, Gpr::Rdi);
    a.mov_ri32(SCR2, 16);
    a.jmp(body);
    a.buf.set_section(section);
    a.buf.bind(body);
    number(&mut a, SCR2, 0, F_SCR0, miss);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.jmp(done);
    a.buf.set_section(Section::Hot);
    a.buf.bind(miss);
    a.mov_ri64(SCR0, MISS);
    a.buf.bind(done);
    a.pop(R_CAGE);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this leaf preserves the System V nonvolatile registers and
    // returns the selected binary64 bits or MISS in RAX.
    unsafe { core::mem::transmute(entry) }
}

#[test]
fn raw_numeric_field_tags_in_hot_and_outlined_arithmetic() {
    let mut jit = JitEngine::new(Default::default());
    for (untag, compact) in [(false, false), (true, false), (true, true)] {
        for section in [Section::Hot, Section::Far] {
            let code = reader(&mut jit, untag, compact, section);
            let mut cage = [0u64; 16];
            let read = |slot: u64, bits: u64, cage: &mut [u64; 16]| {
                cage[4] = slot;
                cage[9] = bits;
                // SAFETY: the owner is at byte 16, its first field at 32,
                // and every admitted boxed offset names the cell at byte 64.
                unsafe { code(cage.as_ptr()) }
            };
            for bits in [
                0,
                1 << 63,
                1,
                u64::MAX,
                0x7ff8_1234_5678_89ab,
                f64::INFINITY.to_bits(),
                (-241.5f64).to_bits(),
            ] {
                assert_eq!(
                    read(64 + u64::from(SV_TAG_BOXED_DOUBLE), bits, &mut cage),
                    bits
                );
            }
            for n in [
                -(1i32 << 28),
                -(1 << 28) + 1,
                -999,
                -1,
                0,
                1,
                999,
                (1 << 28) - 1,
            ] {
                let slot = ((n as u32) << 3) | SV_TAG_SMI;
                assert_eq!(read(u64::from(slot), 0, &mut cage), f64::from(n).to_bits());
            }
            // Exercise every possible low byte with nonzero payload bits
            // above it, including the sign bit of a negative small integer.
            for byte in 0..=255u32 {
                let word = 0x8000_0100 | byte;
                let tag = word & SV_TAG_MASK;
                if tag == SV_TAG_BOXED_DOUBLE {
                    continue; // Only the box at byte 64 is live.
                }
                let expected = if tag == SV_TAG_SMI {
                    f64::from((word as i32) >> 3).to_bits()
                } else {
                    MISS
                };
                assert_eq!(read(u64::from(word), 0, &mut cage), expected);
            }
            for tag in [0u64, 1, 2, 5, 6, 7] {
                for base in [0u64, 8, 64, 0xffff_fff8] {
                    assert_eq!(read(base | tag, 0, &mut cage), MISS);
                }
            }
        }
    }
}
