//! @ref LLP 0032.002#2.1 — enter a paid parent through its generated row.
use super::*;
use crate::arch::{
    Section,
    x86_64::{OFF_FM_PTR, OFF_TMP_OUT, R_CAGE, R_FP, R_VM, X64Emitter},
};
use ibex_vm::jit_rt::JitHelperId;

// The ordinary entry receives zero or a row bit (0..15). The high bit
// selects the generated caller, with the exact argument count below it.
// A row can decline before committing anything using a distinct sentinel.
const DIRECT: u32 = 1 << 31;
const DECLINE: i32 = 1;
// @ref LLP 0032.002#2.1 — the caller owns the return coordinates
// until the private visit needs a continuation. Bit 29 requires the
// caller and the installed row to agree on this frame convention.
pub(super) fn delayed() -> bool {
    std::env::var_os("IBEX_JIT_NO_VISIT_REPEAT").is_none()
}
fn selector() -> u32 {
    DIRECT | (u32::from(append_facts()) << 30) | (u32::from(delayed()) << 29)
}
const FRAME: i32 = SIZE_CALL_FRAME as i32;
const ENTRIES: i32 = offset_of!(VmState, parent_entries) as i32;

impl X64Emitter<'_> {
    pub(in crate::arch) fn paid_parent(
        &mut self,
        argc: usize,
        dst: u8,
        pc: u32,
        post: u32,
        arg_bytes: i32,
    ) -> Option<Label> {
        // @ref LLP 0032.002#2.1 — two adjacent ParentProof records
        // below the run mask. The second always implies the first.
        let slot = self.buf.parent_slot?;
        if !self.buf.parent_entry
            || self.buf.active != Section::Hot
            || !(2..=8).contains(&argc)
            || std::env::var_os("IBEX_JIT_NO_PAID_ENTRY").is_some()
        {
            return None;
        }
        let slow = self.buf.new_label();
        let second = self.buf.new_label();
        let hit = self.buf.new_label();
        let resume = self.buf.new_label();
        let done = self.buf.new_label();
        let mut x = X64Asm::new(&mut self.buf);
        x.mov_rm32(Rdx, Rbp, slot);
        x.test32_ri(Rdx, 1 << 29);
        x.jcc(Cc::E, slow);
        x.lea(R10, Rbp, slot - 32);
        x.mov_rm64(R9, Rbp, OFF_TMP_OUT);
        x.mov_ri64(R11, VAL_PTAG_OBJECT);
        x.mov_rm32(Rax, R10, 0);
        x.or_rr(Rax, R11);
        x.cmp_rr(Rax, R9);
        x.jcc(Cc::Ne, second);
        x.buf.bind(hit);
        x.mov_rm32(Rcx, R10, 4);
        x.imul32_rri(Rcx, Rcx, 0x9e3779b1);
        x.shr32_imm(Rcx, 28);
        x.mov_ri32(Rax, 1);
        x.shl32_cl(Rax);
        x.test32_rr(Rdx, Rax);
        x.jcc(Cc::E, slow);
        x.mov_rm64_sib(R11, R_VM, Rcx, 8, ENTRIES);
        x.test_rr(R11, R11);
        x.jcc(Cc::E, slow);
        let len = u8::try_from(post.saturating_sub(pc)).unwrap_or_default();
        x.mov_ri64(R8, u64::from(dst) << 48 | u64::from(len) << 56);
        if !delayed() {
            x.mov_ri32(Rcx, post as i32);
        }
        if append_facts() {
            let empty = x.buf.new_label();
            x.xor32_rr(Rax, Rax);
            x.test32_ri(Rdx, 1 << 16);
            x.jcc(Cc::E, empty);
            x.lea(Rax, Rbp, slot + RECENT);
            x.buf.bind(empty);
            x.movq_xmm_gpr(Xmm::Xmm3, Rax);
        }
        x.mov_ri32(Rdx, (selector() | argc as u32) as i32);
        x.mov_rr(Rsi, R_FP);
        x.mov_rr(Rdi, R_VM);
        // No safepoint in the generated body. Only its cold continuation
        // can enter the guest, and that helper consumes the run mask.
        x.call_with_vm_pins(R11, true);
        x.cmp64_ri(Rax, DECLINE);
        x.jcc(Cc::E, slow);
        x.lea(R10, R_FP, 2 * FRAME);
        x.cmp_rm64(R10, R_VM, VM_OFF_FP as i32);
        x.jcc(Cc::Ne, resume);
        x.movzx_rm8(Rcx, R10, FP_OFF_DST_REG as i32);
        x.mov_rm64(Rdx, R_FP, FRAME + FP_OFF_REGS as i32);
        x.mov_ri64(Rax, VAL_ETAG_UNDEFINED);
        x.mov_mr64_sib(Rdx, Rcx, 8, 0, Rax);
        x.mov_rm64(Rax, R10, FP_OFF_SAVED_IP as i32);
        x.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, Rax);
        x.mov_rm64(Rax, R_FP, FRAME + FP_OFF_THIS_VAL as i32);
        x.mov_mr64(R_VM, VM_OFF_RETURN_VAL as i32, Rax);
        x.mov_mr64(Rbp, OFF_TMP_OUT, Rax);
        x.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
        x.xor32_rr(Rax, Rax);
        x.add_ri32(Rsp, arg_bytes);
        x.jmp(done);
        x.buf.set_section(Section::Far);
        x.buf.bind(second);
        x.test32_ri(Rdx, 1 << 30);
        x.jcc(Cc::E, slow);
        x.add_ri32(R10, 16);
        x.mov_rm32(Rax, R10, 0);
        x.or_rr(Rax, R11);
        x.cmp_rr(Rax, R9);
        x.jcc(Cc::E, hit);
        x.jmp(slow);
        x.buf.bind(resume);
        if delayed() {
            x.mov_rm64(R10, Rbp, OFF_FM_PTR);
            x.mov_rm64(R11, R10, FM_OFF_CODE as i32);
            x.mov_ri32(Rcx, post as i32);
            x.add_rr(R11, Rcx);
            x.mov_mr64(R_FP, FRAME + FP_OFF_SAVED_IP as i32, R11);
            x.mov_rm64(R11, R10, FM_OFF_ICS as i32);
            x.mov_mr64(R_FP, FRAME + FP_OFF_SAVED_ICS as i32, R11);
            x.mov_rm64(R11, R_FP, FP_OFF_REGS as i32);
            x.mov_mr64(R_FP, FRAME + FP_OFF_SAVED_REGS as i32, R11);
            x.mov_rm64(R11, Rbp, OFF_TMP_OUT);
            x.mov_mr64(R_FP, FRAME + FP_OFF_CLOSURE as i32, R11);
        }
        x.mov_rr(Rdi, R_VM);
        x.mov_rr(Rsi, R_FP);
        x.mov_rr(Rdx, Rax);
        x.xor32_rr(R11, R11);
        x.mov_mr32(Rbp, slot, R11);
        x.lea(Rcx, Rbp, OFF_TMP_OUT);
        self.emit_call_helper(JitHelperId::PaidContinue);
        let mut x = X64Asm::new(&mut self.buf);
        x.add_ri32(Rsp, arg_bytes);
        x.jmp(done);
        x.buf.set_section(Section::Hot);
        x.buf.bind(slow);
        Some(done)
    }
}

// @ref LLP 0032.002#2.1 — check the installed starting shape and
// reserve the full parent span before charging the constructor. An
// early decline leaves the caller free to use ordinary construction.
#[derive(Clone, Copy)]
pub(super) struct Fresh {
    pub start: u32,
    pub span: i32,
    pub ready: Label,
}

// Rdi = VM, Rsi = calling frame, R9 = tagged closure, R10 = proof,
// Rcx = post PC in eager mode, R8 = dst and call length. Stack arguments immediately
// follow the return address. All these inputs belong to the caller.
pub(super) fn prefix(
    x: &mut X64Asm<'_>,
    caller: u32,
    module: u32,
    ctor: &FuncExecMeta,
    delay: bool,
    fresh: Option<Fresh>,
) {
    let ordinary = x.buf.new_label();
    let miss = x.buf.new_label();
    x.test32_rr(Rdx, Rdx);
    x.jcc(Cc::Ge, ordinary);
    if std::env::var_os("IBEX_JIT_NO_PAID_ENTRY").is_some() {
        x.mov_ri32(Rax, DECLINE);
        x.ret();
        x.buf.bind(ordinary);
        return;
    }
    let id = caller as i32;
    let argc = i32::from(ctor.num_params);
    let nregs = i32::from(ctor.num_regs);
    let meta = id * SIZE_FUNC_EXEC_META as i32;
    x.cmp32_ri(Rdx, selector() as i32 | argc);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi(R10, 4, id);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi(Rdi, VM_OFF_CUR_MODULE_ID as i32, module as i32);
    x.jcc(Cc::Ne, miss);
    x.mov32_rr(Rax, R9);
    x.cmp32_mi_sib(R_CAGE, Rax, 4, id);
    x.jcc(Cc::Ne, miss);
    x.cmp32_mi_sib(
        R_CAGE,
        Rax,
        offset_of!(ClosureCell, module_id) as i32,
        module as i32,
    );
    x.jcc(Cc::Ne, miss);
    x.mov_rm32(Rdx, R10, 8);
    if let Some(fresh) = fresh {
        x.cmp32_ri(Rdx, fresh.start as i32);
        x.jcc(Cc::Ne, miss);
    }
    x.cmp_rm_sib(
        false,
        Rdx,
        R_CAGE,
        Rax,
        offset_of!(ClosureCell, instance_shape) as i32,
    );
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(R11, Rdi, VM_OFF_JIT_FNS as i32);
    x.mov_rm64(R11, R11, id * 8);
    x.test_rr(R11, R11);
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(R11, Rdi, VM_OFF_JIT_HOTNESS as i32);
    x.movzx_rm16(R11, R11, id * 2);
    x.cmp32_ri(R11, 0xffff);
    x.jcc(Cc::Ne, miss);
    x.mov_rm64(R11, Rdi, VM_OFF_FUNCS as i32);
    x.mov_rm64(R11, R11, meta + FM_OFF_AOT_FN as i32);
    x.test_rr(R11, R11);
    x.jcc(Cc::Ne, miss);
    for (field, limit) in [
        (VM_OFF_GC_STRESS, 1),
        (VM_OFF_JIT_DEPTH, C_AOT_MAX_DEPTH - 1),
        (VM_OFF_AOT_DEPTH, C_AOT_MAX_DEPTH),
    ] {
        x.cmp32_mi(Rdi, field as i32, limit as i32);
        x.jcc(Cc::Ae, miss);
    }
    x.cmp32_mi(Rdi, VM_OFF_FUEL_BUDGET_LEFT as i32, 5);
    x.jcc(Cc::Be, miss);
    x.lea(Rax, Rsi, FRAME * 5);
    x.cmp_rm64(Rax, Rdi, VM_OFF_FRAMES_END as i32);
    x.jcc(Cc::A, miss);
    x.movzx_rm16(R11, Rsi, FP_OFF_NUM_REGS as i32);
    x.mov_rm64(Rax, Rsi, FP_OFF_REGS as i32);
    x.lea_sib(R11, Rax, R11, 8, 0);
    x.lea(Rax, R11, (nregs + fresh.map_or(0, |f| f.span)) * 8);
    x.cmp_rm64(Rax, Rdi, VM_OFF_REG_STACK_END as i32);
    x.jcc(Cc::A, miss);
    x.mov_rm32(Rax, Rdi, VM_OFF_NURSERY_PTR as i32);
    x.lea(Rdx, Rax, 64);
    if !delayed() {
        x.movq_xmm_gpr(Xmm::Xmm0, Rcx);
    }
    x.mov_rm32(Rcx, Rdi, VM_OFF_NURSERY_END as i32);
    x.cmp_rr(Rdx, Rcx);
    x.jcc(Cc::A, miss);
    x.mov32_rr(Rcx, Rax);
    x.sub_rm32(Rcx, Rdi, VM_OFF_NURSERY_START as i32);
    x.cmp_rm32(Rcx, Rdi, VM_OFF_NURSERY_SIZE as i32);
    x.jcc(Cc::Ae, miss);
    x.mov_mr32(Rdi, VM_OFF_NURSERY_PTR as i32, Rdx);
    x.add_ri32(Rsi, FRAME);
    if !delayed() {
        x.mov_mr64(Rsi, FP_OFF_CLOSURE as i32, R9);
    }
    x.mov_ri64(R9, VAL_PTAG_OBJECT);
    x.or_rr(R9, Rax);
    x.mov_mr64(Rsi, FP_OFF_THIS_VAL as i32, R9);
    x.lea_sib(Rax, R_CAGE, Rax, 1, 0);
    if let Some(fresh) = fresh {
        x.mov_ri64(
            Rdx,
            u64::from(CELL_OBJECT) | (12 << 16) | (u64::from(fresh.start) << 32),
        );
        x.mov_mr64(Rax, 0, Rdx);
    } else {
        x.mov_ri32(Rdx, CELL_OBJECT as i32 | 12 << 16);
        x.mov_mr32(Rax, 0, Rdx);
        x.mov_rm32(Rdx, R10, 8);
        x.mov_mr32(Rax, 4, Rdx);
    }
    x.xor32_rr(Rdx, Rdx);
    x.mov_mr32(Rax, 8, Rdx);
    x.mov_rm32(Rdx, R10, 12);
    x.mov_mr32(Rax, 12, Rdx);
    x.mov_ri64(Rdx, u64::from(SV_EMPTY_BITS) * 0x100000001);
    x.movq_xmm_gpr(Xmm::Xmm1, Rdx);
    x.punpcklqdq(Xmm::Xmm1, Xmm::Xmm1);
    for off in (16..64).step_by(16) {
        x.movdqu_mr(Rax, off, Xmm::Xmm1);
    }
    if !delayed() {
        x.mov_rm64(R10, Rbp, OFF_FM_PTR);
        x.mov_rm64(Rax, R10, FM_OFF_CODE as i32);
        x.movq_gpr_xmm(Rcx, Xmm::Xmm0);
        x.add_rr(Rax, Rcx);
        x.mov_mr64(Rsi, FP_OFF_SAVED_IP as i32, Rax);
        x.mov_rm64(Rax, R10, FM_OFF_ICS as i32);
        x.mov_mr64(Rsi, FP_OFF_SAVED_ICS as i32, Rax);
        x.mov_rm64(Rax, Rsi, FP_OFF_REGS as i32 - FRAME);
        x.mov_mr64(Rsi, FP_OFF_SAVED_REGS as i32, Rax);
    }
    if fresh.is_some() {
        x.mov_rr(R10, Rax);
        x.lea(R9, R11, nregs * 8);
    }
    x.mov_mr64(Rsi, FP_OFF_REGS as i32, R11);
    x.mov_ri64(Rax, u64::from(caller) | ((nregs as u64) << 32));
    x.or_rr(Rax, R8);
    x.mov_mr64(Rsi, FP_OFF_FN_ID as i32, Rax);
    x.mov_ri64(Rax, (argc as u64) | (u64::from(module | DIRECT) << 32));
    x.mov_mr64(Rsi, FP_OFF_ARGC as i32, Rax);
    if !delay {
        for r in 0..argc {
            x.mov_rm64(Rax, Rsp, 8 * (r + 1));
            x.mov_mr64(R11, 8 * r, Rax);
        }
        x.mov_ri64(Rax, VAL_ETAG_UNDEFINED);
        x.movq_xmm_gpr(Xmm::Xmm1, Rax);
        x.punpcklqdq(Xmm::Xmm1, Xmm::Xmm1);
        for r in (argc..nregs - 1).step_by(2) {
            x.movdqu_mr(R11, 8 * r, Xmm::Xmm1);
        }
        if (nregs - argc) % 2 != 0 {
            x.mov_mr64(R11, 8 * (nregs - 1), Rax);
        }
    }
    x.mov_rm32(Rax, Rdi, VM_OFF_FUEL_BUDGET_LEFT as i32);
    x.sub_ri32(Rax, 1);
    x.mov_mr32(Rdi, VM_OFF_FUEL_BUDGET_LEFT as i32, Rax);
    x.mov_mr64(Rdi, VM_OFF_FP as i32, Rsi);
    x.xor32_rr(Rax, Rax);
    x.mov_mr32(Rdi, VM_OFF_STATUS as i32, Rax);
    x.mov_ri32(Rdx, DIRECT as i32);
    if let Some(fresh) = fresh {
        x.movq_xmm_gpr(Xmm::Xmm2, Rdx);
        x.lea(R8, Rsp, 8);
        x.jmp(fresh.ready);
    } else {
        x.jmp(ordinary);
    }
    x.buf.bind(miss);
    x.mov_ri32(Rax, DECLINE);
    x.ret();
    x.buf.bind(ordinary);
}

// Only a declined or partially completed private visit exposes these
// registers. Retain the three outer temporaries after publication.
pub(super) fn materialize(x: &mut X64Asm<'_>, ctor: &FuncExecMeta, written: Option<(u8, u8, u8)>) {
    let nregs = i32::from(ctor.num_regs);
    let argc = i32::from(ctor.num_params);
    x.mov_rm64(R11, Rsi, FP_OFF_REGS as i32);
    for r in 0..argc {
        x.mov_rm64(Rax, Rsp, 8 * (r + 1));
        x.mov_mr64(R11, 8 * r, Rax);
    }
    x.mov_ri64(Rax, VAL_ETAG_UNDEFINED);
    for r in argc..nregs {
        if written.is_none_or(|(a, b, c)| ![a, b, c].contains(&(r as u8))) {
            x.mov_mr64(R11, 8 * r, Rax);
        }
    }
}

#[test]
fn private_fallback_restores_arguments_and_only_completed_temporaries() {
    let ctor = FuncExecMeta {
        num_params: 3,
        num_regs: 9,
        ..Default::default()
    };
    for written in [None, Some((3, 5, 8))] {
        let mut buf = CodeBuf::new();
        let mut x = X64Asm::new(&mut buf);
        // Model the paid caller's three stack arguments and return address.
        for word in [13, 12, 11, 0] {
            x.mov_ri32(Rax, word);
            x.push(Rax);
        }
        x.mov_rr(Rsi, Rdi);
        materialize(&mut x, &ctor, written);
        x.add_ri32(Rsp, 32);
        x.ret();
        let mut jit = JitEngine::new(Default::default());
        let entry = jit.publish_code(&buf.finish().unwrap().0).unwrap();
        // SAFETY: SysV leaf above takes a frame in RDI, uses only
        // caller-saved registers and restores the original stack pointer.
        let resume: unsafe extern "C" fn(*mut CallFrame) = unsafe { core::mem::transmute(entry) };
        let mut regs = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9u64];
        let mut frame = CallFrame {
            regs: regs.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: the live register window covers all nine destinations.
        unsafe { resume(&mut frame) };
        let u = VAL_ETAG_UNDEFINED;
        let (a, b, c) = if written.is_some() { (3, 5, 8) } else { (u, u, u) };
        assert_eq!(regs, [11, 12, 13, a, u, b, u, u, c, 9]);
    }
}
