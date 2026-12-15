//! @ref LLP 0032.002#2.2 — break the serial loads through prototype overflow storage.
use super::*;
use crate::arch::Section;
use ibex_vm::abi::VmState;

impl Method {
    pub(in crate::arch) fn closure(&self, a: &mut X64Asm<'_>, miss: Label) {
        a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_CLOSURE);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, 4, self.id as i32);
        a.jcc(Cc::Ne, miss);
        a.cmp32_mi_sib(R_CAGE, SCR0, CL_OFF_MOD_ID as i32, self.module as i32);
        a.jcc(Cc::Ne, miss);
    }

    pub(super) fn load_closure(&self, a: &mut X64Asm<'_>, miss: Label) {
        if !self.overflow
            || self.id == 0
            || self.id > u16::MAX as u32
            || self.module > u8::MAX as u32
            || self.slot > u8::MAX as u16
            || a.buf.active != Section::Hot
            || std::env::var_os("IBEX_JIT_NO_METHOD_HINTS").is_some()
        {
            guard_holder(a, miss);
            guard_slot(a, miss, self.slot, self.overflow);
            self.closure(a, miss);
            return;
        }

        // Every hint must match a fresh load before use. Unrelated methods
        // can share an entry and a write can replace just the closure.
        let key = (self.module << 24) | (u32::from(self.slot) << 16) | self.id;
        let bucket = self.id.wrapping_mul(0x9e37_79b9) >> 30;
        let off = std::mem::offset_of!(VmState, method_hints) as i32 + bucket as i32 * 16;
        let slot = SVA_OFF_DATA as i32 + i32::from(self.slot) * 4;
        let refill = a.buf.new_label();
        let done = a.buf.new_label();
        a.cmp32_mi(R_VM, off + 12, key as i32);
        a.jcc(Cc::Ne, refill);
        a.mov_rm32(SCR2, R_VM, off);
        a.mov_rm32(SCR3, R_VM, off + 4);
        a.mov_rm32(SCR1, R_VM, off + 8);
        a.cmp_rm_sib(false, SCR2, R_CAGE, SCR0, OBJ_OFF_PROTO as i32);
        a.jcc(Cc::Ne, refill);
        a.cmp_rm_sib(false, SCR3, R_CAGE, SCR2, OBJ_OFF_OVERFLOW as i32);
        a.jcc(Cc::Ne, refill);
        // Only a complete lookup publishes the nonzero key. Cell kinds and
        // closure IDs cannot change in place. Heap synchronization, including
        // before any collection, clears the key before offsets can be reused.
        a.cmp32_mi_sib(R_CAGE, SCR3, SVA_OFF_LEN as i32, i32::from(self.slot));
        a.jcc(Cc::Be, miss);
        a.cmp_rm_sib(false, SCR1, R_CAGE, SCR3, slot);
        a.jcc(Cc::Ne, refill);
        a.mov32_rr(SCR0, SCR1);

        a.buf.set_section(Section::Far);
        a.buf.bind(refill);
        guard_holder(a, miss);
        a.mov32_rr(SCR2, SCR0);
        guard_slot(a, miss, self.slot, true);
        self.closure(a, miss);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, OBJ_OFF_OVERFLOW as i32);
        a.mov_mr32(R_VM, off + 8, SCR0);
        a.mov_mr32(R_VM, off + 4, SCR3);
        a.mov_mr32(R_VM, off, SCR2);
        a.mov_ri32(SCR1, key as i32);
        a.mov_mr32(R_VM, off + 12, SCR1);
        a.jmp(done);
        a.buf.set_section(Section::Hot);
        a.buf.bind(done);
    }
}
