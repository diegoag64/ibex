//! @ref LLP 0032.002#2.4 — repeat a private visit over the identical live input.
use super::*;
use crate::arch::x86_64_enc::Xmm;
use Gpr::{R8, R9, R10, Rbp, Rcx, Rdi};

const TOKEN: Xmm = Xmm::Xmm7;
const FRAME: Xmm = Xmm::Xmm6;
const SPAN: Xmm = Xmm::Xmm5;
const COST: Xmm = Xmm::Xmm4;
const RESULT: Xmm = Xmm::Xmm3;
const ROOTS: Xmm = Xmm::Xmm2;

// The closed-copy selector already tied both construction arms to
// the same lookup, counter and sole projected scan. The only stores
// outside fresh records must be that increment and its independent reset.
pub(super) fn select(e: &X64Emitter<'_>, p: &Plan) -> Option<u16> {
    if !e.buf.private_replay {
        return None;
    }
    let binding = e.lir.predicate.as_ref()?.binding.as_ref()?;
    if !binding.independent_reset || e.buf.replay_scan.is_none() {
        return None;
    }
    let reset = binding.list;
    let count = p.count?;
    let mut effects = [0u32; 3];
    for i in e.hir.insts.iter().filter(|i| !i.dead) {
        match i.op {
            StoreObjOverflowSlot { ov_slot, .. } if ov_slot == count => effects[0] += 1,
            StoreObjOverflowSlot { ov_slot, .. } if ov_slot == reset => effects[1] += 1,
            StoreObjOverflowSlot { .. } => return None,
            LoadObjOverflowSlot { ov_slot, .. } if ov_slot == count => effects[2] += 1,
            _ => {}
        }
    }
    (effects == [1, 1, 1] && count != reset).then_some(reset)
}

pub(super) fn emit(a: &mut X64Asm<'_>, p: &Plan, reset: u16, child: Label) {
    #[cfg(test)]
    EMITTED_VISIT_REPLAY.set(true);
    let normal = a.buf.new_label();
    let done = a.buf.new_label();
    let hit = a.buf.new_label();
    let count = p.count.unwrap();
    a.movq_gpr_xmm(SCR0, TOKEN);
    a.cmp_rr(SCR0, R8);
    a.jcc(Cc::E, hit);
    // Only the first sufficiently large span between foreign calls is
    // retained. A fresh owner covers its descendants until invalidation.
    a.cmp64_ri(SCR0, -1);
    a.jcc(Cc::Ne, normal);
    a.xor32_rr(SCR0, SCR0);
    a.movq_xmm_gpr(TOKEN, SCR0);
    a.movq_xmm_gpr(FRAME, R_FP);
    a.buf.bind(normal);
    a.test_rr(SCR0, SCR0);
    let measure = a.buf.new_label();
    a.jcc(Cc::E, measure);

    a.call_private(child);
    a.jmp(done);
    a.buf.bind(measure);
    // The incoming binding is dead. The projected comparison clears
    // it before use. An ordinary predicate entry poisons this recording.
    // These are comparison values only. A call or collection discards
    // the owner before any saved offset can be used again.
    a.mov_rm32(SCR0, SCR2, FP_OFF_CLOSURE as i32);
    a.shl_imm(SCR0, 32);
    a.or_rr(SCR0, Rdi);
    a.push(SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.push(SCR0);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.push(SCR0);
    a.mov_rm32_sib(SCR0, R_CAGE, Rdi, 1, slot(count));
    a.push(SCR0);
    a.call_private(child);
    a.pop(Rcx);
    a.pop(R9);
    a.pop(R10);
    a.pop(R8);
    a.mov32_rr(Rdi, R8);
    let completed = a.buf.new_label();
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, completed);
    a.forget_replay();
    a.jmp(done);
    a.buf.bind(completed);
    a.movq_gpr_xmm(SCR1, TOKEN);
    a.test_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, done);
    remember(a, count, reset, done);
    a.buf.bind(hit);
    let miss = a.buf.new_label();
    replay(a, p, count, reset, miss);
    a.jmp(done);
    a.buf.bind(miss);
    a.mov_rm64(SCR2, R_VM, VM_OFF_FP as i32);
    a.call_private(child);
    a.buf.bind(done);
}

fn remember(a: &mut X64Asm<'_>, count: u16, reset: u16, done: Label) {
    // All-ones denotes an invalidated traversal and zero denotes a live
    // recording. A return past the owner cannot publish an older entry.
    let reject = a.buf.new_label();
    a.movq_gpr_xmm(SCR1, FRAME);
    a.cmp_rr(SCR1, R_FP);
    a.jcc(Cc::A, reject);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov32_rr(SCR2, SCR1);
    a.sub32_rr(SCR2, R9);
    a.cmp32_ri(SCR2, 2048);
    a.jcc(Cc::B, reject);
    a.cmp32_ri(SCR2, 4096);
    a.jcc(Cc::A, reject);
    a.test32_ri(SCR2, 31);
    a.jcc(Cc::Ne, reject);
    a.cmp32_mi_sib(R_CAGE, Rdi, SVA_OFF_LEN as i32, i32::from(reset));
    a.jcc(Cc::Be, reject);
    a.cmp32_mi_sib(R_CAGE, Rdi, slot(reset), SmallValue::NULL.0 as i32);
    a.jcc(Cc::Ne, reject);
    a.mov_rm64(SCR0, Rbp, OFF_TMP_OUT);
    check_tag(a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, reject);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.mov32_rr(SCR2, SCR0);
    a.sub32_rr(SCR2, R9);
    a.test32_ri(SCR2, 31);
    a.jcc(Cc::Ne, reject);
    a.cmp32_rr(SCR0, R9);
    a.jcc(Cc::B, reject);
    a.cmp32_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, reject);
    a.movq_xmm_gpr(RESULT, SCR0);
    a.shl_imm(SCR1, 32);
    a.or_rr(SCR1, R9);
    a.movq_xmm_gpr(SPAN, SCR1);
    a.mov_rm32_sib(SCR1, R_CAGE, Rdi, 1, slot(count));
    for r in [Rcx, SCR1] {
        a.mov32_rr(SCR2, r);
        a.and32_ri(SCR2, SV_TAG_MASK);
        a.cmp32_ri(SCR2, SV_TAG_SMI as i32);
        a.jcc(Cc::Ne, reject);
    }
    a.sub32_rr(SCR1, Rcx);
    a.cmp32_ri(SCR1, 8 * 128);
    a.jcc(Cc::A, reject);
    a.sub_rm32(R10, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.cmp32_ri(R10, 1024);
    a.jcc(Cc::A, reject);
    a.shl_imm(SCR1, 32);
    a.or_rr(SCR1, R10);
    a.movq_xmm_gpr(COST, SCR1);
    a.movq_xmm_gpr(ROOTS, R_ROOTS);
    a.movq_xmm_gpr(FRAME, R_FP);
    a.movq_xmm_gpr(F_SCR0, R8);
    a.punpcklqdq(ROOTS, F_SCR0);
    // The helper saved the original packed child here before entry.
    // The callee writes only the distinct output slot in this frame.
    a.mov_rm32(SCR0, Rbp, OFF_TMP_OUT - 16);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.movq_xmm_gpr(TOKEN, SCR0);
    let finish = a.buf.new_label();
    a.jmp(finish);
    a.buf.bind(reject);
    a.movq_gpr_xmm(SCR0, FRAME);
    a.cmp_rr(SCR0, R_FP);
    a.jcc(Cc::Ne, finish);
    a.pcmpeqd(TOKEN, TOKEN);
    a.buf.bind(finish);
    a.xor32_rr(SCR0, SCR0);
    a.jmp(done);
}

fn replay(a: &mut X64Asm<'_>, p: &Plan, count: u16, reset: u16, miss: Label) {
    for (saved, now) in [(FRAME, R_FP), (ROOTS, R_ROOTS)] {
        a.movq_gpr_xmm(SCR0, saved);
        a.cmp_rr(SCR0, now);
        a.jcc(Cc::Ne, miss);
    }
    // Identical guest and root windows fix the number of active
    // visitor and helper frames. Recheck the live backing and closure.
    a.movaps_rr(F_SCR0, ROOTS);
    a.punpckhqdq(F_SCR0, F_SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.cmp32_rr(SCR0, Rdi);
    a.jcc(Cc::Ne, miss);
    a.sar_imm(SCR0, 32);
    a.cmp_rm32(SCR0, SCR2, FP_OFF_CLOSURE as i32);
    a.jcc(Cc::Ne, miss);
    a.cmp32_mi_sib(R_CAGE, Rdi, SVA_OFF_LEN as i32, i32::from(reset));
    a.jcc(Cc::Be, miss);
    a.cmp32_mi_sib(R_CAGE, Rdi, slot(reset), SmallValue::NULL.0 as i32);
    a.jcc(Cc::Ne, miss);
    a.mov_rm32_sib(SCR1, R_CAGE, Rdi, 1, slot(count));
    a.mov32_rr(SCR0, SCR1);
    a.and32_ri(SCR0, SV_TAG_MASK);
    a.cmp32_ri(SCR0, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, miss);
    a.movq_gpr_xmm(SCR0, COST);
    a.sar_imm(SCR0, 32);
    a.add32_rr(SCR0, SCR1);
    a.jcc(Cc::O, miss);
    a.movq_xmm_gpr(F_SCR1, SCR0);
    a.cmp32_mi(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, 1028);
    a.jcc(Cc::Be, miss);
    a.mov_rm32(R10, R_VM, VM_OFF_NURSERY_PTR as i32);
    a.lea(SCR0, R10, 4160);
    a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::A, miss);
    // Rcx and SCR2 delimit the source. SCR3 is the relocation delta.
    a.movq_gpr_xmm(SCR2, SPAN);
    a.mov32_rr(Rcx, SCR2);
    a.sar_imm(SCR2, 32);
    a.cmp32_rr(SCR2, R10);
    a.jcc(Cc::A, miss);
    a.mov32_rr(SCR3, R10);
    a.sub32_rr(SCR3, Rcx);
    a.mov32_rr(R9, Rcx);
    a.push(R8);
    let abort = a.buf.new_label();
    let next = a.buf.new_label();
    a.mov_ri64(
        R8,
        (u64::from(p.shape) << 32) | (4 << 16) | u64::from(CELL_OBJECT),
    );
    a.buf.bind(next);
    a.cmp_rm_sib(true, R8, R_CAGE, R9, 0);
    a.jcc(Cc::Ne, abort);
    a.cmp32_mi_sib(R_CAGE, R9, OBJ_OFF_OVERFLOW as i32, 0);
    a.jcc(Cc::Ne, abort);
    a.mov_rm32_sib(SCR0, R_CAGE, R9, 1, OBJ_OFF_PROTO as i32);
    a.cmp32_rr(SCR0, Rcx);
    let proto = a.buf.new_label();
    a.jcc(Cc::B, proto);
    a.cmp32_rr(SCR0, SCR2);
    a.jcc(Cc::B, abort);
    a.buf.bind(proto);
    a.movdqu_rm_sib(F_SCR0, R_CAGE, R9, 0);
    a.movdqu_mr_sib(R_CAGE, R10, 1, 0, F_SCR0);
    // Only object tags reference another fresh record. External
    // identities, immediate values and string tags stay unchanged.
    for off in [16, 20] {
        let plain = a.buf.new_label();
        a.mov_rm32_sib(SCR0, R_CAGE, R9, 1, off);
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, plain);
        a.cmp32_rr(SCR0, Rcx);
        a.jcc(Cc::B, plain);
        a.cmp32_rr(SCR0, SCR2);
        a.jcc(Cc::Ae, plain);
        a.add32_rr(SCR0, SCR3);
        a.buf.bind(plain);
        a.mov_mr32_sib(R_CAGE, R10, 1, off, SCR0);
    }
    a.mov_ri64(SCR0, u64::from(SV_EMPTY_BITS) * 0x100000001);
    a.cmp_rm_sib(true, SCR0, R_CAGE, R9, 24);
    a.jcc(Cc::Ne, abort);
    a.mov_mr64_sib(R_CAGE, R10, 1, 24, SCR0);
    a.lea(R9, R9, 32);
    a.lea(R10, R10, 32);
    a.cmp32_rr(R9, SCR2);
    a.jcc(Cc::B, next);
    // No instruction below can fail or collect. Both the recorded
    // final binding and the current binding are already null.
    a.pop(R8);
    a.movq_gpr_xmm(SCR0, RESULT);
    a.add_rr(SCR0, SCR3);
    a.mov_mr64(Rbp, OFF_TMP_OUT, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR1);
    a.mov_mr32_sib(R_CAGE, Rdi, 1, slot(count), SCR0);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, R10);
    a.movq_gpr_xmm(SCR1, COST);
    a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
    a.sub32_rr(SCR0, SCR1);
    a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
    a.xor32_rr(SCR0, SCR0);
    let done = a.buf.new_label();
    a.jmp(done);
    a.buf.bind(abort);
    a.pop(R8);
    a.jmp(miss);
    a.buf.bind(done);
}
