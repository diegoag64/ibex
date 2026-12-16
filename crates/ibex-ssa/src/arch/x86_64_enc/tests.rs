#[test]
fn shared_literals_relocate_after_shortening_and_cold_code() {
    use super::{CodeBuf, Gpr, X64Asm};
    use crate::arch::Section;

    let bits = 0x1234_5678_0004_0002;
    let mut b = CodeBuf::new();
    b.x86_literals = Some(Vec::new());
    b.nearby_jumps = true;
    let target = b.new_label();
    let mut a = X64Asm::new(&mut b);
    a.jmp(target);
    a.mov_ri64(Gpr::R9, bits);
    a.mov_ri64(Gpr::Rax, bits);
    b.bind(target);
    b.emit_u8(0xc3);
    b.set_section(Section::Far);
    b.emit_u8(0xc3);
    X64Asm::new(&mut b).mov_ri64(Gpr::Rax, bits);

    let (bytes, hot) = b.finish().unwrap();
    assert_eq!(&bytes[..5], &[0xeb, 14, 0x4c, 0x8b, 0x0d]);
    assert_eq!(&bytes[9..12], &[0x48, 0x8b, 0x05]);
    assert_eq!(hot, 32);
    assert_eq!(&bytes[hot..hot + 3], &[0xc3, 0x48, 0xb8]);
    assert_eq!(&bytes[hot + 3..hot + 11], &bits.to_le_bytes());
    for end in [9, 16] {
        let disp = i32::from_le_bytes(bytes[end - 4..end].try_into().unwrap());
        assert_eq!(end as i32 + disp, 48);
    }
    assert_eq!(&bytes[48..], &bits.to_le_bytes());
}

#[test]
fn cold_record_replay_requires_its_continuation() {
    let mut buf = CodeBuf { cold_replay: true, ..CodeBuf::new() };
    let miss = buf.new_label();
    let done = buf.new_label();
    X64Asm::new(&mut buf).begin_replay(miss, done);
    assert_eq!(buf.finish().unwrap_err(), "unbound record replay continuation");
}

#[test]
fn cold_record_replay_preserves_nested_guards_and_the_far_helper_return() {
    use super::super::Section;

    fn target(code: &[u8], at: usize, width: usize) -> usize {
        let end = at + width;
        let delta = i32::from_le_bytes(code[end - 4..end].try_into().unwrap());
        end.checked_add_signed(delta as isize).unwrap()
    }

    for cold_replay in [false, true] {
        let mut buf = CodeBuf { cold_replay, nearby_jumps: cold_replay, ..CodeBuf::new() };
        let [entry, hit, miss, inner, far, resume, inner_done, done] =
            std::array::from_fn(|_| buf.new_label());
        let mut a = X64Asm::new(&mut buf);
        if cold_replay {
            a.jcc(Cc::E, hit);
        }
        a.buf.bind(entry);
        a.jcc(Cc::Ne, miss);
        a.buf.bind(hit);
        a.begin_replay(miss, done);
        a.jcc(Cc::L, inner);
        a.begin_replay(inner, inner_done);
        a.jcc(Cc::E, far);
        a.buf.set_section(Section::Far);
        a.buf.bind(far);
        a.jmp(resume);
        a.buf.set_section(Section::Hot);
        a.buf.bind(resume);
        a.mov_ri32(Gpr::Rax, 7);
        a.buf.bind(inner_done);
        a.buf.bind(done);
        a.ret();

        let (code, labels) = buf
            .finish_with_labels(&[entry, hit, miss, inner, far, resume, inner_done, done])
            .unwrap();
        let [entry, hit, miss, inner, far, resume, inner_done, done]: [usize; 8] =
            labels.try_into().unwrap();
        assert_eq!(target(&code, entry, 6), miss);
        assert_eq!(target(&code, miss, 6), inner);
        assert_eq!(target(&code, miss + 6, 5), inner_done);
        assert_eq!(target(&code, inner, 6), far);
        assert_eq!(inner + 6, resume);
        assert_eq!(target(&code, far, 5), resume);
        assert_eq!(code[done], 0xc3);
        if cold_replay {
            assert_eq!(entry, 2);
            assert_eq!(2 + usize::from(code[1]), hit);
            assert_eq!(hit, done);
            assert!(far < miss);
            assert_eq!(target(&code, inner_done, 5), done);
        } else {
            assert_eq!(target(&code, hit, 5), done);
            assert_eq!(inner_done, done);
        }
    }
}

#[test]
fn full_literal_pool_reuses_existing_words_and_keeps_new_immediates_inline() {
    use super::{CodeBuf, Gpr, X64Asm};

    let mut b = CodeBuf::new();
    b.x86_literals = Some(Vec::new());
    let mut a = X64Asm::new(&mut b);
    for word in 0x8000..0x8040 {
        a.mov_ri64(Gpr::Rax, word << 48);
    }
    let end = a.buf.hot.len();
    a.mov_ri64(Gpr::Rax, 0x8040_0000_0000_0000);
    a.mov_ri64(Gpr::Rax, 0x8000_0000_0000_0000);
    assert_eq!(&a.buf.hot[end..end + 2], &[0x48, 0xb8]);
    assert_eq!(&a.buf.hot[end + 10..end + 13], &[0x48, 0x8b, 0x05]);
    assert_eq!(a.buf.x86_literals.as_ref().unwrap().len(), 64);
}

use super::*;

#[test]
fn compact_mask_brings_a_forward_guard_into_byte_range() {
    for compact in [false, true] {
        let mut buf = CodeBuf {
            compact_immediates: compact,
            nearby_jumps: true,
            ..CodeBuf::new()
        };
        let end = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.jcc(Cc::Ne, end);
        a.and32_ri(Gpr::Rbx, 7);
        a.buf.emit_bytes(&[0x90; 124]);
        a.buf.bind(end);
        let (code, offsets) = buf.finish_with_labels(&[end]).unwrap();
        if compact {
            assert_eq!(&code[..5], &[0x75, 127, 0x83, 0xe3, 7]);
            assert_eq!(offsets, [129]);
        } else {
            assert_eq!(&code[..6], &[0x0f, 0x85, 130, 0, 0, 0]);
            assert_eq!(offsets, [136]);
        }
    }
}

#[test]
fn immediate_masks_retain_the_sign_flag_and_select_the_low_byte() {
    let mut buf = CodeBuf { compact_immediates: true, ..CodeBuf::new() };
    let mut a = X64Asm::new(&mut buf);
    a.test64_ri(Gpr::Rax, 127);
    a.test32_ri(Gpr::Rdx, 7);
    a.test32_ri(Gpr::Rsi, 7);
    a.test64_ri(Gpr::R12, 0);
    a.test32_ri(Gpr::Rax, 128);
    a.test64_ri(Gpr::Rax, -128);
    assert_eq!(buf.hot, [
        0xa8, 127, 0xf6, 0xc2, 7, 0x40, 0xf6, 0xc6, 7, 0x41, 0xf6, 0xc4, 0,
        0xf7, 0xc0, 128, 0, 0, 0, 0x48, 0xf7, 0xc0, 128, 255, 255, 255,
    ]);
}

#[test]
fn bitwise_immediates_require_the_full_sign_extension() {
    let mut buf = CodeBuf { compact_immediates: true, ..CodeBuf::new() };
    let mut a = X64Asm::new(&mut buf);
    a.and32_ri(Gpr::R11, (-128_i32) as u32);
    a.or32_ri(Gpr::Rbx, 127);
    a.and32_ri(Gpr::R11, 128);
    a.or32_ri(Gpr::Rbx, (-129_i32) as u32);
    a.buf.set_section(crate::arch::Section::Far);
    a.and32_ri(Gpr::R11, 7);
    a.test32_ri(Gpr::Rax, 7);
    assert_eq!(buf.hot, [
        0x41, 0x83, 0xe3, 128, 0x83, 0xcb, 127, 0x41, 0x81, 0xe3, 128, 0, 0, 0,
        0x81, 0xcb, 127, 255, 255, 255,
    ]);
    assert_eq!(buf.far, [0x41, 0x81, 0xe3, 7, 0, 0, 0, 0xf7, 0xc0, 7, 0, 0, 0]);
}

#[test]
fn child_jump_uses_the_indexed_stack_word() {
    let mut buf = CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    a.jmp_sib(Gpr::Rbp, Gpr::Rdx, -256);
    a.jmp_sib(Gpr::R12, Gpr::R9, -8);
    assert_eq!(
        buf.cur_buf(),
        &[
            0xff, 0xa4, 0x15, 0, 0xff, 0xff, 0xff, // jmp [rbp + rdx - 256]
            0x43, 0xff, 0x64, 0x0c, 0xf8, // jmp [r12 + r9 - 8]
        ]
    );
}

#[test]
fn short_guards_require_the_same_condition_exit_and_section() {
    let mut buf = CodeBuf::new();
    buf.short_guards = true;
    let miss = buf.new_label();
    let other = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.call_rel(miss);
    a.jmp(miss);
    a.jcc(Cc::Ne, miss);
    a.jcc(Cc::E, miss);
    a.jcc(Cc::Ne, other);
    a.jcc(Cc::Ne, miss);
    assert_eq!(&a.buf.hot[10..12], &[0x0f, 0x85]);
    assert_eq!(&a.buf.hot[16..18], &[0x0f, 0x84]);
    assert_eq!(&a.buf.hot[22..24], &[0x0f, 0x85]);
    assert_eq!(&a.buf.hot[28..], &[0x75, 0xec]); // 30 - 20 = 10
    a.buf.set_section(crate::arch::Section::Far);
    a.jcc(Cc::Ne, miss);
    assert_eq!(&a.buf.far[..2], &[0x0f, 0x85]);
    a.buf.bind(other);
    a.buf.emit_u8(0x90);
    a.buf.bind(miss);
    let (code, targets) = buf.finish_with_labels(&[miss, other]).unwrap();
    for (start, target) in [(10, targets[0]), (16, targets[0]), (22, targets[1])] {
        let disp = i32::from_le_bytes(code[start + 2..start + 6].try_into().unwrap());
        assert_eq!(start + 6 + disp as usize, target);
    }
}

#[test]
fn walk_guards_share_only_equality_exits_within_32_bytes() {
    for (enabled, cc, padding, shared) in [
        (true, Cc::E, 24, true),
        (true, Cc::Ne, 24, true),
        (true, Cc::Ne, 25, false),
        (true, Cc::Be, 0, false),
        (false, Cc::E, 0, false),
    ] {
        let mut buf = CodeBuf::new();
        buf.walk_guards = enabled;
        buf.nearby_jumps = true;
        let miss = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.jcc(cc, miss);
        a.buf.hot.resize(6 + padding, 0x90);
        a.jcc(cc, miss);
        let last = a.buf.hot.len();
        // A shared branch must never become the next branch's target.
        a.jcc(cc, miss);
        a.buf.set_section(crate::arch::Section::Far);
        a.buf.bind(miss);
        a.buf.emit_u8(0xc3);
        let (code, _) = buf.finish().unwrap();
        let at = 6 + padding;
        if shared {
            assert_eq!(&code[at..last], &[0x70 | cc as u8, 0xe0]);
            assert_eq!(&code[last..last + 2], &[0x0f, 0x80 | cc as u8]);
        } else {
            assert_eq!(last - at, 6);
        }
    }
}

#[test]
fn shortening_a_walk_guard_keeps_the_shared_branch_on_its_opcode() {
    let mut buf = CodeBuf::new();
    buf.walk_guards = true;
    buf.nearby_jumps = true;
    let miss = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.jcc(Cc::Ne, miss);
    a.jmp(miss);
    a.jcc(Cc::Ne, miss);
    a.buf.bind(miss);
    let (code, _) = buf.finish().unwrap();
    assert_eq!(&code[..6], &[0x75, 4, 0xeb, 2, 0x75, 0xfa]);
}

#[test]
fn short_guards_reach_exactly_128_bytes_back_and_skip_cold_fixups() {
    for (padding, expected) in [(120, vec![0x77, 0x80]), (121, vec![0x0f, 0x87, 0, 0, 0, 0])] {
        let mut buf = CodeBuf::new();
        buf.short_guards = true;
        let miss = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.jcc(Cc::A, miss);
        a.buf.hot.resize(6 + padding, 0x90);
        a.buf.set_section(crate::arch::Section::Far);
        a.jcc(Cc::A, miss);
        a.buf.set_section(crate::arch::Section::Hot);
        a.jcc(Cc::A, miss);
        assert_eq!(&a.buf.hot[6 + padding..], expected);
    }
}

#[test]
fn method_checks_preserve_width_and_the_order_of_stack_bounds() {
    let mut buf = CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    a.cmp_rm64(Gpr::Rdx, Gpr::R12, 48);
    a.cmp_rm_sib(true, Gpr::R11, Gpr::R14, Gpr::Rax, 0);
    a.cmp_rm_sib(false, Gpr::R10, Gpr::R14, Gpr::Rax, 28);
    a.cmp8_mi_sib(Gpr::R14, Gpr::Rax, 0, 8);
    a.cmp32_mi_sib(Gpr::R14, Gpr::R9, 4, 127);
    a.cmp32_mi_sib(Gpr::R14, Gpr::Rax, 20, 128);
    a.cmp32_mi(Gpr::R12, 256, -1);
    assert_eq!(
        buf.cur_buf(),
        &[
            0x49, 0x3b, 0x54, 0x24, 48, // cmp rdx, [r12 + 48]
            0x4d, 0x3b, 0x1c, 0x06, // cmp r11, [r14 + rax]
            0x45, 0x3b, 0x54, 0x06, 28, // cmp r10d, [r14 + rax + 28]
            0x41, 0x80, 0x3c, 0x06, 8, // cmp byte [r14 + rax], 8
            0x43, 0x83, 0x7c, 0x0e, 4, 127, // cmp dword [r14 + r9 + 4], 127
            0x41, 0x81, 0x7c, 0x06, 20, 128, 0, 0, 0, // full positive 128
            0x41, 0x83, 0xbc, 0x24, 0, 1, 0, 0, 0xff, // sign-extended -1
        ]
    );
}

#[test]
fn pointer_guards_compare_the_high_word_and_preserve_rax() {
    use crate::abi::{VAL_PTAG_CELL, VAL_PTAG_OBJECT, VAL_PTAG_STRING};

    for (tag, imm) in [(VAL_PTAG_STRING, 0xfc), (VAL_PTAG_OBJECT, 0xfe), (VAL_PTAG_CELL, 0xff)] {
        let mut buf = CodeBuf::new();
        crate::arch::x86_64_call::check_tag(&mut X64Asm::new(&mut buf), tag);
        assert_eq!(
            buf.cur_buf(),
            &[
                0x49, 0x89, 0xc3, // mov r11, rax
                0x49, 0xc1, 0xfb, 48, // sar r11, 48
                0x41, 0x83, 0xfb, imm, // cmp r11d, sign-extended imm8
            ]
        );
    }
}

#[test]
fn packed_offsets_use_dword_memory_operands() {
    let mut buf = CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    a.sub_rm32(Gpr::R11, Gpr::R12, 20);
    a.cmp_rm32(Gpr::Rax, Gpr::R12, 28);
    a.cmp_rm32(Gpr::R8, Gpr::Rbp, -272);
    assert_eq!(
        buf.cur_buf(),
        &[
            0x45, 0x2b, 0x5c, 0x24, 0x14, // sub r11d, [r12 + 20]
            0x41, 0x3b, 0x44, 0x24, 0x1c, // cmp eax, [r12 + 28]
            0x44, 0x3b, 0x85, 0xf0, 0xfe, 0xff, 0xff, // cmp r8d, [rbp - 272]
        ]
    );
}

#[test]
fn indexed_double_encodes_high_registers_and_displacements() {
    let mut buf = CodeBuf::new();
    let mut a = X64Asm::new(&mut buf);
    a.movsd_rm_sib(Xmm::Xmm14, Gpr::R12, Gpr::R9, 8, 0);
    a.movsd_rm_sib(Xmm::Xmm0, Gpr::R14, Gpr::Rax, 1, 5);
    a.cvttsd2si_r64_sib(Gpr::R11, Gpr::Rbx, Gpr::Rcx, 8, 8);
    assert_eq!(
        buf.cur_buf(),
        &[
            0xf2, 0x47, 0x0f, 0x10, 0x34, 0xcc, // movsd xmm14, [r12 + r9 * 8]
            0xf2, 0x41, 0x0f, 0x10, 0x44, 0x06, 5, // movsd xmm0, [r14 + rax + 5]
            0xf2, 0x4c, 0x0f, 0x2c, 0x5c, 0xcb, 8, // cvttsd2si r11, [rbx + rcx * 8 + 8]
        ]
    );
}

#[test]
fn scalar_register_copies_and_conversions_overwrite_both_lanes() {
    let mut buf = CodeBuf::new();
    let mut asm = X64Asm::new(&mut buf);
    asm.movaps_rr(Xmm::Xmm3, Xmm::Xmm3);
    asm.movaps_rr(Xmm::Xmm4, Xmm::Xmm11);
    asm.movaps_rr(Xmm::Xmm11, Xmm::Xmm4);
    asm.cvtsi2sd_r64(Xmm::Xmm10, Gpr::R9);
    asm.cvtsi2sd_r32(Xmm::Xmm7, Gpr::Rdx);
    assert_eq!(
        buf.cur_buf(),
        &[
            0x41, 0x0f, 0x28, 0xe3, // movaps xmm4, xmm11
            0x44, 0x0f, 0x28, 0xdc, // movaps xmm11, xmm4
            0x45, 0x0f, 0x57, 0xd2, // xorps xmm10, xmm10
            0xf2, 0x4d, 0x0f, 0x2a, 0xd1, // cvtsi2sd xmm10, r9
            0x0f, 0x57, 0xff, // xorps xmm7, xmm7
            0xf2, 0x0f, 0x2a, 0xfa, // cvtsi2sd xmm7, edx
        ]
    );
}

#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
#[test]
fn finite_guard_checks_every_exponent_without_the_sign_or_fraction() {
    use super::{CodeBuf, Gpr, X64Asm};
    use crate::{
        arch::x86_64::{SCR0, SCR3},
        driver_jit::JitEngine,
    };

    let mut jit = JitEngine::new(Default::default());
    for scratch in [SCR0, SCR3] {
        let mut buf = CodeBuf::new();
        let miss = buf.new_label();
        let mut a = X64Asm::new(&mut buf);
        a.mov_rr(scratch, Gpr::Rdi);
        a.guard_finite(scratch, miss);
        a.mov_ri32(SCR0, 1);
        a.ret();
        a.buf.bind(miss);
        a.xor32_rr(SCR0, SCR0);
        a.ret();
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: this SysV leaf takes the raw bits in RDI and returns
        // a predicate in EAX. The engine owns its code throughout the test.
        let check: unsafe extern "C" fn(u64) -> u32 = unsafe { core::mem::transmute(entry) };
        for high in 0..4096u64 {
            for fraction in [0, 1, 1 << 30, 1 << 31, 1 << 51, (1 << 52) - 1] {
                let bits = high << 52 | fraction;
                let expected = u32::from(f64::from_bits(bits).is_finite());
                // SAFETY: the leaf accepts all bit patterns, including tagged values.
                assert_eq!(unsafe { check(bits) }, expected, "{scratch:?} {bits:#x}");
            }
        }
    }
}
