//! Position-independent VM-wide shared x86-64 runtime stub blob (`LLP 0032.001` §2.3 & `LLP 0032.002` §2.3).
//!
//! Emitted **ONCE** per VM (Arm B runtime W^X JIT slab) or **ONCE** per object file (Arm A `.text` +
//! `ibex_ssa_stubs` table installed into `VmState::jit_stubs`), replacing 3–4 KiB of duplicated
//! per-function stubs in every compiled JS function!
//!
//! ## Caller-Frame & TA-Cache Contract (Pass 2 Panel Lockstep):
//! - Shared stubs NEVER write to caller TA-cache slots (`OFF_TA_CACHE_0`) or `[rbp - 80]`!
//! - Shared stubs read only `[rbp + OFF_FM_PTR]` (read-only) and `[rbp + OFF_TMP_OUT .. -24]` scratch.
//! - Fast paths clobber ZERO allocatable GPRs (`rbx, r8, r9, r10, rcx`) and ZERO allocatable XMMs
//!   (`xmm0..xmm13`); slow C FFI paths (`SlowWriteBarrier`, `SlowStrictEq`) save/restore ALL
//!   caller-saved allocatable GPRs (`r8, r9, r10, rcx`) + XMMs (`xmm0..xmm13`) inside the shared stub
//!   and reload `R_CAGE` from `[R_VM + VM_OFF_CAGE_BASE]`!
//! - The fast `GetByVal` and `PutByVal` stubs require initialized caller cache slots.
//!   An SSA frame without them sends indexed reads directly to `GetByValSlow`.
//!
//! @ref LLP 0032.001#23-shared-runtime-stub-blob-archx86_64_vm_stubsrs--unified-across-both-arm-a--arm-b — shared VM stub page

use super::x86_64::{
    ALLOC_FP, ALLOC_GP, F_SCR0, F_SCR1, OFF_FM_PTR, OFF_TMP_OUT, R_CAGE, R_VM, SCR0, SCR1, SCR2,
    SCR3,
};
use super::x86_64_enc::{Cc, Gpr, X64Asm};
use super::{CodeBuf, Label, Section};
use crate::abi::*;
use ibex_vm::jit_rt::{JIT_STUB_COUNT, JitHelperId, JitStubId};

mod pointers;
pub(super) use pointers::expand_pointer;

/// Compiled position-independent shared stub blob + byte offsets for each `JitStubId`.
pub struct SharedStubBlob {
    pub bytes: Vec<u8>,
    pub offsets: [usize; JIT_STUB_COUNT],
}

/// Emit all caller-saved allocatable regs (`r8, r9, r10, rcx` + `xmm0..xmm13`) onto the stack
/// (`32 + 112 = 144` bytes, multiple of 16, preserving 16-byte stack alignment!).
fn emit_save_all_caller_regs(a: &mut X64Asm<'_>) {
    for &gr in ALLOC_GP.iter().skip(1) {
        a.push(gr);
    }
    a.sub_ri32(Gpr::Rsp, (ALLOC_FP.len() as i32) * 8); // 14 * 8 = 112 (16B aligned)
    for (i, &xr) in ALLOC_FP.iter().enumerate() {
        a.movsd_mr(Gpr::Rsp, (i as i32) * 8, xr);
    }
}

fn emit_restore_all_caller_regs(a: &mut X64Asm<'_>) {
    for (i, &xr) in ALLOC_FP.iter().enumerate() {
        a.movsd_rm(xr, Gpr::Rsp, (i as i32) * 8);
    }
    a.add_ri32(Gpr::Rsp, (ALLOC_FP.len() as i32) * 8);
    for &gr in ALLOC_GP.iter().skip(1).rev() {
        a.pop(gr);
    }
}

fn emit_call_vm_helper_raw(a: &mut X64Asm<'_>, id: JitHelperId) {
    a.mov_rm64(Gpr::R11, R_VM, VM_OFF_JIT_HELPERS as i32);
    a.mov_rm64(Gpr::R11, Gpr::R11, ((id as usize) * 8) as i32);
    a.call_r(Gpr::R11);
    a.mov_rm64(R_CAGE, R_VM, VM_OFF_CAGE_BASE as i32);
}

/// Build the complete position-independent x86-64 shared VM stub blob (`~4 KiB`).
pub fn build_x86_64_shared_stubs() -> SharedStubBlob {
    let mut buf = CodeBuf::new();
    let lbls: [Label; JIT_STUB_COUNT] = core::array::from_fn(|_| buf.new_label());

    let l_unpack = lbls[JitStubId::UnpackSv as usize];
    let l_pack = lbls[JitStubId::PackSv as usize];
    let l_eq = lbls[JitStubId::StrictEq as usize];
    let l_sc = lbls[JitStubId::StoreCell as usize];
    let l_gi = lbls[JitStubId::GetById as usize];
    let l_pi = lbls[JitStubId::PutById as usize];
    let l_gv = lbls[JitStubId::GetByVal as usize];
    let l_pv = lbls[JitStubId::PutByVal as usize];
    let l_gis = lbls[JitStubId::GetByIdSlow as usize];
    let l_pis = lbls[JitStubId::PutByIdSlow as usize];
    let l_gvs = lbls[JitStubId::GetByValSlow as usize];
    let l_pvs = lbls[JitStubId::PutByValSlow as usize];
    let l_cs = lbls[JitStubId::CallSlow as usize];

    emit_unpack_sv(&mut buf, l_unpack);
    emit_pack_sv(&mut buf, l_pack);
    emit_strict_eq(&mut buf, l_eq);
    emit_store_cell(&mut buf, l_sc, l_pack);
    emit_get_by_id(&mut buf, l_gi, l_unpack);
    emit_put_by_id(&mut buf, l_pi, l_pack);
    super::x86_64_stubs::emit_vm_get_by_val(&mut buf, l_gv, l_unpack);
    super::x86_64_stubs::emit_vm_put_by_val(&mut buf, l_pv, l_pack);
    super::x86_64_cold_stubs::emit_cold_get_by_id_slow(&mut buf, l_gis);
    super::x86_64_cold_stubs::emit_cold_put_by_id_slow(&mut buf, l_pis);
    super::x86_64_cold_stubs::emit_cold_get_by_val_slow(&mut buf, l_gvs);
    super::x86_64_cold_stubs::emit_cold_put_by_val_slow(&mut buf, l_pvs);
    super::x86_64_cold_stubs::emit_cold_call_slow(&mut buf, l_cs);

    let (bytes, offsets_vec) = buf
        .finish_with_labels(&lbls)
        .expect("shared x86_64 VM stub blob assembly must not fail");
    let mut offsets = [0usize; JIT_STUB_COUNT];
    offsets.copy_from_slice(&offsets_vec);
    SharedStubBlob { bytes, offsets }
}

fn align16(buf: &mut CodeBuf) {
    while (buf.cur_buf().len() & 15) != 0 {
        buf.emit_u8(0x90);
    }
}

/// `JitStubId::UnpackSv`: Input `SCR0` = `sv (u32)`. Output `SCR0` = `Value (u64)`.
fn emit_unpack_sv(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let mut a = X64Asm::new(buf);
    let lbl_not_smi = a.buf.new_label();
    let lbl_not_bd = a.buf.new_label();
    let lbl_imm = a.buf.new_label();
    let lbl_cell = a.buf.new_label();
    let lbl_sym = a.buf.new_label();
    let lbl_cap = a.buf.new_label();

    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    let combined = std::env::var_os("IBEX_JIT_NO_EARLY_TAG").is_none();
    if combined {
        pointers::combined(&mut a);
    }
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, lbl_not_smi);
    a.sar32_imm(SCR0, 3);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.ret();

    a.buf.bind(lbl_not_smi);
    if !combined {
        pointers::separate(&mut a);
    }
    a.cmp32_ri(SCR1, SV_TAG_BOXED_DOUBLE as i32);
    a.jcc(Cc::Ne, lbl_not_bd);
    a.and32_ri(SCR0, !7u32);
    a.mov_rm64_sib(SCR0, R_CAGE, SCR0, 1, BD_OFF_VAL as i32);
    a.ret();

    a.buf.bind(lbl_not_bd);
    a.cmp32_ri(SCR1, SV_TAG_IMMEDIATE as i32);
    a.jcc(Cc::E, lbl_imm);
    a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
    a.jcc(Cc::E, lbl_cell);
    a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
    a.jcc(Cc::E, lbl_sym);
    a.and32_ri(SCR0, !7u32);
    a.mov_ri64(SCR1, VAL_PTAG_BIGINT);
    a.or_rr(SCR0, SCR1);
    a.ret();

    a.buf.bind(lbl_cell);
    a.and32_ri(SCR0, !7u32);
    a.mov_ri64(SCR1, VAL_PTAG_CELL);
    a.or_rr(SCR0, SCR1);
    a.ret();

    a.buf.bind(lbl_sym);
    a.mov32_rr(SCR1, SCR0);
    a.shr32_imm(SCR0, 4);
    a.test32_ri(SCR1, 8);
    a.jcc(Cc::Ne, lbl_cap);
    a.mov_ri64(SCR1, ibex_value::value_core::ETAG_SYMBOL);
    a.or_rr(SCR0, SCR1);
    a.ret();
    a.buf.bind(lbl_cap);
    a.mov_ri64(SCR1, ibex_value::value_core::ETAG_HOST_CAP);
    a.or_rr(SCR0, SCR1);
    a.ret();

    a.buf.bind(lbl_imm);
    a.shr32_imm(SCR0, 3);
    let l1 = a.buf.new_label();
    let l2 = a.buf.new_label();
    let l3 = a.buf.new_label();
    let l4 = a.buf.new_label();
    a.cmp32_ri(SCR0, 1);
    a.jcc(Cc::E, l1);
    a.cmp32_ri(SCR0, 2);
    a.jcc(Cc::E, l2);
    a.cmp32_ri(SCR0, 3);
    a.jcc(Cc::E, l3);
    a.cmp32_ri(SCR0, 4);
    a.jcc(Cc::E, l4);
    a.mov_ri64(SCR0, VAL_ETAG_EMPTY);
    a.ret();
    a.buf.bind(l1);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    a.ret();
    a.buf.bind(l2);
    a.mov_ri64(SCR0, VAL_ETAG_NULL);
    a.ret();
    a.buf.bind(l3);
    a.mov_ri64(SCR0, VAL_ETAG_FALSE);
    a.ret();
    a.buf.bind(l4);
    a.mov_ri64(SCR0, VAL_ETAG_TRUE);
    a.ret();
}

// @ref LLP 0032.001#2.3 — compare the original bits in SCR0 after a
// signed 29-bit round trip. This also rejects -0 and unordered values.
pub(super) fn pack_number(a: &mut X64Asm<'_>, out: Gpr, miss: Label) {
    a.movq_xmm_gpr(F_SCR0, SCR0);
    a.cvttsd2si_r64(out, F_SCR0);
    a.shl32_imm(out, 3);
    a.mov32_rr(SCR1, out);
    a.sar32_imm(SCR1, 3);
    a.cvtsi2sd_r32(F_SCR1, SCR1);
    a.movq_gpr_xmm(SCR1, F_SCR1);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ne, miss);
    a.or32_ri(out, SV_TAG_SMI);
}

/// `JitStubId::PackSv`: Input `SCR0` = `Value (u64)` (preserves `SCR2`).
/// Output `SCR1 = 1` & `SCR0 = SmallValue (u32)`, or `SCR1 = 0` on miss.
fn emit_pack_sv(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let mut a = X64Asm::new(buf);
    let lbl_ok = a.buf.new_label();
    let lbl_miss = a.buf.new_label();
    let lbl_check_tag = a.buf.new_label();
    a.mov_ri64(SCR1, VAL_FIRST_TAG_BITS);
    a.cmp_rr(SCR0, SCR1);
    a.jcc(Cc::Ae, lbl_check_tag);
    pack_number(&mut a, SCR3, lbl_miss);
    a.mov32_rr(SCR0, SCR3);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_check_tag);
    a.mov_rr(SCR3, SCR0);
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR3, SCR1);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.cmp_rr(SCR3, SCR1);
    let lbl_not_obj = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_obj);
    a.mov32_rr(SCR0, SCR0);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_not_obj);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.cmp_rr(SCR3, SCR1);
    let lbl_not_str = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_str);
    a.mov32_rr(SCR0, SCR0);
    a.mov_ri32(SCR1, SV_TAG_STRING as i32);
    a.or32_rr(SCR0, SCR1);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_not_str);
    a.mov_ri64(SCR1, VAL_PTAG_CELL);
    a.cmp_rr(SCR3, SCR1);
    let lbl_not_cell = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_cell);
    a.mov32_rr(SCR0, SCR0);
    a.mov_ri32(SCR1, SV_TAG_CELL as i32);
    a.or32_rr(SCR0, SCR1);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_not_cell);
    a.mov_ri64(SCR1, VAL_ETAG_TRUE);
    a.cmp_rr(SCR0, SCR1);
    let lbl_not_t = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_t);
    a.mov_ri32(SCR0, ((4u32 << 3) | SV_TAG_IMMEDIATE) as i32);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_not_t);
    a.mov_ri64(SCR1, VAL_ETAG_FALSE);
    a.cmp_rr(SCR0, SCR1);
    let lbl_not_f = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_f);
    a.mov_ri32(SCR0, ((3u32 << 3) | SV_TAG_IMMEDIATE) as i32);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_not_f);
    a.mov_ri64(SCR1, VAL_ETAG_UNDEFINED);
    a.cmp_rr(SCR0, SCR1);
    let lbl_not_u = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_u);
    a.mov_ri32(SCR0, ((1u32 << 3) | SV_TAG_IMMEDIATE) as i32);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_not_u);
    a.mov_ri64(SCR1, VAL_ETAG_NULL);
    a.cmp_rr(SCR0, SCR1);
    let lbl_not_null = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_null);
    a.mov_ri32(SCR0, ((2u32 << 3) | SV_TAG_IMMEDIATE) as i32);
    a.jmp(lbl_ok);

    a.buf.bind(lbl_not_null);
    a.mov_rr(SCR3, SCR0);
    a.mov_ri64(SCR1, VAL_ETAG_MASK);
    a.and_rr(SCR3, SCR1);
    a.mov_ri64(SCR1, VAL_ETAG_SYMBOL);
    a.cmp_rr(SCR3, SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov32_rr(SCR1, SCR0);
    a.cmp32_ri(SCR1, 1 << 28);
    a.jcc(Cc::Ae, lbl_miss);
    a.shl32_imm(SCR1, 4);
    a.or32_ri(SCR1, SV_TAG_SYM_OR_CAP);
    a.mov32_rr(SCR0, SCR1);

    a.buf.bind(lbl_ok);
    a.mov_ri32(SCR1, 1);
    a.ret();
    a.buf.bind(lbl_miss);
    a.xor32_rr(SCR1, SCR1);
    a.ret();
}

/// `JitStubId::StrictEq`: Inputs `SCR0 = va`, `SCR1 = vb`. Output `SCR0 = 0 | 1`.
fn emit_strict_eq(buf: &mut CodeBuf, lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_num = buf.new_label();
    let lbl_slow_str = buf.new_label();
    let lbl_slow = buf.new_label();
    let lbl_true = buf.new_label();
    let lbl_false = buf.new_label();
    {
        let mut a = X64Asm::new(buf);
        a.mov_ri64(SCR2, VAL_FIRST_TAG_BITS);
        a.cmp_rr(SCR0, SCR2);
        let lbl_not_both_num = a.buf.new_label();
        a.jcc(Cc::Ae, lbl_not_both_num);
        a.cmp_rr(SCR1, SCR2);
        a.jcc(Cc::B, lbl_num);
        a.buf.bind(lbl_not_both_num);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::E, lbl_true);
        a.mov_rr(SCR2, SCR0);
        a.mov_ri64(SCR3, VAL_PTAG_MASK);
        a.and_rr(SCR2, SCR3);
        a.mov_rr(Gpr::Rdi, SCR1);
        a.and_rr(Gpr::Rdi, SCR3);
        a.cmp_rr(SCR2, Gpr::Rdi);
        a.jcc(Cc::Ne, lbl_false);
        a.mov_ri64(SCR3, VAL_PTAG_STRING);
        a.cmp_rr(SCR2, SCR3);
        let lbl_check_bigint = a.buf.new_label();
        a.jcc(Cc::Ne, lbl_check_bigint);
        a.mov32_rr(SCR2, SCR0);
        a.mov32_rr(SCR3, SCR1);
        a.mov_rm32_sib(Gpr::Rdi, R_CAGE, SCR2, 1, 4);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, 4);
        a.cmp32_rr(Gpr::Rdi, SCR0);
        a.jcc(Cc::Ne, lbl_false);
        a.test32_rr(Gpr::Rdi, Gpr::Rdi);
        a.jcc(Cc::E, lbl_true);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 0);
        a.and32_ri(SCR0, 0x00FF | C_FLAG_TWO_BYTE);
        a.cmp32_ri(SCR0, CELL_STRING_INLINE as i32);
        a.jcc(Cc::Ne, lbl_slow_str);
        a.mov_rm32_sib(SCR0, R_CAGE, SCR3, 1, 0);
        a.and32_ri(SCR0, 0x00FF | C_FLAG_TWO_BYTE);
        a.cmp32_ri(SCR0, CELL_STRING_INLINE as i32);
        a.jcc(Cc::Ne, lbl_slow_str);
        a.lea_sib(SCR2, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
        a.lea_sib(SCR3, R_CAGE, SCR3, 1, STR_INLINE_OFF_DATA as i32);
        let lbl_loop = a.buf.new_label();
        a.xor32_rr(SCR0, SCR0);
        a.buf.bind(lbl_loop);
        a.movzx_rm8_sib(SCR1, SCR2, SCR0, 1, 0);
        a.buf.emit_bytes(&[0x44, 0x38, 0x1C, 0x06]); // cmp [rsi + rax], r11b
        a.jcc(Cc::Ne, lbl_false);
        a.add_ri32(SCR0, 1);
        a.cmp32_rr(SCR0, Gpr::Rdi);
        a.jcc(Cc::B, lbl_loop);
        a.jmp(lbl_true);

        a.buf.bind(lbl_check_bigint);
        a.mov_ri64(SCR3, VAL_PTAG_BIGINT);
        a.cmp_rr(SCR2, SCR3);
        a.jcc(Cc::E, lbl_slow);
        a.jmp(lbl_false);

        a.buf.bind(lbl_num);
        a.movq_xmm_gpr(F_SCR0, SCR0);
        a.movq_xmm_gpr(F_SCR1, SCR1);
        a.ucomisd(F_SCR0, F_SCR1);
        a.jcc(Cc::P, lbl_false);
        a.jcc(Cc::E, lbl_true);
        a.jmp(lbl_false);

        a.buf.bind(lbl_true);
        a.mov_ri32(SCR0, 1);
        a.ret();
        a.buf.bind(lbl_false);
        a.xor32_rr(SCR0, SCR0);
        a.ret();
    }
    buf.set_section(Section::Far);
    buf.bind(lbl_slow_str);
    {
        let mut a = X64Asm::new(buf);
        a.mov_ri64(SCR0, VAL_PTAG_STRING);
        a.or_rr(SCR0, SCR2);
    }
    buf.bind(lbl_slow);
    {
        // Note: `SCR0` = `va` (`rax`), `SCR1` = `vb` (`r11`). `emit_save_all_caller_regs` preserves
        // `rax` and `r11` (it only pushes `r8, r9, r10, rcx` and saves `xmm0..xmm13`!).
        let mut a = X64Asm::new(buf);
        a.sub_ri32(Gpr::Rsp, 8);
        emit_save_all_caller_regs(&mut a);
        a.mov_rr(Gpr::Rdx, SCR1);
        a.mov_rr(Gpr::Rsi, SCR0);
        a.mov_rr(Gpr::Rdi, R_VM);
        emit_call_vm_helper_raw(&mut a, JitHelperId::SlowStrictEq);
        emit_restore_all_caller_regs(&mut a);
        a.add_ri32(Gpr::Rsp, 8);
        a.test32_rr(Gpr::Rax, Gpr::Rax);
        a.setcc(Cc::Ne, SCR0);
        a.ret();
    }
}

/// `JitStubId::StoreCell`: Inputs `SCR2 = cell_off (u32)`, `SCR0 = tagged val`.
/// Outputs `SCR1 = 1` on inline hit (write + WB done), `SCR1 = 0` on miss (`SlowStoreCell`).
fn emit_store_cell(buf: &mut CodeBuf, lbl: Label, pack_lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_miss = buf.new_label();
    let lbl_ok = buf.new_label();
    let lbl_wb = buf.new_label();
    {
        let mut a = X64Asm::new(buf);
        a.call_rel(pack_lbl);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, lbl_miss);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32, SCR0);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::E, lbl_ok);
        a.cmp32_ri(SCR1, SV_TAG_IMMEDIATE as i32);
        a.jcc(Cc::E, lbl_ok);
        a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
        a.jcc(Cc::E, lbl_ok);
        a.mov32_rr(SCR1, SCR2);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR1, SCR3);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::B, lbl_ok);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, !7u32);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR1, SCR3);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::Ae, lbl_ok);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, 1u32 << 14); // FLAG_REMEMBERED
        a.jcc(Cc::E, lbl_wb);
        a.buf.bind(lbl_ok);
        a.mov_ri32(SCR1, 1);
        a.ret();
        a.buf.bind(lbl_miss);
        a.xor32_rr(SCR1, SCR1);
        a.ret();
    }
    buf.set_section(Section::Far);
    buf.bind(lbl_wb);
    {
        let mut a = X64Asm::new(buf);
        a.sub_ri32(Gpr::Rsp, 8);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);
        emit_save_all_caller_regs(&mut a);
        a.mov_rr(Gpr::Rdi, R_VM);
        a.mov_rm32(Gpr::Rsi, Gpr::Rbp, OFF_TMP_OUT - 8);
        emit_call_vm_helper_raw(&mut a, JitHelperId::SlowWriteBarrier);
        emit_restore_all_caller_regs(&mut a);
        a.add_ri32(Gpr::Rsp, 8);
        a.jmp(lbl_ok);
    }
}

/// `JitStubId::GetById`: Inputs `SCR0 = obj`, `SCR2 = ic * SIZE_PIC4`, `Gpr::Rdi = atom (u16)`.
/// Probes all 4 `Pic4` entries + synthetic shapes + 2-way `vm->mega_get` (`LLP 0032.002` §2.3)!
/// Outputs: `SCR1 = 1` & `SCR0 = val` on hit, `SCR1 = 0` on miss.
fn emit_get_by_id(buf: &mut CodeBuf, lbl: Label, unpack_lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_miss = buf.new_label();
    let lbl_check_str = buf.new_label();
    let lbl_hit = buf.new_label();
    let lbl_check_ov = buf.new_label();
    let lbl_check_proto = buf.new_label();
    let lbl_check_proto_ov = buf.new_label();
    let lbl_unpack = buf.new_label();
    let lbl_mega = buf.new_label();
    let mut a = X64Asm::new(buf);
    // Save `atom` in `[rbp + OFF_TMP_OUT - 32]`? NO — do NOT clobber `[rbp + OFF_TMP_OUT - 24]`!
    // Wait: we only read `atom` on `lbl_mega` (Pic4 miss), and `CallProp` has NOT stored `args[0]`
    // yet (`emit_call_fast_or_slow` writes `OFF_TMP_OUT - 16..` AFTER `GetById`!), so `-24` is safe
    // ONLY when `GetById` itself doesn't collide with `OFF_TMP_OUT - 8` (`tv`). Keep `-24`!
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 24, Gpr::Rdi);
    a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_FM_PTR);
    a.mov_rm64(Gpr::Rdi, Gpr::Rdi, FM_OFF_ICS as i32);
    a.add_rr(Gpr::Rdi, SCR2);

    a.mov_rr(SCR2, SCR0);
    a.mov_ri64(SCR1, VAL_PTAG_MASK);
    a.and_rr(SCR2, SCR1);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.cmp_rr(SCR2, SCR1);
    a.jcc(Cc::Ne, lbl_check_str);

    a.mov32_rr(SCR2, SCR0); // obj_off
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0); // meta
    a.mov32_rr(SCR3, SCR1);
    a.and32_ri(SCR3, 0xFF);
    let lbl_check_arr = a.buf.new_label();
    let lbl_check_set = a.buf.new_label();
    let lbl_check_map = a.buf.new_label();
    let lbl_synth_probe = a.buf.new_label();
    a.cmp32_ri(SCR3, CELL_OBJECT as i32);
    a.jcc(Cc::Ne, lbl_check_arr);
    a.shr32_imm(SCR1, 16); // inline_cap
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4); // shape_id
    a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_SHAPE_ID as i32);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::E, lbl_hit);
    for k in 1..4 {
        let off = (k * SIZE_PIC_ENTRY) as i32;
        a.mov_rm32(SCR0, Gpr::Rdi, off + PIC_OFF_SHAPE_ID as i32);
        a.cmp32_rr(SCR0, SCR3);
        let lbl_next = a.buf.new_label();
        a.jcc(Cc::Ne, lbl_next);
        a.add_ri32(Gpr::Rdi, off);
        a.jmp(lbl_hit);
        a.buf.bind(lbl_next);
    }
    a.jmp(lbl_mega);

    a.buf.bind(lbl_check_str);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.cmp_rr(SCR2, SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri32(SCR3, C_SYNTH_SHAPE_STRING as i32);
    a.jmp(lbl_synth_probe);

    a.buf.bind(lbl_check_arr);
    a.cmp32_ri(SCR3, CELL_ARRAY as i32);
    a.jcc(Cc::Ne, lbl_check_set);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_PROTO as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_ARRAY_PROTO as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri32(SCR3, C_SYNTH_SHAPE_ARRAY as i32);
    a.jmp(lbl_synth_probe);

    a.buf.bind(lbl_check_set);
    a.cmp32_ri(SCR3, CELL_SET as i32);
    a.jcc(Cc::Ne, lbl_check_map);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, COL_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, COL_OFF_PROTO as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_SET_PROTO as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri32(SCR3, C_SYNTH_SHAPE_SET as i32);
    a.jmp(lbl_synth_probe);

    a.buf.bind(lbl_check_map);
    let lbl_check_weakmap = a.buf.new_label();
    let lbl_check_regexp = a.buf.new_label();
    a.cmp32_ri(SCR3, CELL_MAP as i32);
    a.jcc(Cc::Ne, lbl_check_weakmap);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, COL_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, COL_OFF_PROTO as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_MAP_PROTO as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri32(SCR3, C_SYNTH_SHAPE_MAP as i32);
    a.jmp(lbl_synth_probe);

    a.buf.bind(lbl_check_weakmap);
    a.cmp32_ri(SCR3, CELL_WEAKMAP as i32);
    a.jcc(Cc::Ne, lbl_check_regexp);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, COL_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, COL_OFF_PROTO as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_WEAKMAP_PROTO as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri32(SCR3, C_SYNTH_SHAPE_WEAKMAP as i32);
    a.jmp(lbl_synth_probe);

    a.buf.bind(lbl_check_regexp);
    a.cmp32_ri(SCR3, CELL_REGEXP as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, REGEXP_OFF_PROPS as i32);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, REGEXP_OFF_PROTO as i32);
    a.mov_rm32(SCR0, R_VM, VM_OFF_REGEXP_PROTO as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri32(SCR3, C_SYNTH_SHAPE_REGEXP as i32);

    // @ref LLP 0032.002#23-single-implementation-inline-hit-path-pic4--mega_get--pic_add_inline-archx86_64_icrs--archx86_64_vm_stubsrs — synthetic shapes share all four cache entries
    a.buf.bind(lbl_synth_probe);
    let synth_hit = a.buf.new_label();
    for k in 0..4 {
        if k != 0 {
            a.add_ri32(Gpr::Rdi, SIZE_PIC_ENTRY as i32);
        }
        a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_SHAPE_ID as i32);
        a.cmp32_rr(SCR0, SCR3);
        a.jcc(Cc::E, synth_hit);
    }
    a.jmp(lbl_miss);
    a.buf.bind(synth_hit);
    a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_KIND_EPOCH as i32);
    a.mov32_rr(SCR3, SCR0);
    a.and32_ri(SCR3, 0xFF);
    a.cmp32_ri(SCR3, C_PIC_REGEXP_LAST_INDEX as i32);
    a.jcc(Cc::Ne, lbl_check_proto);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, REGEXP_OFF_LAST_INDEX as i32);
    a.jmp(lbl_unpack);

    a.buf.bind(lbl_hit);
    a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_KIND_EPOCH as i32);
    a.mov32_rr(SCR3, SCR0);
    a.and32_ri(SCR3, 0xFF);
    a.cmp32_ri(SCR3, C_PIC_OWN_INLINE as i32);
    a.jcc(Cc::Ne, lbl_check_ov);
    a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::Ae, lbl_miss);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, lbl_miss);
    a.jmp(lbl_unpack);

    a.buf.bind(lbl_check_ov);
    a.cmp32_ri(SCR3, C_PIC_OWN_OVERFLOW as i32);
    a.jcc(Cc::Ne, lbl_check_proto);
    // @ref LLP 0032.002#2.4 — overflow indices are relative to the sampled inline capacity.
    a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_AUX_U32 as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_OVERFLOW as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, lbl_miss);
    a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, SVA_OFF_LEN as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::Ae, lbl_miss);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
    a.jcc(Cc::E, lbl_miss);
    a.jmp(lbl_unpack);

    a.buf.bind(lbl_check_proto);
    a.cmp32_ri(SCR3, C_PIC_PROTO_INLINE as i32);
    a.jcc(Cc::Ne, lbl_check_proto_ov);
    a.shr32_imm(SCR0, 8);
    a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.and32_ri(SCR3, 0x00FF_FFFF);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32(SCR2, Gpr::Rdi, PIC_OFF_AUX_U32 as i32);
    a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
    a.jmp(lbl_unpack);

    a.buf.bind(lbl_check_proto_ov);
    a.cmp32_ri(SCR3, C_PIC_ABSENT as i32);
    let lbl_not_absent = a.buf.new_label();
    a.jcc(Cc::Ne, lbl_not_absent);
    a.shr32_imm(SCR0, 8);
    a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.and32_ri(SCR3, 0x00FF_FFFF);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_ri64(SCR0, VAL_ETAG_UNDEFINED);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_not_absent);
    a.cmp32_ri(SCR3, C_PIC_PROTO_OVERFLOW as i32);
    a.jcc(Cc::Ne, lbl_miss);
    a.shr32_imm(SCR0, 8);
    a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
    a.and32_ri(SCR3, 0x00FF_FFFF);
    a.cmp32_rr(SCR0, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32(SCR2, Gpr::Rdi, PIC_OFF_AUX_U32 as i32);
    a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_OVERFLOW as i32);
    a.test32_rr(SCR2, SCR2);
    a.jcc(Cc::E, lbl_miss);
    a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, SVA_OFF_LEN as i32);
    a.cmp32_rr(SCR3, SCR1);
    a.jcc(Cc::Ae, lbl_miss);
    a.lea_sib(SCR2, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);

    a.buf.bind(lbl_unpack);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    let lbl_not_obj_sv = a.buf.new_label();
    a.test32_rr(SCR1, SCR1); // SV_TAG_OBJECT == 0
    a.jcc(Cc::Ne, lbl_not_obj_sv);
    a.mov32_rr(SCR0, SCR0);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_not_obj_sv);
    let lbl_not_smi_sv = a.buf.new_label();
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32); // SV_TAG_SMI == 4
    a.jcc(Cc::Ne, lbl_not_smi_sv);
    a.sar32_imm(SCR0, 3);
    a.cvtsi2sd_r32(F_SCR0, SCR0);
    a.movq_gpr_xmm(SCR0, F_SCR0);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_not_smi_sv);
    let lbl_not_str_sv = a.buf.new_label();
    a.cmp32_ri(SCR1, SV_TAG_STRING as i32); // SV_TAG_STRING == 1
    a.jcc(Cc::Ne, lbl_not_str_sv);
    a.and32_ri(SCR0, !7u32);
    a.mov_ri64(SCR1, VAL_PTAG_STRING);
    a.or_rr(SCR0, SCR1);
    a.mov_ri32(SCR1, 1);
    a.ret();

    a.buf.bind(lbl_not_str_sv);
    a.call_rel(unpack_lbl);
    a.mov_ri32(SCR1, 1);
    a.ret();

    // 2-way `vm->mega_get` probe on `Pic4` miss for `CELL_OBJECT` (`LLP 0032.002` §2.3)!
    // On entry: `SCR2 = obj_off`, `SCR1 = inline_cap`, `SCR3 = shape_id`, `[rbp + OFF_TMP_OUT - 24] = atom`.
    a.buf.bind(lbl_mega);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR1); // save inline_cap
    a.mov_rm32(SCR0, R_VM, VM_OFF_CUR_MODULE_ID as i32);
    a.shl32_imm(SCR0, 16);
    a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 24); // atom
    a.or32_rr(SCR0, SCR1); // SCR0 = mkey = (cur_module_id << 16) | atom
    a.imul32_rri(Gpr::Rdi, SCR3, 2654435761u32);
    a.imul32_rri(SCR1, SCR0, 40503u32);
    a.xor32_rr(Gpr::Rdi, SCR1);
    a.and32_ri(Gpr::Rdi, 4094);
    // Multiply `base` by `SIZE_MEGA_GET_ENTRY (24)` = `(base * 3) << 3`
    a.lea_sib(Gpr::Rdi, Gpr::Rdi, Gpr::Rdi, 2, 0);
    a.shl32_imm(Gpr::Rdi, 3);
    a.mov_rm64(SCR1, R_VM, VM_OFF_MEGA_GET as i32);
    a.add_rr(Gpr::Rdi, SCR1); // Rdi = &vm->mega_get[base]
    let lbl_mg_hit = a.buf.new_label();
    let lbl_mg_way1 = a.buf.new_label();
    a.mov_rm32(SCR1, Gpr::Rdi, MG_OFF_SHAPE_ID as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, lbl_mg_way1);
    a.mov_rm32(SCR1, Gpr::Rdi, MG_OFF_MOD_KEY as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::E, lbl_mg_hit);
    a.buf.bind(lbl_mg_way1);
    a.add_ri32(Gpr::Rdi, SIZE_MEGA_GET_ENTRY as i32);
    a.mov_rm32(SCR1, Gpr::Rdi, MG_OFF_SHAPE_ID as i32);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, lbl_miss);
    a.mov_rm32(SCR1, Gpr::Rdi, MG_OFF_MOD_KEY as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, lbl_miss);

    a.buf.bind(lbl_mg_hit);
    a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 16); // restore inline_cap
    // @ref LLP 0032.002#2.3 — the live megamorphic entry has the same
    // payload as a PicEntry after its extra module key. Both overflow
    // paths must check the backing storage before unpacking a value.
    const EXTRA: usize = MG_OFF_AUX_U32 - PIC_OFF_AUX_U32;
    const {
        assert!(MG_OFF_SLOT == PIC_OFF_SLOT + EXTRA);
        assert!(MG_OFF_KIND_EPOCH == PIC_OFF_KIND_EPOCH + EXTRA);
    }
    a.add_ri32(Gpr::Rdi, EXTRA as i32);
    a.jmp(lbl_hit);

    a.buf.bind(lbl_miss);
    a.xor32_rr(SCR1, SCR1);
    a.ret();
}

/// `JitStubId::PutById`: Inputs `SCR0 = obj`, `SCR3 = val`, `SCR2 = ic * SIZE_PIC4`.
/// Outputs `SCR1 = 1` on inline hit (write + WB done), `SCR1 = 0` on miss.
fn emit_put_by_id(buf: &mut CodeBuf, lbl: Label, pack_lbl: Label) {
    buf.set_section(Section::Hot);
    align16(buf);
    buf.bind(lbl);
    let lbl_miss = buf.new_label();
    let lbl_hit = buf.new_label();
    let lbl_wb = buf.new_label();
    let lbl_ok = buf.new_label();
    {
        let mut a = X64Asm::new(buf);
        a.mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR3);
        a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_FM_PTR);
        a.mov_rm64(Gpr::Rdi, Gpr::Rdi, FM_OFF_ICS as i32);
        a.add_rr(Gpr::Rdi, SCR2);

        a.mov_rr(SCR2, SCR0);
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.and_rr(SCR2, SCR1);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.cmp_rr(SCR2, SCR1);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov32_rr(SCR2, SCR0);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.mov32_rr(SCR3, SCR1);
        a.and32_ri(SCR3, 0xFF | C_FLAG_FROZEN);
        let lbl_check_regexp = a.buf.new_label();
        a.cmp32_ri(SCR3, CELL_OBJECT as i32);
        a.jcc(Cc::Ne, lbl_check_regexp);
        a.shr32_imm(SCR1, 16);
        a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4);
        a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_SHAPE_ID as i32);
        a.cmp32_rr(SCR0, SCR3);
        a.jcc(Cc::E, lbl_hit);
        for k in 1..4 {
            let off = (k * SIZE_PIC_ENTRY) as i32;
            a.mov_rm32(SCR0, Gpr::Rdi, off + PIC_OFF_SHAPE_ID as i32);
            a.cmp32_rr(SCR0, SCR3);
            let lbl_next = a.buf.new_label();
            a.jcc(Cc::Ne, lbl_next);
            a.add_ri32(Gpr::Rdi, off);
            a.jmp(lbl_hit);
            a.buf.bind(lbl_next);
        }
        a.jmp(lbl_miss);

        a.buf.bind(lbl_check_regexp);
        a.cmp32_ri(SCR3, CELL_REGEXP as i32);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, REGEXP_OFF_PROPS as i32);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_SHAPE_ID as i32);
        a.cmp32_ri(SCR0, C_SYNTH_SHAPE_REGEXP as i32);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_KIND_EPOCH as i32);
        a.and32_ri(SCR0, 0xFF);
        a.cmp32_ri(SCR0, C_PIC_REGEXP_LAST_INDEX as i32);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.call_rel(pack_lbl);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, lbl_miss);
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, REGEXP_OFF_LAST_INDEX as i32, SCR0);
        let lbl_check_wb = a.buf.new_label();
        a.jmp(lbl_check_wb);

        a.buf.bind(lbl_hit);
        a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_KIND_EPOCH as i32);
        a.and32_ri(SCR0, 0xFF);
        let lbl_try_ov = a.buf.new_label();
        a.cmp32_ri(SCR0, C_PIC_OWN_INLINE as i32);
        a.jcc(Cc::Ne, lbl_try_ov);
        a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, lbl_miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR3);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.call_rel(pack_lbl);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, lbl_miss);
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16);
        a.lea_sib(Gpr::Rdi, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
        a.mov_mr32_sib(Gpr::Rdi, SCR3, 4, 0, SCR0);
        a.jmp(lbl_check_wb);

        a.buf.bind(lbl_try_ov);
        let lbl_try_add = a.buf.new_label();
        a.cmp32_ri(SCR0, C_PIC_OWN_OVERFLOW as i32);
        a.jcc(Cc::Ne, lbl_try_add);
        // @ref LLP 0032.002#2.4 — the same capacity check precedes stores and packing.
        a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_AUX_U32 as i32);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_OVERFLOW as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, lbl_miss);
        a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, SVA_OFF_LEN as i32);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, lbl_miss);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR3);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.call_rel(pack_lbl);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, lbl_miss);
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16);
        a.lea_sib(Gpr::Rdi, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
        a.mov_mr32_sib(Gpr::Rdi, SCR3, 4, 0, SCR0);
        a.jmp(lbl_check_wb);

        a.buf.bind(lbl_try_add);
        a.cmp32_ri(SCR0, C_PIC_ADD_INLINE as i32);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_KIND_EPOCH as i32);
        a.shr32_imm(SCR0, 8);
        a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
        a.and32_ri(SCR3, 0x00FF_FFFF);
        a.cmp32_rr(SCR0, SCR3);
        a.jcc(Cc::Ne, lbl_miss);
        a.mov_rm32(SCR3, Gpr::Rdi, PIC_OFF_SLOT as i32);
        a.cmp32_rr(SCR3, SCR1);
        a.jcc(Cc::Ae, lbl_miss);
        a.mov_rm32(SCR0, Gpr::Rdi, PIC_OFF_AUX_U32 as i32);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR2);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR3);
        a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 24, SCR0);
        a.mov_rm64(SCR0, Gpr::Rbp, OFF_TMP_OUT);
        a.call_rel(pack_lbl);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::E, lbl_miss);
        a.mov_rm32(SCR2, Gpr::Rbp, OFF_TMP_OUT - 8);
        a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 16);
        a.mov_rm32(Gpr::Rdi, Gpr::Rbp, OFF_TMP_OUT - 24);
        a.mov_mr32_sib(R_CAGE, SCR2, 1, 4, Gpr::Rdi);
        a.lea_sib(Gpr::Rdi, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
        a.mov_mr32_sib(Gpr::Rdi, SCR3, 4, 0, SCR0);

        a.buf.bind(lbl_check_wb);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
        a.jcc(Cc::E, lbl_ok);
        a.cmp32_ri(SCR1, SV_TAG_IMMEDIATE as i32);
        a.jcc(Cc::E, lbl_ok);
        a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
        a.jcc(Cc::E, lbl_ok);
        a.mov32_rr(SCR1, SCR2);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR1, SCR3);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::B, lbl_ok);
        a.mov32_rr(SCR1, SCR0);
        a.and32_ri(SCR1, !7u32);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
        a.sub32_rr(SCR1, SCR3);
        a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
        a.cmp32_rr(SCR1, SCR3);
        a.jcc(Cc::Ae, lbl_ok);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, 1u32 << 14);
        a.jcc(Cc::E, lbl_wb);
        a.buf.bind(lbl_ok);
        a.mov_ri32(SCR1, 1);
        a.ret();

        a.buf.bind(lbl_miss);
        a.xor32_rr(SCR1, SCR1);
        a.ret();
    }
    buf.set_section(Section::Far);
    buf.bind(lbl_wb);
    {
        let mut a = X64Asm::new(buf);
        a.sub_ri32(Gpr::Rsp, 8);
        emit_save_all_caller_regs(&mut a);
        a.mov_rr(Gpr::Rdi, R_VM);
        a.mov_rm32(Gpr::Rsi, Gpr::Rbp, OFF_TMP_OUT - 8);
        emit_call_vm_helper_raw(&mut a, JitHelperId::SlowWriteBarrier);
        emit_restore_all_caller_regs(&mut a);
        a.add_ri32(Gpr::Rsp, 8);
        a.jmp(lbl_ok);
    }
}

#[cfg(all(test, feature = "jit", unix))]
pub(super) mod tests {
    mod field_choices;
    mod nested;
    mod power;
    mod remainder;
    use crate::{CompileConfig, driver_jit::install_runtime_jit};
    use ibex_compile::{CompileOptions, compile_source};
    use ibex_vm::{RunOutcome, Vm, VmConfig};
    use ibex_value::Value;
    fn new_vm() -> Vm {
        Vm::new(VmConfig { lockdown: false, ..VmConfig::default() }).unwrap()
    }
    // @ref LLP 0032.002#2.4 — the baseline tier and specialized entry paths are x86-64 only.
    fn assert_x86_compiled(vm: &Vm, name: &str) {
        if cfg!(target_arch = "x86_64") {
            let m = &vm.modules[0];
            assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                m.jit_fns[i].is_some() && m.view().string_to_rust(meta.name_str).as_deref() == Some(name)
            }), "{name}");
        }
    }

    #[test]
    fn loose_comparisons_guard_both_inputs_before_coercion() {
        let src = r#"
            function score(x,y,k) {
                const same = x == y;
                const different = x != y;
                return (k & 7) + (same ? 10 : 0) + (different ? 20 : 0);
            }
            let calls = 0;
            const obj = { valueOf(){ calls++; return 3; } };
            let sum = 0;
            for(let i=0;i<24;i++) sum += score(i, i&3, i);
            globalThis.result = sum + score(NaN, NaN, 0) + score(-0, 0, 0)
                + score(3.5, 3.5, 0) + score(1, 2, 0) + score(INPUT, 0);
            globalThis.count = calls;
        "#;
        for (input, calls) in [
            ("obj,3", 2),
            ("3,obj", 2),
            ("obj,obj", 0),
            ("true,1", 0),
            ("'3',3", 0),
            ("null,undefined", 0),
            ("3n,3", 0),
        ] {
            let bc = compile_source(&src.replace("INPUT", input), &CompileOptions::default()).unwrap();
            let mut interp = new_vm();
            interp.run_module(bc.clone()).unwrap();
            let mut vm = new_vm();
            install_runtime_jit(&mut vm, CompileConfig::default(), 4);
            vm.run_module(bc).unwrap();
            assert_eq!(vm.get_global("count"), Value::from_f64(f64::from(calls)), "{input}");
            assert_eq!(vm.get_global("result"), interp.get_global("result"), "{input}");
            assert_eq!(vm.fuel_spent(), interp.fuel_spent(), "{input}");
            let m = &vm.modules[0];
            assert!(m.func_metas.iter().enumerate().any(|(i, meta)| {
                m.jit_fns[i].is_some()
                    && m.view().string_to_rust(meta.name_str).as_deref() == Some("score")
            }), "{input}");
        }
    }

    #[test]
    fn megamorphic_overflow_reads_recheck_dictionary_entries() {
        let src = r#"
            function read(obj, k) { return (obj.tail + k) * 2 - 1; }
            const o = {};
            for (let i=0; i<300; ++i) o["p"+i] = i;
            o.tail = 99;
            let sum = 0, calls = 0;
            for (let i=0; i<16; ++i) sum += read(o, i);
            o.tail = 12.25;
            sum += read(o, 7);
            delete o.tail;
            o.other = 2000;
            Object.defineProperty(o, "tail", {get(){ ++calls; return 3; }, configurable:true});
            sum += read(o, 1);
            delete o.tail;
            o.tail = -3;
            for (let i=0; i<12; ++i) sum += read(o, i);
            globalThis.result = sum;
            globalThis.count = calls;
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut interp = new_vm();
        interp.run_module(bc.clone()).unwrap();
        let mut vm = new_vm();
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        vm.run_module(bc).unwrap();
        assert_eq!(vm.get_global("count"), Value::from_f64(1.0));
        assert_eq!(vm.get_global("result"), interp.get_global("result"));
        assert_eq!(vm.fuel_spent(), interp.fuel_spent());
        assert_x86_compiled(&vm, "read");
        assert!(vm.caches.mega_get.iter().any(|e| {
            e.kind_epoch & 0xff == ibex_vm::abi::PIC_OWN_OVERFLOW
                && vm.shapes.is_valid_id(e.shape_id)
                && vm.shapes.is_dict(e.shape_id)
        }));
    }

    #[test]
    fn copied_fields_preserve_object_identity_and_fall_back_for_other_tags() {
        let src = r#"
            function copy(dst, src, n) {
                dst.v = src.v;
                return n*2-1;
            }
            const src={v:null}, dst={v:null};
            let ok=0, reads=0, writes=0;
            function test(value) {
                src.v=value;
                if(copy(dst,src,ok)===ok*2-1 && Object.is(dst.v,value)) ok++;
            }
            for(let i=0;i<60;i++) test({i:i});
            for(const x of [3,-0,NaN,1.25,1n,false,null,undefined,"ok",[]]) test(x);
            const ref={};
            Object.defineProperty(src,"v",{get(){ reads++; return ref; }});
            Object.defineProperty(dst,"v",{set(x){ if(x===ref) writes++; }});
            copy(dst,src,0);
            globalThis.result=ok+100*reads+1000*writes;
        "#;
        let bc = compile_source(src, &CompileOptions::default()).unwrap();
        let mut vm = new_vm();
        install_runtime_jit(&mut vm, CompileConfig::default(), 4);
        vm.run_module(bc).unwrap();
        assert_eq!(vm.get_global("result"), Value::from_f64(1170.0));
        assert_x86_compiled(&vm, "copy");
    }

    #[test]
    fn adjacent_field_copy_keeps_identity_and_replays_frozen_writes() {
        let src = r#"
            "use strict";
            function transfer(dst, src, i) {
                const n = dst.tag + i;
                dst.v = src.v;
                return n * 2;
            }
            const dst = {v:0,tag:5}, src = {v:0,tag:5};
            let ok = 0, count = 0;
            for (let i=0;i<60;i++) {
                const v=i%2 ? {k:i} : -i;
                src.v=v;
                if (transfer(dst,src,i)===2*(5+i) && Object.is(dst.v,v)) ok++;
            }
            for (const v of [3.75, -0, NaN, 1n, true, "ok", null, undefined]) {
                src.v=v;
                transfer(dst,src,1);
                if (Object.is(dst.v,v)) ok++;
            }
            const ref = {};
            src.v=ref;
            transfer(src,src,3);
            if (src.v===ref) ok++;
            Object.freeze(dst);
            try { transfer(dst,src,2); } catch(e) { count++; }
            globalThis.result=ok;
            globalThis.count=count;
        "#;
        check_stepped(src, false, 1.0, 69.0, Some("transfer"), |_| {});
    }

    #[test]
    fn field_loop_preserves_prior_writes_when_a_setter_throws() {
        let src = r#"
            function rotate(n,p){
                while(n) {
                    if(n.x<p) {
                        if(n.y<p) { n.x=n.y; n.y=n.z; }
                        else { n.x=n.z; n.z=n.y; }
                    } else {
                        if(n.z<p) { n.z=n.x; n.x=n.y; }
                        else { n.z=n.y; n.y=n.x; }
                    }
                    n=n.next;
                }
            }
            const a={x:1,y:2,z:3,next:null};
            const b={x:3,y:2,z:1,next:a};
            for(let i=0;i<48;i++){
                a.x=1; a.y=i%2?7:2; a.z=3;
                b.x=6; b.y=2; b.z=i%2?1:7;
                rotate(b,5);
                if(a.x!==(i%2?3:2) || b.z!==(i%2?6:2)) throw 1;
            }
            let calls=0,sum=0;
            a.x=1;
            Object.defineProperty(a,"y",{get(){calls++;return 2;},set(v){calls++;throw v;}});
            try {rotate(a,5);} catch(e) {sum=a.x+e;}
            globalThis.result=sum;
            globalThis.count=calls;
        "#;
        let compiled = std::env::var_os("IBEX_JIT_NO_FIELD_LOOP").is_none().then_some("rotate");
        check_stepped(src, true, 3.0, 9.0, compiled, |_| {});
    }

    #[test]
    fn record_comparison_rechecks_an_own_global_before_publishing() {
        let src = r#"
            function Link(v,n){this.key=v; this.tail=n;}
            function same(a,b){return a===b;}
            function matches(a,b){
                if (!(a instanceof Link) || !(b instanceof Link)) return false;
                while(a!==null && b!==null){
                    if(!same(a.key,b.key)) return false;
                    a=a.tail;
                    b=b.tail;
                }
                published=b;
                return a===b;
            }
            globalThis.published=1;
            const end=new Link(7,null);
            const head=new Link(3,end);
            const other=new Link(3,null);
            let sum=0,calls=0;
            for(let i=0;i<36;i++){
                if(matches(head,head) && published===null) sum++;
                if(matches(other,head) || published!==end) throw 1;
            }
            Object.defineProperty(globalThis,"published",{set(v){++calls;sum+=v.key;},configurable:true});
            matches(other,head);
            const bad = new Proxy(other, {getPrototypeOf(){calls++; throw 2;}});
            try {matches(bad,head);} catch(e) {sum+=e;}
            Object.defineProperty(Link,Symbol.hasInstance,{value(){
                globalThis.trace=Error("marker").stack;
                calls++;
                if(calls===3) throw 3;
                return true;
            }});
            try {matches(other,head);} catch(e) {sum+=e;}
            globalThis.count=calls;
            globalThis.result=sum;
        "#;
        for extra in ["", "for(let i=0;i<32;i++) globalThis['pad'+i]=i;"] {
            let code = src.replace("globalThis.published", &format!("{extra}globalThis.published"));
            let compiled = std::env::var_os("IBEX_JIT_NO_RECORD_COMPARE").is_none().then_some("matches");
            check_stepped(&code, true, 3.0, 48.0, compiled, |_| {});
        }
    }

    fn check_constructor(src: &str, count: f64, result: f64, factory: Option<&str>, plan: fn(&Vm)) {
        let compiled = factory.filter(|_| std::env::var_os("IBEX_JIT_NO_NUMERIC_FACTORY").is_none());
        check_stepped(src, false, count, result, compiled, plan);
    }

    pub(in crate::arch) fn check_stepped(src: &str, is_script: bool, count: f64, result: f64, compiled: Option<&str>, plan: fn(&Vm)) {
        let bc = compile_source(src, &CompileOptions { is_script, ..CompileOptions::default() }).unwrap();
        for step in [1, 2, 7, 17, 31, 43, u64::MAX] {
            let run = |jit| {
                let mut vm = Vm::new(VmConfig {
                    lockdown: false, fuel_budget: step, ..VmConfig::default()
                }).unwrap();
                if jit {
                    install_runtime_jit(&mut vm, CompileConfig::default(), 4);
                }
                let mut outcome = vm.run_module_stepped(bc.clone()).unwrap();
                let mut stops = vec![];
                while matches!(outcome, RunOutcome::OutOfFuel) {
                    assert!(stops.len() < 500);
                    stops.push(vm.fuel_spent());
                    outcome = vm.resume_with_fuel(step).unwrap();
                }
                assert!(matches!(outcome, RunOutcome::Completed(_)));
                assert_eq!(vm.get_global("count"), Value::from_f64(count));
                assert_eq!(vm.get_global("result"), Value::from_f64(result));
                let m = &vm.modules[0];
                if jit {
                    plan(&vm);
                    if let Some(name) = compiled && step == u64::MAX {
                        assert_x86_compiled(&vm, name);
                    }
                } else {
                    assert!(m.funcs.iter().all(|f| f.pad0 == 0));
                }
                stops.push(vm.fuel_spent());
                let trace = vm.get_global("trace");
                (stops, vm.format_value(trace))
            };
            assert_eq!(run(true), run(false));
        }
    }

    #[test]
    fn arithmetic_factories_recheck_the_constructor_and_the_forwarded_method() {
        let src = r#"
            function Pair(){ this.set.apply(this, arguments); }
            function set(x,y){ this.x=x||0; this.y=y; }
            Pair.prototype.set=set;
            function difference(a,b) {
                if (!a || !b) throw "missing";
                return new Pair(a.x-b.x, a.y-b.y);
            }
            const a={x:1.75,y:0}, b={x:2,y:0.25};
            let sum=0, calls=0;
            for(let i=0;i<80;i++){
                const v=difference(a,b);
                sum+=v.x+v.y;
            }
            try { difference(a,null); } catch(e) { if(e==="missing") calls++; }
            set.apply=function(t,args){ calls++; t.x=args[1]+1; };
            sum+=difference(a,b).x;
            delete set.apply;
            Object.defineProperty(Pair.prototype,"x",{set(v){ ++calls; sum+=v; }});
            const afterSetter=difference(a,b);
            sum+=afterSetter.y;
            const key={valueOf(){ calls++; return 3.25; }};
            Pair=function Other(x,y){ calls++; this.y=x*y; };
            sum+=difference({x:key,y:2.25},b).y;
            globalThis.result=sum;
            globalThis.count=calls;
        "#;
        check_constructor(src, 5.0, -37.25, Some("difference"), |_| {});
    }

    #[test]
    fn direct_constructor_rechecks_transitions_and_charges_one_tick() {
        let src = r#"
            function Record(x,y) { this.x=x; this.y=y; }
            function make(a,b){ return new Record(a-1,b*2); }
            let mark={}, hits=0, sum=0;
            for (let i=0;i<96;i++) {
                let r=new Record(mark,i);
                if (r.x!==mark || r.y!==i) throw 1;
                const pair=make(i, i);
                if (pair.x!==i-1 || pair.y!==i*2) throw 5;
                sum+=r.y;
            }
            if (1/new Record(mark,-0).y!==-Infinity) throw 2;
            if (new Record(7).y!==undefined || new Record(8,9,10).y!==9) throw 3;
            Object.defineProperty(Record.prototype,'y',{set(v){hits++; sum+=this.x+v;}});
            make(8,4);
            Record.prototype={};
            if (new Record(31,32).y!==32) throw 4;
            Object.defineProperty(Record.prototype,'x',{set(v){hits++; throw v;}});
            try { make(18,9); } catch(e) { sum+=e; }
            globalThis.result=sum;
            globalThis.count=hits;
        "#;
        check_constructor(src, 2.0, 4592.0, Some("make"), |vm| {
            if std::env::var_os("IBEX_JIT_NO_INIT_DIRECT").is_none() {
                assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 3));
            }
        });
    }

    #[test]
    fn numeric_initializer_checks_every_input_before_publication() {
        let src = r#"
            function Point(){this.set.apply(this, arguments);}
            function set(x,y,z){this.x=x||0; this.y=y||0; this.z=z||0;}
            Point.prototype.set=set;
            let sum=0, calls=0;
            for(let i=0;i<80;i++){
                let p=new Point(1.25,2.5,-1.25);
                sum+=p.x+p.y+p.z;
            }
            const edge=new Point(-268435456,268435455,268435456), a=new Point(-0,NaN,-Infinity);
            if(edge.x!==-268435456 || edge.y!==268435455 || edge.z!==268435456) throw 4;
            if(1/a.x!==Infinity || 1/a.y!==Infinity || a.z!==-Infinity) throw 1;
            const key={}, b=new Point(1.125,2.25,key);
            if(b.x!==1.125 || b.y!==2.25 || b.z!==key) throw 2;
            Object.defineProperty(Point.prototype,"z",{configurable:true,set(v){this.seen=v;}});
            const p=new Point(2,4,6); delete Point.prototype.z;
            if(p.x!==2 || p.y!==4 || p.seen!==6) throw 3;
            set.apply=function(t,args){++calls; t.x=args[1];};
            sum+=new Point(11,12,13).x;
            delete set.apply;
            Object.defineProperty(set,"apply",{get(){calls++;return Function.prototype.apply;}});
            sum+=new Point(1,2,3).z;
            Point.prototype.set=function(x,y,z){calls++; this.y=x+z;};
            sum+=new Point(1,2,3).y;
            globalThis.result=sum; globalThis.count=calls;
        "#;
        check_constructor(src, 3.0, 219.0, None, |vm| {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 2 && f.pad1 == 7));
        });
    }

    #[test]
    fn constructor_forwarding_rechecks_shared_cache_entries() {
        let src = r#"
            function make() {
                function Box(){ this.init.apply(this, arguments); }
                Box.prototype.init=function(x){this.x=x;};
                return Box;
            }
            const types=[make(),make(),make(),make(),make(),make()];
            let sum=0,calls=0;
            for(let i=0;i<60;i++){
                const C=types[i%types.length];
                sum+=new C(2).x;
            }
            const Last=types[5];
            const init=Last.prototype.init;
            Last.prototype.init=function(x){calls++;this.x=x+10;};
            sum+=new Last(7).x;
            Last.prototype.init=init;
            init.apply=function(obj,args){calls++;obj.x=args[0]+20;};
            sum+=new Last(8).x;
            delete init.apply;
            Object.defineProperty(Last.prototype,"init",{get(){calls++;return init;}});
            sum+=new Last(9).x;
            globalThis.result=sum;
            globalThis.count=calls;
        "#;
        check_constructor(src, 3.0, 174.0, None, |_| {});
    }

    #[test]
    fn constructor_forwarding_keeps_the_caller_and_returns_the_receiver() {
        let src = r#"
            function Box() { this.init.apply(this, arguments); }
            function init(x) {
                this.value=arguments.length ? x+arguments[1] : 3;
                if (x===99) {
                    globalThis.trace=Error("inside").stack;
                    throw 4;
                }
                return {value:1000};
            }
            Box.prototype.init=init;
            let sum=0, calls=0;
            for (let i=0;i<36;i++) {
                sum+=new Box().value+new Box(1.25,2.75).value;
            }
            try { new Box(99,0); } catch(e) { sum+=e; calls++; }
            init.apply=function(obj,args){ calls++; obj.value=args[1]; };
            sum+=new Box(1,10).value;
            delete init.apply;
            Box.prototype.init=function(){ calls++; this.value=17; };
            sum+=new Box().value;
            Object.defineProperty(Box.prototype,"init",{get(){ calls++; return init; }});
            sum+=new Box().value;
            globalThis.result=sum;
            globalThis.count=calls;
        "#;
        check_constructor(src, 4.0, 286.0, None, |_| {});
    }

    #[test]
    fn constructor_forwarding_rechecks_apply_and_both_prototypes() {
        let src = r#"
            function Box() { this.init.apply(this, arguments); }
            function init(x,y) { this.x=x?x:0; this.y=y; }
            Box.prototype.init=init;
            let hits=0, sum=0;
            for (let i=0;i<96;i++) {
                const b=new Box(i+0.5,i);
                sum+=b.x+b.y;
            }
            if (1/new Box(-0,3).x!==Infinity || new Box(NaN,1).x!==0) throw 1;
            const key={};
            if (new Box(key,3).x!==key || new Box("ok",2).x!=="ok") throw 2;
            init.apply=function(obj,args){ hits++; obj.x=args[1]; };
            sum+=new Box(2,17).x;
            delete init.apply;
            Object.defineProperty(Box.prototype,"x",{set(v){ hits++; sum+=v; }});
            new Box(11,2);
            Object.defineProperty(Box.prototype,"init",{get(){hits++; return init;}});
            new Box(13,2);
            Box.prototype={init(){throw 23;}};
            try { new Box(7,8); } catch(e) { sum+=e; hits++; }
            globalThis.result=sum;
            globalThis.count=hits;
        "#;
        check_constructor(src, 5.0, 9232.0, None, |vm| {
            assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 2 && f.pad1 == 1));
            if std::env::var_os("IBEX_JIT_NO_INIT_FORWARD").is_none() {
                assert!(vm.modules[0].funcs.iter().any(|f| f.pad0 == 1));
            }
        });
    }
}
