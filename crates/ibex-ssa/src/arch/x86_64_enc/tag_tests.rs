use super::{Cc, Gpr::*, X64Asm};
use crate::abi::{VAL_PTAG_BIGINT, VAL_PTAG_MASK, VAL_PTAG_OBJECT, VAL_PTAG_STRING};
use crate::arch::{CodeBuf, Section, x86_64_call};
use crate::driver_jit::JitEngine;

#[derive(Clone, Copy, PartialEq, Eq)]
enum AfterLoad {
    Adjacent,
    OtherSlot,
    AliasedWrite,
    Callback,
    Join,
    Rewind,
    TaggedRegister,
    Far,
}

#[test]
fn private_slot_tags_pin_the_exact_load_across_aliases_calls_and_joins() {
    let mut jit = JitEngine::new(Default::default());
    for tag in [
        VAL_PTAG_OBJECT,
        VAL_PTAG_STRING,
        VAL_PTAG_BIGINT,
        0x3467u64 << 48,
    ] {
        for enable in [false, true] {
            for base in [R15, Rbp] {
                for gap in [
                    AfterLoad::Adjacent,
                    AfterLoad::OtherSlot,
                    AfterLoad::AliasedWrite,
                    AfterLoad::Callback,
                    AfterLoad::Join,
                    AfterLoad::Rewind,
                    AfterLoad::TaggedRegister,
                    AfterLoad::Far,
                ] {
                    let mut buf = CodeBuf::new();
                    buf.memory_tags = enable;
                    let start = buf.new_label();
                    let miss = buf.new_label();
                    let callback = buf.new_label();
                    let mut a = X64Asm::new(&mut buf);
                    a.push(base);
                    a.mov_rr(base, Rdi);
                    if gap == AfterLoad::Far {
                        a.jmp(start);
                        a.buf.set_section(Section::Far);
                    }
                    a.buf.bind(start);
                    let before_load = a.buf.cur_buf().len();
                    if gap == AfterLoad::TaggedRegister {
                        a.mov_rm64(Rax, Rdi, 8);
                    } else {
                        a.mov_private_slot64(Rax, base, 8);
                    }
                    match gap {
                        AfterLoad::OtherSlot => a.mov_private_slot64(Rax, base, 0),
                        AfterLoad::AliasedWrite => a.mov_mr64(Rdi, 8, Rdx),
                        AfterLoad::Callback => a.call_rel(callback),
                        AfterLoad::Rewind => {
                            let old_end = a.buf.hot.len();
                            a.buf.truncate_hot(before_load);
                            a.mov_rr(Rax, Rdx);
                            assert!(a.buf.hot.len() <= old_end);
                            a.buf.hot.resize(old_end, 0x90);
                        }
                        AfterLoad::Join => {
                            let after = a.buf.new_label();
                            a.buf.bind(after);
                        }
                        _ => {}
                    }
                    let end = a.buf.cur_buf().len();
                    x86_64_call::check_tag(&mut a, tag);
                    let use_slot =
                        enable && matches!(gap, AfterLoad::Adjacent | AfterLoad::OtherSlot);
                    assert_eq!(a.buf.cur_buf()[end] == 0x66, use_slot);
                    a.mov_mr64(Rsi, 0, Rax);
                    a.jcc(Cc::Ne, miss);
                    a.mov_ri32(Rax, 1);
                    a.pop(base);
                    a.ret();
                    a.buf.bind(miss);
                    a.xor32_rr(Rax, Rax);
                    a.pop(base);
                    a.ret();
                    a.buf.bind(callback);
                    a.mov_mr64(Rdi, 8, Rdx);
                    a.ret();
                    let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
                    // Both pointers stay valid, and the callback only replaces the second source word.
                    let check: unsafe extern "C" fn(*mut u64, *mut u64, u64) -> u32 =
                        unsafe { core::mem::transmute(entry) };
                    for word in 0..=u16::MAX {
                        let original = (u64::from(word) << 48) | 0x1234_8765_4321;
                        let other = original ^ (1u64 << 48);
                        let mut slots = [other, original];
                        let mut saved = 0;
                        let expected = if matches!(gap, AfterLoad::OtherSlot | AfterLoad::Rewind) {
                            other
                        } else {
                            original
                        };
                        let result = unsafe { check(slots.as_mut_ptr(), &mut saved, other) };
                        assert_eq!(result, u32::from(expected & VAL_PTAG_MASK == tag));
                        assert_eq!(saved, expected);
                        if matches!(gap, AfterLoad::AliasedWrite | AfterLoad::Callback) {
                            assert_eq!(slots[1], other);
                        }
                    }
                }
            }
        }
    }
}
