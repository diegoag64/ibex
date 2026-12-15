use super::*;
use crate::{arch::CodeBuf, driver_jit::JitEngine};

const MISS: u32 = u32::MAX;
type Probe = unsafe extern "C" fn(*const u32) -> u32;

fn publish(jit: &mut JitEngine, checked: bool, path: &[Global]) -> Probe {
    let mut buf = CodeBuf::new();
    buf.checked_chain_nulls = checked;
    let miss = buf.new_label();
    let done = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.push(R_CAGE);
    a.mov_rr(R_CAGE, Gpr::Rdi);
    a.mov_ri32(SCR0, 32);
    Global::load_chain(&mut a, path.iter().copied(), miss, |_, _, _| {});
    a.jmp(done);
    a.buf.bind(miss);
    a.mov_ri32(SCR0, -1);
    a.buf.bind(done);
    a.pop(R_CAGE);
    a.ret();
    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: the published SysV leaf takes a cage pointer and returns EAX.
    // The test keeps its engine alive and supplies storage for every selected offset.
    unsafe { core::mem::transmute(entry) }
}

#[test]
fn checked_links_validate_the_sentinel_each_receiver_and_the_last_value() {
    let mut jit = JitEngine::new(Default::default());
    let path = [
        Global::Inline(ObjectSlot { shape: 11, slot: 0 }),
        Global::Overflow {
            shape: 12,
            slot: 1,
            cap: 1,
        },
        Global::Inline(ObjectSlot { shape: 13, slot: 0 }),
    ];
    let baseline = publish(&mut jit, false, &path);
    let checked = publish(&mut jit, true, &path);
    let short = publish(&mut jit, true, &path[..2]);
    let mut cage = [0u32; 48];
    let header = (1 << 16) | u32::from(CELL_OBJECT);
    for (offset, shape) in [(32, 11), (64, 12), (96, 13)] {
        cage[offset / 4] = header;
        cage[(offset + 4) / 4] = shape;
    }
    cage[(32 + 16) / 4] = 64;
    cage[(64 + 8) / 4] = 128;
    cage[(128 + 8) / 4] = 2;
    cage[(128 + 20) / 4] = 96;
    cage[(96 + 16) / 4] = 160;
    let run = |entry: Probe, words: &[u32; 48]| {
        // SAFETY: all possible object offsets in this fixture are inside `words`.
        unsafe { entry(words.as_ptr()) }
    };
    for entry in [baseline, checked] {
        assert_eq!(run(entry, &cage), 160);
        for (off, value) in [
            (32, 0),
            (68, 11),
            (64, u32::from(CELL_OBJECT)),
            (72, 0),
            (136, 1),
        ] {
            let mut changed = cage;
            changed[off / 4] = value;
            assert_eq!(run(entry, &changed), MISS);
        }
        for off in [48, 148, 112] {
            for tag in 0..=7 {
                let mut changed = cage;
                changed[off / 4] = if tag == 0 { 0 } else { 160 | tag };
                assert_eq!(run(entry, &changed), MISS, "field {off}, tag {tag}");
            }
        }
    }
    // A snapshot can restore arbitrary bytes in the reserved prefix, including
    // a fully plausible next receiver at offset zero. The long path must replay.
    cage[0] = header;
    cage[1] = 12;
    cage[2] = 128;
    assert_eq!(run(baseline, &cage), 160);
    assert_eq!(run(checked, &cage), MISS);
    assert_eq!(run(short, &cage), 96);
    cage[48 / 4] = 0;
    assert_eq!(run(checked, &cage), MISS);
    assert_eq!(run(baseline, &cage), MISS);
}
