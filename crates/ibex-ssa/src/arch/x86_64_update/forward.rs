//! @ref LLP 0032.003#2.1 — guard a wrapper and its child before either write.
use super::*;

pub(super) use crate::arch::forward::counted::{ReceiverField, extended, forwarded_update};

// The last 8-byte argument scratch slot follows Reads' 64 bytes.
const OUTER: i32 = OFF_TMP_OUT - 72;
const PENDING: i32 = OUTER + 4;

impl ReceiverField {
    pub(super) fn load_child(self, a: &mut X64Asm<'_>, miss: Label) {
        a.mov32_rr(SCR0, SCR0);
        let last = self
            .counter
            .map_or(self.slot, |(counter, _)| counter.max(self.slot));
        check_shape(a, self.shape, last + 1, None, miss);
        if let Some((counter, by)) = self.counter {
            // The child can read globals. Exclude an alias with the pending write.
            Source::Global.load(a, SCR1);
            a.cmp32_rr(SCR1, SCR0);
            a.jcc(Cc::E, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.test32_ri(SCR1, C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO);
            a.jcc(Cc::Ne, miss);
            a.mov_mr32(Gpr::Rbp, OUTER, SCR0);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                OBJ_OFF_SLOTS as i32 + 4 * i32::from(counter),
            );
            check_number(a, miss);
            // Adding a multiple of eight preserves the tag. A signed
            // 32-bit overflow means the result needs more than 29 bits.
            a.mov_ri32(SCR1, by * 8);
            a.add32_rr(SCR0, SCR1);
            a.jcc(Cc::O, miss);
            a.mov_mr32(Gpr::Rbp, PENDING, SCR0);
            a.mov_rm32(SCR0, Gpr::Rbp, OUTER);
        }
        a.mov_rm32_sib(
            SCR0,
            R_CAGE,
            SCR0,
            1,
            OBJ_OFF_SLOTS as i32 + 4 * i32::from(self.slot),
        );
        a.test32_rr(SCR0, SCR0);
        a.jcc(Cc::E, miss);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
    }
}

// Both values are small integers at this point. No failure, allocation or
// observation can intervene between this write and the child's write.
pub(super) fn commit_counter(a: &mut X64Asm<'_>, counter: u16) {
    a.mov_rm32(SCR1, Gpr::Rbp, OUTER);
    a.mov_rm32(SCR2, Gpr::Rbp, PENDING);
    a.mov_mr32_sib(
        R_CAGE,
        SCR1,
        1,
        OBJ_OFF_SLOTS as i32 + 4 * i32::from(counter),
        SCR2,
    );
}

// @ref LLP 0029#3.2 — reserve each inlined frame, its register file and
// the corresponding native depth before bypassing a call.
pub(super) fn check_room(a: &mut X64Asm<'_>, regs: u16, frames: i32, miss: Label) {
    a.lea(SCR0, R_FP, frames * SIZE_CALL_FRAME as i32);
    a.mov_rm64(SCR1, R_VM, VM_OFF_FRAMES_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, miss);
    a.movzx_rm16(SCR0, R_FP, FP_OFF_NUM_REGS as i32);
    a.mov_rm64(SCR1, R_FP, FP_OFF_REGS as i32);
    a.lea_sib(SCR0, SCR1, SCR0, 8, i32::from(regs) * 8);
    a.mov_rm64(SCR1, R_VM, VM_OFF_REG_STACK_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    a.mov_rm32(SCR1, R_VM, VM_OFF_JIT_DEPTH as i32);
    a.cmp32_ri(SCR1, C_AOT_MAX_DEPTH as i32 - (frames - 1));
    a.jcc(Cc::Ae, miss);
}
