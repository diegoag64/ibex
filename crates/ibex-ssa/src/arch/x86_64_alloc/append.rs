//! @ref LLP 0032.002#2.4 — initialize value storage on the first object append.
use super::*;
use crate::arch::Label;

// The enclosing append checked the native method, clean prototype, receiver,
// flags and double layout. SCR2 is the array offset, SCR3 is the value.
// Both the array and the new storage are young, so no barrier is needed.
// Every miss precedes the reservation and the first visible mutation.
pub(super) fn first_object(a: &mut X64Asm<'_>, slow: Label, done: Label) {
    const _: () = assert!(SV_TAG_OBJECT == 0);
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR3, SCR1);
    if std::env::var_os("IBEX_JIT_NO_FIRST_OBJECT").is_some() {
        a.jcc(Cc::Ae, slow);
        return;
    }
    let numeric = a.buf.new_label();
    a.jcc(Cc::B, numeric);
    a.mov_rr(SCR1, SCR3);
    a.mov_ri64(SCR0, VAL_PTAG_MASK);
    a.and_rr(SCR1, SCR0);
    a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
    a.cmp_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, slow);
    a.cmp32_mi_sib(R_CAGE, SCR2, 4, 0);
    a.jcc(Cc::Ne, slow);
    a.cmp32_mi_sib(R_CAGE, Gpr::Rdi, 4, 4);
    a.jcc(Cc::Ne, slow);
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, slow);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_START as i32);
    a.cmp32_rr(SCR2, SCR0);
    a.jcc(Cc::B, slow);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.cmp32_rr(SCR2, SCR0);
    a.jcc(Cc::Ae, slow);
    a.lea(SCR1, SCR0, ibex_heap::sv_array_size(4) as i32);
    a.mov_rm32(Gpr::Rdi, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, Gpr::Rdi);
    a.jcc(Cc::A, slow);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(Gpr::Rdi, R_CAGE, SCR0, 1, 0);
    a.mov_ri64(SCR1, CELL_SV_ARRAY as u64 | (4u64 << 32));
    a.mov_mr64(Gpr::Rdi, 0, SCR1);
    a.mov_ri32(SCR1, 1);
    a.mov_mr64(Gpr::Rdi, SVA_OFF_LEN as i32, SCR1);
    a.mov_mr32(Gpr::Rdi, SVA_OFF_DATA as i32, SCR3);
    a.mov_ri64(SCR3, u64::from(SV_EMPTY_BITS) * 0x1_0000_0001);
    a.mov_mr32(Gpr::Rdi, SVA_OFF_DATA as i32 + 4, SCR3);
    a.mov_mr64(Gpr::Rdi, SVA_OFF_DATA as i32 + 8, SCR3);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32, SCR0);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
    a.or32_ri(SCR0, (ibex_heap::ElementsKind::PackedValues as u32) << 16);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 0, SCR0);
    a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, SCR1);
    a.mov_ri64(SCR0, 1f64.to_bits());
    a.jmp(done);
    a.buf.bind(numeric);
}
