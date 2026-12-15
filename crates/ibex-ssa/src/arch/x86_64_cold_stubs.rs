//! Shared VM-wide cold slow-path wrappers (`arch/x86_64_cold_stubs.rs`) for Tier-2 SSA x86-64.
//!
//! Emitted **once** in `VmState::jit_stubs`, replacing ~180–260 bytes of duplicated per-site
//! farcode in `x86_64_mem.rs` and `x86_64_call.rs` (`GetById`, `PutById`, `GetByVal`, `PutByVal`,
//! `Call`, `CallProp`) with ~20–30 byte calls — slashing large-function codegen time & size ~3–4×!
//!
//! ## Caller-Save & Stack Contract:
//! - Every stub saves/restores ALL caller-saved allocatable GPRs (`r8, r9, r10, rcx`) and XMMs
//!   (`xmm0..xmm13`) around the cold C helper calls (144 B = 9×16 B, preserving 16-byte stack
//!   alignment!) and reloads `R_CAGE` from `[R_VM + VM_OFF_CAGE_BASE]`.
//! - Never writes to `OFF_TA_CACHE_0` or `[rbp + OFF_TMP_OUT - 8]` (CallProp `tv`)!

use super::x86_64::{
    ALLOC_FP, ALLOC_GP, OFF_FM_PTR, OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0, SCR1, SCR2, SCR3,
};
use super::x86_64_enc::{Cc, Gpr, X64Asm};
use super::{CodeBuf, Label, Section};
use crate::abi::*;
use ibex_vm::jit_rt::JitHelperId;

fn align16(buf: &mut CodeBuf) {
    let cur = match buf.active {
        Section::Hot => &mut buf.hot,
        Section::Far => &mut buf.far,
        Section::Replay => &mut buf.replay,
    };
    while (cur.len() & 15) != 0 {
        cur.push(0x90);
    }
}

/// Save ALL caller-saved allocatable GPRs (`r8, r9, r10, rcx`) + XMMs (`xmm0..xmm13`) = 144 B.
fn save_all_caller_regs(a: &mut X64Asm<'_>) {
    for &gr in ALLOC_GP.iter().skip(1) {
        a.push(gr);
    }
    a.sub_ri32(Gpr::Rsp, (ALLOC_FP.len() as i32) * 8); // 112 B
    for (i, &xr) in ALLOC_FP.iter().enumerate() {
        a.movsd_mr(Gpr::Rsp, (i as i32) * 8, xr);
    }
}

fn restore_all_caller_regs(a: &mut X64Asm<'_>) {
    for (i, &xr) in ALLOC_FP.iter().enumerate() {
        a.movsd_rm(xr, Gpr::Rsp, (i as i32) * 8);
    }
    a.add_ri32(Gpr::Rsp, (ALLOC_FP.len() as i32) * 8);
    for &gr in ALLOC_GP.iter().skip(1).rev() {
        a.pop(gr);
    }
}

fn call_helper_raw(a: &mut X64Asm<'_>, id: JitHelperId) {
    a.mov_rm64(Gpr::R11, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(Gpr::R11, Gpr::R11, ((id as usize) * 8) as i32);
    a.call_r(Gpr::R11);
    a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
}

// @ref LLP 0032.002#2.4 — allow pure PIC hits but never enter a getter for a fused call.
pub(super) const CALL_PROP_PROBE: i32 = 0x200;

/// `JitStubId::GetByIdSlow`: Cold `CompactGetById` -> `CompactGetIdSlow` (or `SlowGetGlobalById`).
///
/// Inputs:
/// - `SCR0` (`rax`) = `obj_val`
/// - `Gpr::Rdi`     = `atom | (pic_off << 16)`
/// - `Gpr::Rsi`     = `pc | ((post_pc - pc) << 24)` (ignored if global)
/// - `Gpr::Rdx`     = `dst_bc_reg | (is_global << 8)` or `CALL_PROP_PROBE`.
///   Probe mode returns the flag in SCR1 on a miss, without changing VM status.
///
/// Outputs:
/// - `SCR0` (`rax`) = loaded `Value`
/// - `vm->status` synced (`CompactGetIdSlow` non-zero return written into `vm->status`),
///   `SCR1` (`r11`) = `vm->status` (`0` = OK, non-zero = error/budget/throw).
pub(super) fn emit_cold_get_by_id_slow(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_miss = buf.new_label();
    let lbl_global = buf.new_label();
    let lbl_done = buf.new_label();
    let mut a = X64Asm::new(buf);

    // Save caller regs FIRST (144 B), then save 4 input qwords (`sub rsp, 40` -> 144+40+8 = 192 B, 16B aligned!).
    save_all_caller_regs(&mut a);
    a.sub_ri32(Gpr::Rsp, 40);
    a.mov_mr64(Gpr::Rsp, 0, Gpr::Rdi);  // atom | (pic_off << 16)
    a.mov_mr64(Gpr::Rsp, 8, Gpr::Rsi);  // pc | (len << 24)
    a.mov_mr64(Gpr::Rsp, 16, Gpr::Rdx); // dst | (is_global << 8)
    a.mov_mr64(Gpr::Rsp, 24, SCR0);     // ov

    // 1. `CompactGetById(vm, cage, ov, atom, &fm->ics[ic], &OFF_TMP_OUT)`
    a.mov_rm32(SCR2, Gpr::Rsp, 0);
    a.shr32_imm(SCR2, 16); // pic_off
    a.mov_rm64(Gpr::R8, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Gpr::R8, Gpr::R8, FM_OFF_ICS as i32);
    a.add_rr(Gpr::R8, SCR2); // pic (computed BEFORE clobbering Rdx = SCR2!)
    a.movzx_rm16(Gpr::Rcx, Gpr::Rsp, 0); // atom
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rm64(Gpr::Rdx, Gpr::Rsp, 24); // ov
    a.lea(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT);
    call_helper_raw(&mut a, JitHelperId::CompactGetById);
    a.cmp32_ri(Gpr::Rax, 1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.xor32_rr(SCR1, SCR1);
    a.jmp(lbl_done);

    // 2. Miss: `CompactGetIdSlow` (non-global) or `SlowGetGlobalById` (global)
    a.buf.bind(lbl_miss);
    a.mov_rm32(SCR1, Gpr::Rsp, 16);
    a.test32_ri(SCR1, CALL_PROP_PROBE as u32);
    a.jcc(Cc::Ne, lbl_done);
    a.test32_ri(SCR1, 0x100);
    a.jcc(Cc::Ne, lbl_global);

    // Non-global: `CompactGetIdSlow(vm, fp, fm, pc, post_pc, ov, atom, pic, dst, gk, &OFF_TMP_OUT)`
    a.mov32_rr(SCR3, Gpr::Rax); // gk
    a.sub_ri32(Gpr::Rsp, 48); // saved args at [rsp+48..+72]
    a.movzx_rm16(SCR1, Gpr::Rsp, 48); // atom
    a.mov_mr64(Gpr::Rsp, 0, SCR1);
    a.mov_rm32(SCR2, Gpr::Rsp, 48);
    a.shr32_imm(SCR2, 16); // pic_off
    a.mov_rm64(SCR1, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(SCR1, SCR1, FM_OFF_ICS as i32);
    a.add_rr(SCR1, SCR2);
    a.mov_mr64(Gpr::Rsp, 8, SCR1); // pic
    a.movzx_rm8(SCR1, Gpr::Rsp, 64); // dst
    a.mov_mr64(Gpr::Rsp, 16, SCR1);
    a.mov32_rr(SCR1, SCR3); // gk
    a.mov_mr64(Gpr::Rsp, 24, SCR1);
    a.lea(SCR1, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr64(Gpr::Rsp, 32, SCR1);
    a.mov_rm32(Gpr::Rcx, Gpr::Rsp, 56);
    a.mov32_rr(Gpr::R8, Gpr::Rcx);
    a.shr32_imm(Gpr::R8, 24);
    a.and32_ri(Gpr::Rcx, 0x00FF_FFFF);
    a.add32_rr(Gpr::R8, Gpr::Rcx);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_FP);
    a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Gpr::R9, Gpr::Rsp, 72); // ov
    call_helper_raw(&mut a, JitHelperId::CompactGetIdSlow);
    a.add_ri32(Gpr::Rsp, 48);
    let lbl_ok = a.buf.new_label();
    a.test32_rr(Gpr::Rax, Gpr::Rax);
    a.jcc(Cc::E, lbl_ok);
    a.mov_mr32(R_VM, VM_OFF_STATUS as i32, Gpr::Rax);
    a.buf.bind(lbl_ok);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
    a.jmp(lbl_done);

    // Global: `SlowGetGlobalById(vm, ov, atom, pic)`
    a.buf.bind(lbl_global);
    a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
    a.mov_rm32(SCR2, Gpr::Rsp, 0);
    a.shr32_imm(SCR2, 16);
    a.mov_rm64(Gpr::Rcx, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Gpr::Rcx, Gpr::Rcx, FM_OFF_ICS as i32);
    a.add_rr(Gpr::Rcx, SCR2); // pic (BEFORE clobbering Rdx = SCR2!)
    a.movzx_rm16(Gpr::Rdx, Gpr::Rsp, 0); // atom
    a.mov_rm64(Gpr::Rsi, Gpr::Rsp, 24); // ov
    a.mov_rr(Gpr::Rdi, R_VM);
    call_helper_raw(&mut a, JitHelperId::SlowGetGlobalById);
    a.mov_rr(SCR0, Gpr::Rax);
    a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);

    a.buf.bind(lbl_done);
    a.add_ri32(Gpr::Rsp, 40);
    restore_all_caller_regs(&mut a);
    a.ret();
}

/// @ref LLP 0032.002#2.3 — the first miss can invoke a setter or throw
/// before a setter cache exists. Dispatch must own the write and its PC.
/// Return zero on a compact hit or -1 to retry, leaving VM status alone.
pub(super) fn emit_cold_put_by_id_slow(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let done = buf.new_label();
    let mut a = X64Asm::new(buf);
    save_all_caller_regs(&mut a);
    a.sub_ri32(Gpr::Rsp, 8); // Align for the C call.

    // CompactPutById(vm, cage, obj, val, atom, pic). RDI holds atom | (pic_off << 16).
    a.mov32_rr(Gpr::R8, Gpr::Rdi);
    a.and32_ri(Gpr::R8, 0xffff);
    a.shr32_imm(Gpr::Rdi, 16);
    a.mov_rm64(Gpr::R9, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Gpr::R9, Gpr::R9, FM_OFF_ICS as i32);
    a.add_rr(Gpr::R9, Gpr::Rdi);
    a.mov_rr(Gpr::Rdx, SCR0);
    a.mov_rr(Gpr::Rcx, SCR3);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rr(Gpr::Rdi, R_VM);
    call_helper_raw(&mut a, JitHelperId::CompactPutById);
    a.mov_ri32(SCR1, -1);
    a.test32_rr(Gpr::Rax, Gpr::Rax);
    a.jcc(Cc::E, done);
    a.xor32_rr(SCR1, SCR1);
    a.buf.bind(done);
    a.add_ri32(Gpr::Rsp, 8);
    restore_all_caller_regs(&mut a);
    a.ret();
}

/// `JitStubId::GetByValSlow`: Cold `CompactGetByVal` -> `SlowGetByVal`.
///
/// Inputs: `SCR0` = `obj`, `SCR2` = `key`.
/// Outputs: `SCR0` = `val`, `SCR1` = `vm->status` (`0` = OK).
pub(super) fn emit_cold_get_by_val_slow(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_miss = buf.new_label();
    let lbl_done = buf.new_label();
    let mut a = X64Asm::new(buf);

    save_all_caller_regs(&mut a);
    a.sub_ri32(Gpr::Rsp, 24); // 144 + 24 + 8 = 176 (16B aligned!)
    a.mov_mr64(Gpr::Rsp, 0, SCR0); // obj
    a.mov_mr64(Gpr::Rsp, 8, SCR2); // key

    // 1. `CompactGetByVal(vm, cage, obj, key, &OFF_TMP_OUT)`
    a.mov_rr(Gpr::Rcx, SCR2);
    a.mov_rr(Gpr::Rdx, SCR0);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.lea(Gpr::R8, Gpr::Rbp, OFF_TMP_OUT);
    call_helper_raw(&mut a, JitHelperId::CompactGetByVal);
    a.test32_rr(Gpr::Rax, Gpr::Rax);
    a.jcc(Cc::E, lbl_miss);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.xor32_rr(SCR1, SCR1);
    a.jmp(lbl_done);

    // 2. `SlowGetByVal(vm, obj, key)`
    a.buf.bind(lbl_miss);
    a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
    a.mov_rm64(Gpr::Rsi, Gpr::Rsp, 0);
    a.mov_rm64(Gpr::Rdx, Gpr::Rsp, 8);
    a.mov_rr(Gpr::Rdi, R_VM);
    call_helper_raw(&mut a, JitHelperId::SlowGetByVal);
    a.mov_rr(SCR0, Gpr::Rax);
    a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);

    a.buf.bind(lbl_done);
    a.add_ri32(Gpr::Rsp, 24);
    restore_all_caller_regs(&mut a);
    a.ret();
}

/// `JitStubId::PutByValSlow`: Cold `CompactPutByVal` -> `SlowPutByVal`.
///
/// Inputs: `SCR0` = `obj`, `SCR2` = `key`, `SCR3` = `val`.
/// Output: `SCR1` = `vm->status` (`0` = OK).
pub(super) fn emit_cold_put_by_val_slow(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_miss = buf.new_label();
    let lbl_done = buf.new_label();
    let mut a = X64Asm::new(buf);

    save_all_caller_regs(&mut a);
    a.sub_ri32(Gpr::Rsp, 24);
    a.mov_mr64(Gpr::Rsp, 0, SCR0); // obj
    a.mov_mr64(Gpr::Rsp, 8, SCR2); // key
    a.mov_mr64(Gpr::Rsp, 16, SCR3); // val

    // 1. `CompactPutByVal(vm, cage, obj, key, val)`
    a.mov_rr(Gpr::R8, SCR3);
    a.mov_rr(Gpr::Rcx, SCR2);
    a.mov_rr(Gpr::Rdx, SCR0);
    a.mov_rr(Gpr::Rsi, R_CAGE);
    a.mov_rr(Gpr::Rdi, R_VM);
    call_helper_raw(&mut a, JitHelperId::CompactPutByVal);
    a.test32_rr(Gpr::Rax, Gpr::Rax);
    a.jcc(Cc::E, lbl_miss);
    a.xor32_rr(SCR1, SCR1);
    a.jmp(lbl_done);

    // 2. `SlowPutByVal(vm, obj, key, val)`
    a.buf.bind(lbl_miss);
    a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
    a.mov_rm64(Gpr::Rsi, Gpr::Rsp, 0);
    a.mov_rm64(Gpr::Rdx, Gpr::Rsp, 8);
    a.mov_rm64(Gpr::Rcx, Gpr::Rsp, 16);
    a.mov_rr(Gpr::Rdi, R_VM);
    call_helper_raw(&mut a, JitHelperId::SlowPutByVal);
    a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);

    a.buf.bind(lbl_done);
    a.add_ri32(Gpr::Rsp, 24);
    restore_all_caller_regs(&mut a);
    a.ret();
}

// Private to CallSlow and its SSA caller, never returned as a dispatch status.
pub(super) const RETRY_NATIVE_CALL: i32 = -1;

/// `JitStubId::CallSlow`: Cold `CompactCallRegNoleaf` (`argc <= 2`) or `CompactCallNoleaf` (`3 <= argc <= 8`).
///
/// Inputs:
/// - `[rbp + OFF_TMP_OUT]`            = `cv`
/// - `[rbp + OFF_TMP_OUT - 8]`        = `tv`
/// - `[rbp + OFF_TMP_OUT - 16 - i*8]` = `args[i]` (`0 <= i < argc <= 8`, with `args[0..2]` undefined-padded if `argc < 2`)
/// - `SCR0` (`rax`) = `argc | (dst_bc_reg << 16)`
/// - `Gpr::Rdi`     = `pc | ((post_pc - pc) << 24)`
///
/// Output: `Gpr::Rax` (`eax`) = `DISPATCH_*` status (`[rbp + OFF_TMP_OUT]` = return value).
pub(super) fn emit_cold_call_slow(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_gt2 = buf.new_label();
    let lbl_done = buf.new_label();
    let mut a = X64Asm::new(buf);

    save_all_caller_regs(&mut a);
    a.sub_ri32(Gpr::Rsp, 24); // 144 + 24 + 8 = 176 (16B aligned!)
    a.mov_mr64(Gpr::Rsp, 0, SCR0);     // argc | (dst << 16)
    a.mov_mr64(Gpr::Rsp, 8, Gpr::Rdi); // pc | (len << 24)

    // A native call can still have unpublished SSA operands. Materialize its original
    // instruction before suspension. @ref LLP 0031.007#charge — retry with its pre-call operands.
    let ordinary = a.buf.new_label();
    a.mov_rm64(SCR2, R_VM, VM_OFF_FUEL_REMAINING_U64 as i32);
    a.cmp64_ri(SCR2, -1);
    a.jcc(Cc::E, ordinary);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    super::x86_64_call::check_signed_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, ordinary);
    a.mov32_rr(SCR0, SCR0);
    a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_NATIVE_FN);
    a.jcc(Cc::Ne, ordinary);
    a.cmp32_mi_sib(R_CAGE, SCR0, 4, ibex_vm::builtins::BuiltinId::ArrayFill as i32);
    a.jcc(Cc::Ne, ordinary);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);
    super::x86_64_call::check_signed_tag(&mut a, VAL_PTAG_OBJECT);
    a.jcc(Cc::Ne, ordinary);
    a.mov32_rr(SCR0, SCR0);
    a.cmp8_mi_sib(R_CAGE, SCR0, 0, CELL_ARRAY);
    a.jcc(Cc::Ne, ordinary);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4);
    a.cmp32_ri(SCR1, 1024);
    a.jcc(Cc::B, ordinary);
    a.shr32_imm(SCR1, 2);
    a.cmp_rr(SCR2, SCR1);
    a.jcc(Cc::Ae, ordinary);
    a.movzx_rm16(SCR3, Gpr::Rsp, 0);
    a.cmp32_ri(SCR3, 3);
    a.jcc(Cc::A, ordinary);
    a.mov_ri32(SCR0, RETRY_NATIVE_CALL);
    a.jmp(lbl_done);
    a.buf.bind(ordinary);

    a.movzx_rm16(SCR3, Gpr::Rsp, 0); // argc
    a.cmp32_ri(SCR3, 2);
    a.jcc(Cc::A, lbl_gt2);

    // `CompactCallRegNoleaf(vm, fp, fm, pc, post_pc, cv, tv, a0, a1, argc, dst, &OFF_TMP_OUT)`
    a.sub_ri32(Gpr::Rsp, 48); // saved args at [rsp+48], [rsp+56]
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8);  // tv
    a.mov_mr64(Gpr::Rsp, 0, SCR0);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 16); // a0
    a.mov_mr64(Gpr::Rsp, 8, SCR0);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 24); // a1
    a.mov_mr64(Gpr::Rsp, 16, SCR0);
    a.mov_mr64(Gpr::Rsp, 24, SCR3); // argc
    a.movzx_rm8(SCR0, Gpr::Rsp, 50); // dst
    a.mov_mr64(Gpr::Rsp, 32, SCR0);
    a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr64(Gpr::Rsp, 40, SCR0);
    a.mov_rm32(Gpr::Rcx, Gpr::Rsp, 56);
    a.mov32_rr(Gpr::R8, Gpr::Rcx);
    a.shr32_imm(Gpr::R8, 24);
    a.and32_ri(Gpr::Rcx, 0x00FF_FFFF);
    a.add32_rr(Gpr::R8, Gpr::Rcx);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_FP);
    a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT); // cv
    call_helper_raw(&mut a, JitHelperId::CompactCallRegNoleaf);
    a.add_ri32(Gpr::Rsp, 48);
    a.jmp(lbl_done);

    // `3 <= argc <= 8`: copy args into ascending stack buffer `[rsp+48..+112]` and call `CompactCallNoleaf`!
    a.buf.bind(lbl_gt2);
    a.sub_ri32(Gpr::Rsp, 112); // saved args at [rsp+112], [rsp+120]
    a.lea(SCR2, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.xor32_rr(Gpr::Rdi, Gpr::Rdi);
    let lbl_cp = a.buf.new_label();
    a.buf.bind(lbl_cp);
    a.mov_rm64(SCR0, SCR2, 0);
    a.mov_mr64_sib(Gpr::Rsp, Gpr::Rdi, 8, 48, SCR0);
    a.sub_ri32(SCR2, 8);
    a.add_ri32(Gpr::Rdi, 1);
    a.cmp32_rr(Gpr::Rdi, SCR3);
    a.jcc(Cc::B, lbl_cp);
    a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT - 8); // tv
    a.mov_mr64(Gpr::Rsp, 0, SCR0);
    a.lea(SCR0, Gpr::Rsp, 48); // args_ptr
    a.mov_mr64(Gpr::Rsp, 8, SCR0);
    a.mov_mr64(Gpr::Rsp, 16, SCR3); // argc
    a.movzx_rm8(SCR0, Gpr::Rsp, 114); // dst
    a.mov_mr64(Gpr::Rsp, 24, SCR0);
    a.lea(SCR0, Gpr::Rbp, OFF_TMP_OUT);
    a.mov_mr64(Gpr::Rsp, 32, SCR0);
    a.mov_rm32(Gpr::Rcx, Gpr::Rsp, 120);
    a.mov32_rr(Gpr::R8, Gpr::Rcx);
    a.shr32_imm(Gpr::R8, 24);
    a.and32_ri(Gpr::Rcx, 0x00FF_FFFF);
    a.add32_rr(Gpr::R8, Gpr::Rcx);
    a.mov_rr(Gpr::Rdi, R_VM);
    a.mov_rr(Gpr::Rsi, R_FP);
    a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Gpr::R9, Gpr::Rbp, OFF_TMP_OUT); // cv
    call_helper_raw(&mut a, JitHelperId::CompactCallNoleaf);
    a.add_ri32(Gpr::Rsp, 112);

    a.buf.bind(lbl_done);
    a.add_ri32(Gpr::Rsp, 24);
    restore_all_caller_regs(&mut a);
    a.ret();
}

#[cfg(all(test, unix, target_arch = "x86_64", feature = "jit"))]
mod tests {
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_vm::{RunOutcome, Vm, VmConfig};

    // @ref LLP 0032.002#2.4 — a changed property can execute JS before CallProp invokes the method.
    #[test]
    fn late_method_getters_preserve_calls_throws_and_fuel_pauses() {
        let source = r#"
            function Receiver(v) { this.v = v; }
            Receiver.prototype.adjust = function(x) {
                for (let i = 0; i < 2; ++i) this.v += x / 2;
                return this.v;
            };
            function invoke(obj, k) {
                const n = obj.v + k;
                return obj.adjust(k) + (n * 3 - 2 * n);
            }
            const obj = new Receiver(0);
            let sum = 0, calls = 0, methods = 0;
            for (let i = 0; i < 80; i++) sum += invoke(obj, 1);
            Object.defineProperty(Receiver.prototype, "adjust", {
                get() {
                    if (++calls === 2) throw 91;
                    return function(x) { methods++; return this.v + x; };
                }
            });
            sum += invoke(obj, 2);
            let caught = 0;
            try { invoke(obj, 2); } catch (e) { caught = e; }
            if (sum !== 6644 || obj.v !== 80 || calls !== 2 || methods !== 1 || caught !== 91) throw 1;
        "#;
        check_stepped(source);
    }

    #[test]
    fn large_fill_compiled_call_replays_with_all_operands_and_no_borrowing() {
        for call in ["a.fill(n)", "a[k](n)", "a.fill(n, 0, 300000)"] {
            let src = r#"
                function fill(a, k) {
                    let n = 1;
                    for (let i=0; i<4; ++i) n = 2*n+i;
                    return CALL;
                }
                for (let i=0; i<60; ++i) fill(new Array(4), "fill");
                const a = new Array(300000);
                const r = fill(a, "fill");
                if (r !== a || a[0] !== 27 || a[299999] !== 27) throw 1;
            "#.replace("CALL",call);
            let code = ibex_compile::compile_source(&src, &Default::default()).unwrap();
            let mut reference = Vm::new(VmConfig::default()).unwrap();
            reference.run_module(code.clone()).unwrap();
            let total = reference.fuel_spent();
            let mut vm = Vm::new(VmConfig {
                fuel_budget: 1000, nested_overdraw_cap: 0, ..Default::default()
            }).unwrap();
            install_runtime_jit(&mut vm, CompileConfig::default(), 1);
            let first = vm.run_module_stepped(code).unwrap();
            assert!(matches!(first, RunOutcome::OutOfFuel));
            assert!(vm.modules[0].jit_fns[1].is_some(), "fill caller did not compile: {call}");
            assert_eq!(vm.fuel_spent(), total - 75_000);
            assert!(matches!(vm.resume_with_fuel(75_000), Ok(RunOutcome::Completed(_))));
            assert_eq!(vm.fuel_spent(), total);
        }
    }

    #[test]
    fn bound_calls_pause_in_the_target_before_the_loop_continues() {
        for call in ["it.add(1)", "f(1)", "f(1,2,3,4,5,6,7,8,9)"] {
            let source = r#"
                function incr(k) {
                    for (var i=0;i<2;++i) this.n+=k;
                    return this.n;
                }
                function walk(it, f) {
                    var total=0;
                    for (var i=0;i<8;i++) total+=CALL;
                    return total;
                }
                var obj={n:0};
                obj.add=incr.bind(obj);
                for (var k=0;k<8;++k) walk(obj,obj.add);
                if (obj.n!==128) throw obj.n;
            "#
            .replace("CALL", call);
            check_stepped(&source);
        }
    }

    #[test]
    fn uncached_writes_preserve_the_assignment_frame_and_throw_site() {
        for (setup, frames) in [
            (r#"Object.defineProperty(o, "count", {writable:false});"#, 2),
            (r#"Object.freeze(o);"#, 2),
            ("delete o.count; Object.setPrototypeOf(o, {get count(){return 10}, set count(v){throw 43}});", 3),
        ] {
            let code = ibex_compile::compile_source(
                &r#"
                "use strict";
                function change(o, n) {
                    o.count = o.count + (-1);
                    if (n === 0) return 9;
                    let x = 0;
                    for (let i=0; i<n; ++i) x += 2;
                    return x;
                }
                let o = {count:2};
                for(let i=0; i<10; ++i) change(o,2);
                SETUP
                change(o,3);
                "#.replace("SETUP", setup),
                &Default::default(),
            ).unwrap();
            let run = |jit, stress| {
                let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
                vm.heap.gc_stress = stress;
                vm.state.gc_stress = u32::from(stress);
                if jit {
                    // Compile before any write feedback can specialize the access.
                    install_runtime_jit(&mut vm, CompileConfig::default(), 1);
                }
                assert!(matches!(vm.run_module(code.clone()), Err(ibex_vm::VmError::Thrown(_))));
                if jit {
                    assert!(vm.modules[0].jit_fns[1].is_some());
                }
                let report = vm.inspect_pending_exception();
                assert_eq!(report.vm_frames.len(), frames, "{}", report.format_with_stack());
                (report.summary, report.vm_frames, vm.fuel_spent())
            };
            let reference = run(false, false);
            assert_eq!(run(true, false), reference);
            assert_eq!(run(true, true), reference);
        }
    }

    #[test]
    fn cached_setters_charge_each_frame_entry_once() {
        for receiver in ["proto", "Object.create(proto)"] {
            let source = r#"
                function replace(rows, value) {
                    "use strict";
                    let n = 0;
                    for (let i=0; i<rows.length; ++i) {
                        let row = rows[i];
                        if (row.next) ++n;
                        row.next = value;
                    }
                    return n;
                }
                let gets = 0, sets = 0, last;
                const proto = {
                    get next() { ++gets; return {}; },
                    set next(x) { ++sets; last=x; }
                };
                const a={next:{}, pad:1}, b={pad:2, next:{}};
                const rows = [a, RECEIVER, b];
                for (let i=0; i<24; ++i) {
                    const value = {};
                    if (replace(rows,value)!==3 || last!==value ||
                        a.next!==value || b.next!==value) throw "effect";
                }
                if (gets!==24 || sets!==24) throw "count";
            "#
            .replace("RECEIVER", receiver);
            check_stepped(&source);
            let code = ibex_compile::compile_source(&source, &Default::default()).unwrap();
            let mut vm = Vm::new(VmConfig { lockdown: false, ..Default::default() }).unwrap();
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            vm.run_module(code).unwrap();
            assert!(vm.modules[0].jit_fns[1].is_some());
            assert_eq!(vm.modules[0].jit_evictions[1], 0);
        }
    }

    #[test]
    fn bound_native_returns_and_long_presets_preserve_call_ticks() {
        check_stepped(
            r#"
            function walk(f) {
                let total = 0;
                for (let i=0; i<8; i++) total += f(-i);
                return total;
            }
            const abs = Math.abs.bind(null);
            const max = Math.max.bind(null, 1, 2, 3);
            for (let i=0; i<8; i++) {
                if (walk(abs)!==28 || walk(max)!==24) throw i;
            }
        "#,
        );
    }

    #[test]
    fn paused_bound_calls_evaluate_accessors_and_arguments_once() {
        check_stepped(
            r#"
            var gets=0, args=0, obj={n:0};
            function incr(k,v) {
                for (var i=0;i<2;++i) this.n+=k+v;
            }
            var bound=incr.bind(obj,1);
            Object.defineProperty(obj,"add",{get(){++gets;return bound;}});
            function walk(it) {
                for (var i=0;i<8;i++) it.add(++args);
            }
            for (var k=0;k<8;++k) walk(obj);
            if (obj.n!==4288 || gets!==64 || args!==64) throw obj.n;
        "#,
        );
    }

    #[test]
    fn dynamic_call_and_update_resume_at_the_original_operation() {
        check_stepped(r#"
            function first(record) { return record.x++; }
            function second(record) { return --record.x; }
            function apply(fn, record) { return fn(record); }
            var record = {x: 0};
            for (var i = 0; i < 16; ++i) {
                if (apply(first, record) !== 0 || apply(second, record) !== 0) throw 1;
            }
            record.x = -0;
            if (1 / apply(first, record) !== -Infinity || record.x !== 1) throw 2;
            record.x = 2n;
            if (apply(second, record) !== 1n || record.x !== 1n) throw 3;
            var reads = 0;
            record.x = {valueOf() { ++reads; return "4"; }};
            if (apply(first, record) !== 4 || reads !== 1 || record.x !== 5) throw 4;
        "#);
    }

    fn check_stepped(source: &str) {
        let code = ibex_compile::compile_source(
            source,
            &ibex_compile::CompileOptions {
                is_script: true,
                ..Default::default()
            },
        )
        .unwrap();
        let run = |step, threshold| {
            let mut vm = Vm::new(VmConfig {
                lockdown: false,
                fuel_budget: step,
                ..Default::default()
            })
            .unwrap();
            if threshold != 0 {
                install_runtime_jit(&mut vm, CompileConfig::default(), threshold);
            }
            let mut outcome = vm.run_module_stepped(code.clone()).unwrap();
            let mut pauses = vec![];
            while matches!(outcome, RunOutcome::OutOfFuel) {
                pauses.push(vm.fuel_spent());
                assert!(pauses.len() < 1000);
                outcome = vm.resume_with_fuel(step).unwrap();
            }
            assert!(matches!(outcome, RunOutcome::Completed(_)));
            pauses.push(vm.fuel_spent());
            pauses
        };
        for step in [u64::MAX, 1, 2, 7, 23, 80, 321, 322, 323, 324] {
            let expected = run(step, 0);
            for threshold in [1, 4] {
                assert_eq!(
                    run(step, threshold),
                    expected,
                    "step={step}, threshold={threshold}"
                );
            }
        }
    }
}
