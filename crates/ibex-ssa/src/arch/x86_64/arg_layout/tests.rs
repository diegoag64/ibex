use super::*;
use crate::driver_jit::JitEngine;

const MISS: u32 = u32::MAX;
const FIRST: u32 = 0x321;
const SECOND: u32 = 0x8000_0042;

type Read = unsafe extern "C" fn(*const u32, u64, *const u32, u64) -> u32;

/// The two addresses model a GC-adjusted cage and the two tagged values model
/// the original root and its forwarded offset. Only the integer witness survives.
fn native_read(jit: &mut JitEngine, offsets: [u16; 2]) -> Read {
    let pair = [(FIRST, offsets[0]), (SECOND, offsets[1])];
    let slots = InlineSlots([pair[0], pair[1], (0, 0), (0, 0)]);
    let mut buf = CodeBuf::new();
    let miss = buf.new_label();
    let finish = buf.new_label();
    let mut a = X64Asm::new(&mut buf);
    a.push(Gpr::Rbp);
    a.mov_rr(Gpr::Rbp, Gpr::Rsp);
    a.sub_ri32(Gpr::Rsp, 16);
    a.push(R_CAGE);
    a.mov_mr64(Gpr::Rbp, -16, Gpr::Rdx);
    a.mov_rr(R_CAGE, Gpr::Rdi);
    a.mov_rr(SCR0, Gpr::Rsi);
    save_capacity(&mut a, -8);
    a.mov_rm64(R_CAGE, Gpr::Rbp, -16);
    a.mov_rr(SCR0, Gpr::Rcx);
    read_pair(&mut a, -8, pair, slots, miss);
    a.jmp(finish);
    a.buf.bind(miss);
    a.mov_ri32(SCR0, MISS as i32);
    a.buf.bind(finish);
    a.pop(R_CAGE);
    a.mov_rr(Gpr::Rsp, Gpr::Rbp);
    a.pop(Gpr::Rbp);
    a.ret();
    let code = jit.publish_code(&buf.finish().unwrap().0).unwrap();
    // SAFETY: this stub implements Read's C ABI and preserves the callee-saved registers.
    unsafe { core::mem::transmute(code) }
}

fn cell(offset: usize, shape: u32, kind: u8, capacity: u16) -> [u32; 24] {
    let mut words = [0; 24];
    words[offset] = u32::from(kind) | u32::from(capacity) << 16;
    words[offset + 1] = shape;
    for (i, slot) in words[offset + OBJ_OFF_SLOTS / 4..].iter_mut().enumerate() {
        *slot = 0xab00_0000 + i as u32;
    }
    words
}

#[test]
fn rooted_argument_uses_the_moved_root_live_shape_and_packed_field() {
    let mut jit = JitEngine::new(Default::default());
    for offsets in [[0, 3], [2, 2]] {
        let read = native_read(&mut jit, offsets);
        let before = cell(2, FIRST, CELL_OBJECT, 4);
        for (shape, slot) in [(FIRST, offsets[0]), (SECOND, offsets[1])] {
            let mut after = cell(4, shape, CELL_OBJECT, 4);
            for bits in [0x8000_0000, 0xdead_beef, 0x0000_abcd] {
                after[4 + OBJ_OFF_SLOTS / 4 + usize::from(slot)] = bits;
                // SAFETY: both offsets point at the corresponding initialized ordinary object.
                let actual = unsafe {
                    read(
                        before.as_ptr(),
                        VAL_PTAG_OBJECT | 8,
                        after.as_ptr(),
                        VAL_PTAG_OBJECT | 16,
                    )
                };
                assert_eq!(actual, bits);
            }
        }
        let after = cell(4, SECOND + 1, CELL_OBJECT, 4);
        // SAFETY: the two in-bounds cells model a mutable shape outside the two candidates.
        assert_eq!(
            unsafe {
                read(
                    before.as_ptr(),
                    VAL_PTAG_OBJECT | 8,
                    after.as_ptr(),
                    VAL_PTAG_OBJECT | 16,
                )
            },
            MISS
        );
    }
}

#[test]
fn rooted_argument_invalid_witness_rechecks_tag_kind_and_individual_capacity() {
    let mut jit = JitEngine::new(Default::default());
    let read = native_read(&mut jit, [0, 3]);
    for capacity in 0..=4 {
        for kind in [CELL_OBJECT, CELL_ARRAY, CELL_CLOSURE] {
            for (shape, slot) in [(FIRST, 0u16), (SECOND, 3), (SECOND + 1, 0)] {
                let before = cell(2, FIRST, kind, capacity);
                let after = cell(4, shape, kind, capacity);
                let want = if kind == CELL_OBJECT && capacity > slot && shape != SECOND + 1 {
                    0xab00_0000 + u32::from(slot)
                } else {
                    MISS
                };
                // SAFETY: both cages, headers and the possibly accessed slots are initialized.
                assert_eq!(
                    unsafe {
                        read(
                            before.as_ptr(),
                            VAL_PTAG_OBJECT | 8,
                            after.as_ptr(),
                            VAL_PTAG_OBJECT | 16,
                        )
                    },
                    want
                );
            }
        }
    }
    // SAFETY: tag rejection must precede every dereference of a cage address.
    for value in [VAL_ETAG_UNDEFINED, (-0.0f64).to_bits(), f64::NAN.to_bits()] {
        assert_eq!(
            unsafe { read(core::ptr::null(), value, core::ptr::null(), value) },
            MISS
        );
    }
}
