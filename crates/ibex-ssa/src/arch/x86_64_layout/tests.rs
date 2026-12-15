use super::*;
use crate::arch::{
    CodeBuf, Section,
    x86_64_enc::{Cc, Gpr::*, X64Asm},
};
use crate::driver_jit::JitEngine;

#[test]
fn moved_blocks_preserve_shared_guards_calls_literals_and_both_outcomes() {
    check_placement(Section::Hot);
    check_placement(Section::Replay);
}

fn check_placement(alternate: Section) {
    let mut buffer = CodeBuf::new();
    buffer.nearby_jumps = true;
    buffer.short_guards = true;
    buffer.layout_stops = Some(Vec::new());
    let [failed, other, helper, value, done] = std::array::from_fn(|_| buffer.new_label());
    let mut a = X64Asm::new(&mut buffer);
    a.cmp32_ri(Rdi, 0);
    a.jcc(Cc::E, failed);
    a.cmp32_ri(Rdi, 1);
    a.jcc(Cc::E, failed);
    a.cmp32_ri(Rdi, 2);
    a.jcc(Cc::E, other);
    a.call_rel(helper);
    a.jmp(done);
    a.buf.set_section(alternate);
    a.buf.bind(other);
    a.mov_ri32(Rax, 17);
    if alternate == Section::Replay {
        a.jmp(done);
        a.buf.set_section(Section::Hot);
    }
    a.buf.bind(done);
    a.ret();
    a.buf.hot.resize(MIN_HOT, 0x90);
    a.buf.set_section(Section::Far);
    a.buf.bind(failed);
    a.mov_ri32(Rax, 23);
    a.ret();
    a.buf.bind(helper);
    a.lea_rip_label(Rax, value);
    a.mov_rm32(Rax, Rax, 0);
    a.ret();
    a.buf.set_section(Section::Replay);
    a.buf.bind(value);
    a.buf.emit_u32(91);

    let mut plan = None;
    let (original, _, _) = buffer.finish_for_layout(&[], Some(&mut plan)).unwrap();
    let plan = plan.unwrap();
    let count = plan.offsets().count();
    let mut marks = Vec::new();
    for index in 0..count {
        // pushfq; inc dword ptr [rsi+offset]; popfq. The caller owns all counters.
        let mut mark = vec![0x9c, 0xff, 0x86];
        mark.extend_from_slice(&(4 * u32::try_from(index).unwrap()).to_le_bytes());
        mark.push(0x9d);
        marks.push(mark);
    }
    let trained = plan
        .mark_original(
            &original,
            |i| marks[i].len(),
            |i, out| out.extend_from_slice(&marks[i]),
        )
        .unwrap();
    let mut engine = JitEngine::new(Default::default());
    let mut counts = vec![0u32; count];
    let mut run = |image: &[u8], inputs: &[u32], counts: &mut [u32]| {
        let entry = engine.publish_code(image).unwrap();
        // SAFETY: this test emits two SysV arguments and an integer result.
        // Every possible mark addresses a live, aligned counter in this slice.
        let invoke: unsafe extern "C" fn(u32, *mut u32) -> u32 =
            unsafe { core::mem::transmute(entry) };
        for &input in inputs {
            let expected = match input {
                0 | 1 => 23,
                2 => 17,
                _ => 91,
            };
            assert_eq!(unsafe { invoke(input, counts.as_mut_ptr()) }, expected);
        }
    };
    run(&trained, &[2, 2, 2, 2, 2, 0, 1, 3], &mut counts);
    assert_eq!(counts[0], 8);
    assert!(counts.contains(&1));
    let moved = plan.place(&original, &counts).unwrap();
    run(&moved, &[0, 1, 2, 3, u32::MAX], &mut counts);
    assert!(plan.place(&original, &counts[..count - 1]).is_none());
}

#[test]
fn layout_declines_an_interior_target_and_a_malformed_far_fixup() {
    let bytes = [0u8; 32];
    let branch = Relocation::Branch {
        start: 0,
        end: 6,
        condition: Some(4),
        target: 3,
    };
    assert!(Plan::from_code(&bytes, 16, &[branch], &[]).is_none());
    let far = Relocation::Branch {
        start: 16,
        end: 18,
        condition: Some(4),
        target: 0,
    };
    assert!(Plan::from_code(&bytes, 16, &[far], &[]).is_none());
}
