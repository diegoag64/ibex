#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
pub(crate) mod paired;
#[cfg(feature = "jit")]
mod slice;
#[cfg(feature = "jit")]
mod regexp;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
mod branch;
#[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
mod indexed;
#[cfg(test)]
thread_local! {
    pub(super) static EMITTED_CHILD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
use super::Section;
use super::x86_64::{
    F_SCR0, OFF_FM_PTR, OFF_TA_CACHE_0, OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0, SCR1, SCR2, SCR3, X64Emitter,
};
use crate::abi::*;
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm};
use crate::hir::ValId;
use crate::lir::Loc;
use ibex_vm::jit_rt::JitHelperId;

/// DataView inline operation width/direction (big-endian default when `littleEndian` omitted).
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(super) enum DvOp {
    GetU8,
    GetU16Be,
    GetF64Be,
    SetU8,
    SetU16Be,
}

impl DvOp {
    #[inline]
    fn byte_width(self) -> i32 {
        match self {
            Self::GetU8 | Self::SetU8 => 1,
            Self::GetU16Be | Self::SetU16Be => 2,
            Self::GetF64Be => 8,
        }
    }
    #[inline]
    fn is_store(self) -> bool {
        matches!(self, Self::SetU8 | Self::SetU16Be)
    }
}

/// Check the view, backing buffer and EPT entry. SCR2 is an untagged
/// object. On success SCR0 points at the view bytes, [RBP-96] holds
/// the checked length. No pointer may outlive the next safepoint.
pub(super) fn view_data(a: &mut X64Asm<'_>, dlbl: super::Label) {
    a.mov_rm32(SCR0, R_VM, VM_OFF_DATAVIEW_SHAPE_ID as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, dlbl);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    a.mov32_rr(SCR3, SCR1);
    a.and32_ri(SCR3, 0xFF);
    a.cmp32_ri(SCR3, CELL_OBJECT as i32);
    a.jcc(Cc::Ne, dlbl);
    a.shr32_imm(SCR1, 16);
    a.cmp32_ri(SCR1, 3);
    a.jcc(Cc::B, dlbl);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ne, dlbl);
    a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
    a.mov32_rr(SCR1, SCR0);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_OBJECT as i32);
    a.jcc(Cc::Ne, dlbl);
    a.and32_ri(SCR0, !7u32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
    a.and32_ri(SCR1, 0xFF);
    a.cmp32_ri(SCR1, CELL_ARRAY_BUFFER as i32);
    a.jcc(Cc::Ne, dlbl);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, (OBJ_OFF_SLOTS + 4) as i32);
    a.mov32_rr(SCR3, SCR1);
    a.and32_ri(SCR3, SV_TAG_MASK);
    a.cmp32_ri(SCR3, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, dlbl);
    a.sar32_imm(SCR1, 3);
    a.test32_rr(SCR1, SCR1);
    a.jcc(Cc::L, dlbl);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 16, SCR1);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, (OBJ_OFF_SLOTS + 8) as i32);
    a.mov32_rr(SCR1, SCR3);
    a.and32_ri(SCR1, SV_TAG_MASK);
    a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
    a.jcc(Cc::Ne, dlbl);
    a.sar32_imm(SCR3, 3);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::L, dlbl);
    a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 24, SCR3);
    a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.add_rr(SCR1, SCR3);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, 4);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::A, dlbl);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR0, 1, AB_OFF_EPT as i32);
    a.test32_ri(SCR3, ibex_heap::ept_core::EPT_ARENA_BIT);
    a.jcc(Cc::Ne, dlbl);
    a.mov32_rr(SCR1, SCR3);
    a.and32_ri(SCR1, ibex_heap::ept_core::EPT_INDEX_MASK);
    a.mov_rm32(SCR0, R_VM, VM_OFF_EPT_LEN as i32);
    a.cmp32_rr(SCR1, SCR0);
    a.jcc(Cc::Ae, dlbl);
    a.shl32_imm(SCR1, 4);
    a.mov_rm64(SCR0, R_VM, VM_OFF_EPT_ENTRIES as i32);
    a.add_rr(SCR0, SCR1);
    a.shr32_imm(SCR3, ibex_heap::ept_core::EPT_GEN_SHIFT as u8);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, dlbl);
    a.shl32_imm(SCR3, 16);
    a.or32_ri(SCR3, ibex_heap::ept_core::EPT_KIND_BUFFER);
    a.mov_rm32(SCR1, SCR0, 12);
    a.and32_ri(SCR1, 0x00FF_00FF);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, dlbl);
    a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 24);
    a.add_rr(SCR1, SCR3);
    a.mov_rm32(SCR3, SCR0, 8);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::A, dlbl);
    a.mov_rm64(SCR0, SCR0, 0);
    a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 16);
    a.add_rr(SCR0, SCR1);
}
impl<'a> X64Emitter<'a> {
    pub(super) fn emit_load_obj_overflow_slot(
        &mut self,
        dst: ValId, obj: ValId, ov_slot: u16, deopt: u32,
    ) {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let publish = self.parent_read(dst);
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, obj);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR0, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, dlbl);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
            a.cmp32_ri(SCR1, (ov_slot as i32) + 1);
            a.jcc(Cc::B, dlbl);
            let offset = SVA_OFF_DATA as i32 + 4 * i32::from(ov_slot);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, offset);
        }
        if self.prefer_record_inputs() {
            self.unpack_field(dst);
            return self.store_gp(dst, SCR0);
        }
        let lbl_unpacked = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            let lbl_not_smi = a.buf.new_label();
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, lbl_not_smi);
            a.sar32_imm(SCR0, 3);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_unpacked);
            a.buf.bind(lbl_not_smi);
        }
        self.emit_unpack_sv_scr0();
        self.buf.bind(lbl_unpacked);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(publish) = publish { publish(self); }
        self.store_gp(dst, SCR0);
    }

    // SCR2 holds the guarded receiver on entry and the live overflow
    // storage on success. Never allocate or write before these checks.
    pub(super) fn writable_overflow(a: &mut X64Asm<'_>, slot: u16, miss: super::Label) {
        a.mov32_rr(SCR2, SCR2);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.test32_ri(SCR1, C_FLAG_FROZEN);
        a.jcc(Cc::Ne, miss);
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_OVERFLOW as i32);
        a.test32_rr(SCR2, SCR2);
        a.jcc(Cc::E, miss);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, SVA_OFF_LEN as i32);
        a.cmp32_ri(SCR1, i32::from(slot) + 1);
        a.jcc(Cc::B, miss);
    }

    // @ref LLP 0032.003#2.2 — immediate values need neither a packing
    // helper nor a generational barrier. Keep the receiver checks in both cases.
    pub(super) fn emit_store_obj_overflow_slot(
        &mut self,
        obj: ValId,
        ov_slot: u16,
        val: ValId,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR2, obj);
        let offset = (SVA_OFF_DATA + ov_slot as usize * 4) as i32;
        let direct = self.pack_overflow_immediate(val);
        if !direct {
            self.load_gp(SCR0, val);
        }
        Self::writable_overflow(&mut X64Asm::new(&mut self.buf), ov_slot, dlbl);
        if direct {
            X64Asm::new(&mut self.buf).mov_mr32_sib(R_CAGE, SCR2, 1, offset, SCR0);
            return;
        }
        let lbl_wb = self.buf.new_label();
        let lbl_wb_done = self.buf.new_label();
        self.emit_pack_sv_scr0();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, dlbl);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, offset, SCR0);
            // Skip write barrier completely for non-pointer SmallValues (SMI / immediate / symbol)!
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::E, lbl_wb_done);
            a.cmp32_ri(SCR1, SV_TAG_IMMEDIATE as i32);
            a.jcc(Cc::E, lbl_wb_done);
            a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
            a.jcc(Cc::E, lbl_wb_done);
            // Generational write barrier on `ov_off` (`SCR2`)!
            a.mov32_rr(SCR1, SCR2);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
            a.sub32_rr(SCR1, SCR3);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::B, lbl_wb_done);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, !7u32);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
            a.sub32_rr(SCR1, SCR3);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ae, lbl_wb_done);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.test32_ri(SCR1, 1u32 << 14); // FLAG_REMEMBERED
            a.jcc(Cc::Ne, lbl_wb_done);
            a.jmp(lbl_wb);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_wb);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov32_rr(Gpr::Rsi, SCR2);
        }
        self.emit_call_helper(JitHelperId::SlowWriteBarrier);
        self.emit_restore_alloc_caller_gprs();
        X64Asm::new(&mut self.buf).jmp(lbl_wb_done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_wb_done);
    }

    /// Ultra-fast inline `DataView` load/store (`getUint8`, `getUint16` BE, `getFloat64` BE,
    /// `setUint8`, `setUint16` BE)!
    /// Reuses the per-frame 4-entry `OFF_TA_CACHE_0` cache (`key = dv_off`, `kind = 99`,
    /// `len = vlen`, `data_ptr = ab_dp + voff`) with zero GC, zero C FFI, and zero boxing!
    pub(super) fn emit_dataview_op(
        &mut self,
        op: DvOp,
        dst: Option<ValId>,
        dv: ValId,
        idx: ValId,
        val: Option<ValId>,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let lbl_miss = self.buf.new_label();
        let lbl_do_op = self.buf.new_label();
        let width = op.byte_width();
        if let Some(vv) = val {
            self.load_gp(SCR0, vv);
            X64Asm::new(&mut self.buf).mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        }
        self.load_gp(SCR0, dv);
        self.load_gp(SCR3, idx);
        {
            let mut a = X64Asm::new(&mut self.buf);
            // 1. Check `dv` is `PTAG_OBJECT`
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.mov32_rr(SCR2, SCR0); // dv_off
            a.mov32_rr(SCR3, SCR3); // zero-extend u32 idx
            // 2. Probe 4-entry per-frame cache (`tag = dv_off`, `kind == 99`)
            a.mov32_rr(SCR1, SCR2);
            a.shr32_imm(SCR1, 5);
            a.and32_ri(SCR1, 3);
            a.lea_sib(SCR1, SCR1, SCR1, 2, 0);
            a.shl32_imm(SCR1, 3);
            a.lea_sib(Gpr::Rdi, Gpr::Rbp, SCR1, 1, OFF_TA_CACHE_0 - 72);
            a.mov_rm32(SCR0, Gpr::Rdi, 0);
            a.cmp32_rr(SCR0, SCR2);
            a.jcc(Cc::Ne, lbl_miss);
            a.mov_rm32(SCR0, Gpr::Rdi, 4);
            a.cmp32_ri(SCR0, 99);
            a.jcc(Cc::Ne, lbl_miss);
            // Bounds check: `idx + width <= vlen` (via 64-bit `lea SCR1, [SCR3 + width]` so no u32 wrap!)
            a.mov_rm32(SCR0, Gpr::Rdi, 8); // vlen (zero-extended to 64-bit)
            if width == 1 {
                a.cmp32_rr(SCR3, SCR0);
                a.jcc(Cc::Ae, dlbl);
            } else {
                a.lea(SCR1, SCR3, width);
                a.cmp_rr(SCR1, SCR0);
                a.jcc(Cc::A, dlbl);
            }
            a.mov_rm64(SCR2, Gpr::Rdi, 16); // ab_dp + voff
            a.buf.bind(lbl_do_op);
            match op {
                DvOp::GetU8 => {
                    a.movzx_rm8_sib(SCR0, SCR2, SCR3, 1, 0);
                }
                DvOp::GetU16Be => {
                    a.movzx_rm16_sib(SCR0, SCR2, SCR3, 1, 0);
                    a.rol16_8(SCR0);
                }
                DvOp::GetF64Be => {
                    a.mov_rm64_sib(SCR0, SCR2, SCR3, 1, 0);
                    a.bswap64(SCR0);
                    a.movq_xmm_gpr(F_SCR0, SCR0);
                }
                DvOp::SetU8 => {
                    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
                    a.buf.emit_bytes(&[0x88, 0x04, 0x32]); // mov [rdx + rsi], al
                }
                DvOp::SetU16Be => {
                    a.mov_rm32(SCR0, Gpr::Rbp, OFF_TMP_OUT);
                    a.rol16_8(SCR0);
                    a.mov_mr16_sib(SCR2, SCR3, 1, 0, SCR0);
                }
            }
        }
        // Cold verify + populate cache in `farcode` (runs ONCE per frame / GC!)
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_miss);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
            view_data(&mut a, dlbl);
            a.mov_mr32(Gpr::Rdi, 0, SCR2);
            a.mov_ri32(SCR1, 99);
            a.mov_mr32(Gpr::Rdi, 4, SCR1);
            a.mov_rm32(SCR1, Gpr::Rbp, OFF_TMP_OUT - 24); // vlen (zero-extended)
            a.mov_mr32(Gpr::Rdi, 8, SCR1);
            a.mov_mr64(Gpr::Rdi, 16, SCR0);
            a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8); // idx (zero-extended)
            if width == 1 {
                a.cmp32_rr(SCR3, SCR1);
                a.jcc(Cc::Ae, dlbl);
            } else {
                a.lea(SCR2, SCR3, width);
                a.cmp_rr(SCR2, SCR1);
                a.jcc(Cc::A, dlbl);
            }
            a.mov_rr(SCR2, SCR0);
            a.jmp(lbl_do_op);
        }
        self.buf.set_section(Section::Hot);
        if let Some(d) = dst {
            if matches!(op, DvOp::GetF64Be) {
                self.store_fp(d, F_SCR0);
            } else {
                self.store_gp(d, SCR0);
            }
        }
        let _ = op.is_store();
    }
}

impl<'a> X64Emitter<'a> {
    pub(super) fn emit_concat_length(&mut self, dst: ValId, x: ValId, y: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, x);
        self.load_gp(SCR1, y);
        let mut a = X64Asm::new(&mut self.buf);
        for (val, input) in [(SCR0, x), (SCR1, y)] {
            if self.hir.val_ty(input) != crate::hir::ValueType::TAGGED_STRING
                || !matches!(
                    self.hir.inst(input).op,
                    crate::hir::HirOp::LoadArrayRef { .. }
                )
            {
                a.mov_ri64(SCR2, VAL_PTAG_MASK);
                a.and_rr(SCR2, val);
                a.mov_ri64(SCR3, VAL_PTAG_STRING);
                a.cmp_rr(SCR2, SCR3);
                a.jcc(Cc::Ne, miss);
            }
            a.mov32_rr(val, val);
            // String headers count UTF-16 units for both encodings and slices.
            a.mov_rm32_sib(val, R_CAGE, val, 1, 4);
        }
        a.add_rr(SCR0, SCR1);
        // Match string_concat_values, including its limit for two-byte storage.
        a.mov_ri32(SCR1, i32::MAX / 2);
        a.cmp_rr(SCR0, SCR1);
        a.jcc(Cc::A, miss);
        a.cvtsi2sd_r32(F_SCR0, SCR0);
        a.movq_gpr_xmm(SCR0, F_SCR0);
        self.store_gp(dst, SCR0);
    }

    // @ref LLP 0032.001#2.1 — one code unit or a nonmatching sentinel
    // Strict equality with a one-unit literal never coerces non-strings.
    // Retry a one-unit external or sliced string at the literal load.
    pub(super) fn emit_single_unit(&mut self, dst: ValId, val: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        let done = self.buf.new_label();
        let wide = self.buf.new_label();
        self.load_gp(SCR2, val);
        let mut a = X64Asm::new(&mut self.buf);
        a.mov_ri32(SCR0, -1);
        a.mov_ri64(SCR1, VAL_PTAG_MASK);
        a.and_rr(SCR1, SCR2);
        a.mov_ri64(SCR3, VAL_PTAG_STRING);
        a.cmp_rr(SCR1, SCR3);
        a.jcc(Cc::Ne, done);
        a.mov32_rr(SCR2, SCR2);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
        a.cmp32_ri(SCR1, 1);
        a.jcc(Cc::Ne, done);
        a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
        a.and32_ri(SCR1, 0xff | C_FLAG_TWO_BYTE);
        a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
        a.jcc(Cc::Ne, wide);
        a.movzx_rm8_sib(SCR0, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
        a.jmp(done);
        a.buf.bind(wide);
        a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32 | C_FLAG_TWO_BYTE as i32);
        a.jcc(Cc::Ne, miss);
        a.movzx_rm16_sib(SCR0, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
        a.buf.bind(done);
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_inline_str_char_code(&mut self, dst: ValId, str_val: ValId, idx: ValId) {
        self.load_gp(SCR0, str_val);
        self.load_gp(SCR1, idx);
        let lbl_non_inline = self.buf.new_label();
        let lbl_ext = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0);
            a.mov32_rr(SCR1, SCR1);
            a.movzx_rm8_sib(SCR3, R_CAGE, SCR2, 1, 0);
            a.cmp32_ri(SCR3, CELL_STRING_INLINE as i32);
            a.jcc(Cc::Ne, lbl_non_inline);
            let lbl_load_inline = a.buf.new_label();
            a.buf.bind(lbl_load_inline);
            a.add_rr(SCR2, SCR1);
            a.movzx_rm8_sib(SCR0, R_CAGE, SCR2, 1, STR_INLINE_OFF_DATA as i32);
            a.jmp(lbl_done);

            a.buf.bind(lbl_non_inline);
            a.cmp32_ri(SCR3, CELL_STRING_SLICE as i32);
            a.jcc(Cc::Ne, lbl_ext);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, STR_SLICE_OFF_BYTE_OFF as i32);
            a.add32_rr(SCR1, SCR0);
            a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, STR_SLICE_OFF_PARENT as i32);
            a.movzx_rm8_sib(SCR3, R_CAGE, SCR2, 1, 0);
            a.cmp32_ri(SCR3, CELL_STRING_INLINE as i32);
            a.jcc(Cc::E, lbl_load_inline);

            a.buf.bind(lbl_ext);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, STR_EXT_OFF_EPT as i32);
            a.mov32_rr(SCR3, SCR0);
            a.and32_ri(SCR0, ibex_heap::ept_core::EPT_INDEX_MASK);
            a.shl32_imm(SCR0, 4);
            a.test32_ri(SCR3, ibex_heap::ept_core::EPT_ARENA_BIT);
            let lbl_arena = a.buf.new_label();
            a.jcc(Cc::Ne, lbl_arena);
            a.mov_rm64(SCR2, R_VM, VM_OFF_EPT_ENTRIES as i32);
            let lbl_load_ptr = a.buf.new_label();
            a.jmp(lbl_load_ptr);
            a.buf.bind(lbl_arena);
            a.mov_rm64(SCR2, R_VM, VM_OFF_ARENA_EPT_ENTRIES as i32);
            a.buf.bind(lbl_load_ptr);
            a.mov_rm64_sib(SCR2, SCR2, SCR0, 1, 0);
            a.movzx_rm8_sib(SCR0, SCR2, SCR1, 1, 0);

            a.buf.bind(lbl_done);
        }
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_load_cell(&mut self, dst: ValId, cell: ValId) {
        // Ultra-compact `LoadCell` (`~20B` hot!): direct 2-load path when `cell` is `RematUpval(uv_idx)`
        // + 5-byte `call_rel(unpack_sv_stub)` (which already checks `SV_TAG_SMI` first!).
        if let Loc::RematUpval(uv_idx) = self.lir.val_loc[cell.0 as usize] {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                (CL_OFF_UPVALS + (uv_idx as usize) * 4) as i32,
            );
            a.and32_ri(SCR0, !7u32);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
        } else {
            self.load_gp(SCR0, cell);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR0, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, UPVAL_OFF_VALUE as i32);
        }
        self.emit_unpack_sv_scr0();
        self.store_gp(dst, SCR0);
    }

    /// Shared per-function `StoreCell` subroutine (`Section::Hot`).
    /// Inputs: `SCR2 = cell_off (u32)`, `SCR0 = tagged val`.
    pub(super) fn emit_fuel_check(&mut self, target_pc: u32, deopt: u32) {
        let lbl_refill = self.buf.new_label();
        let lbl_cont = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR0, R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
            a.cmp32_ri(SCR0, 1);
            a.jcc(Cc::Be, lbl_refill);
            a.dec_m32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_refill);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(SCR0, SCR0);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, SCR0);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
            a.add_ri32(SCR0, target_pc as i32);
            a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
        }
        self.emit_save_alloc_caller_gprs();
        X64Asm::new(&mut self.buf).mov_rr(Gpr::Rdi, R_VM);
        self.emit_call_helper(JitHelperId::SlowBudget);
        self.emit_restore_alloc_caller_gprs();
        let d_map = self.hir.deopts[deopt as usize].reg_map.clone();
        let lbl_paused = self.alloc_local_budget_stub(target_pc, d_map);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::E, lbl_paused);
            a.mov_mr32(R_VM, VM_OFF_FUEL_BUDGET_LEFT as i32, Gpr::Rax);
            a.jmp(lbl_cont);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_cont);
    }
}

impl<'a> X64Emitter<'a> {
    /// Read closure upvalue `uv_idx` from a guarded receiver's prototype method (`recv->proto->slot`).
    /// Fully GC-safe (reads live `recv->proto`, checks `CELL_OBJECT`, reads inline/overflow slot,
    /// checks `CELL_CLOSURE` & `fn_id == callee_fn_id` & `uv_idx < nuv`, unpacks `SmallValue`).
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_load_proto_method_upval(
        &mut self,
        dst: ValId,
        recv: ValId,
        callee_fn_id: u32,
        holder_slot: u16,
        holder_is_overflow: bool,
        uv_idx: u8,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, recv);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR0, SCR0);
            // Read `proto_off = recv->proto` (`OBJ_OFF_PROTO`)
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, dlbl);
            // Verify `proto` is `CELL_OBJECT`
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.mov32_rr(SCR2, SCR1);
            a.and32_ri(SCR2, 0xFF);
            a.cmp32_ri(SCR2, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, dlbl);
            if holder_is_overflow {
                a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_OVERFLOW as i32);
                a.test32_rr(SCR0, SCR0);
                a.jcc(Cc::E, dlbl);
                a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, SVA_OFF_LEN as i32);
                a.cmp32_ri(SCR1, (holder_slot as i32) + 1);
                a.jcc(Cc::B, dlbl);
                a.mov_rm32_sib(
                    SCR0,
                    R_CAGE,
                    SCR0,
                    1,
                    (SVA_OFF_DATA + (holder_slot as usize) * 4) as i32,
                );
            } else {
                a.shr32_imm(SCR1, 16); // inline_cap
                a.cmp32_ri(SCR1, (holder_slot as i32) + 1);
                a.jcc(Cc::B, dlbl);
                a.mov_rm32_sib(
                    SCR0,
                    R_CAGE,
                    SCR0,
                    1,
                    (OBJ_OFF_SLOTS + (holder_slot as usize) * 4) as i32,
                );
            }
            // Verify slot holds `SV_TAG_OBJECT` pointing to `CELL_CLOSURE` with `fn_id == callee_fn_id` and `uv_idx < nuv`!
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_OBJECT as i32);
            a.jcc(Cc::Ne, dlbl);
            a.and32_ri(SCR0, !7u32); // cl_off
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.mov32_rr(SCR2, SCR1);
            a.and32_ri(SCR2, 0xFF);
            a.cmp32_ri(SCR2, CELL_CLOSURE as i32);
            a.jcc(Cc::Ne, dlbl);
            a.shr32_imm(SCR1, 16); // nuv
            a.cmp32_ri(SCR1, (uv_idx as i32) + 1);
            a.jcc(Cc::B, dlbl);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR0, 1, 4); // cl->fn_id
            a.cmp32_ri(SCR1, callee_fn_id as i32);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                (CL_OFF_UPVALS + (uv_idx as usize) * 4) as i32,
            );
        }
        self.emit_unpack_sv_scr0();
        self.store_gp(dst, SCR0);
    }
}

impl<'a> X64Emitter<'a> {
    pub(super) fn emit_remat_upval(&mut self, dst: Gpr, uv_idx: u8) {
        let prev_sec = self.buf.active;
        if prev_sec == Section::Far {
            if dst == SCR0 {
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
                    a.mov_rm32_sib(
                        SCR0,
                        R_CAGE,
                        SCR0,
                        1,
                        (CL_OFF_UPVALS + (uv_idx as usize) * 4) as i32,
                    );
                }
                self.emit_unpack_sv_scr0();
            } else {
                let save_tmp = dst == SCR1;
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.push(SCR0);
                    if !save_tmp {
                        a.push(SCR1);
                    }
                    a.mov_rm32(SCR0, R_FP, FP_OFF_CLOSURE as i32);
                    a.mov_rm32_sib(
                        SCR0,
                        R_CAGE,
                        SCR0,
                        1,
                        (CL_OFF_UPVALS + (uv_idx as usize) * 4) as i32,
                    );
                }
                self.emit_unpack_sv_scr0();
                {
                    let mut a = X64Asm::new(&mut self.buf);
                    a.mov_rr(dst, SCR0);
                    if !save_tmp {
                        a.pop(SCR1);
                    }
                    a.pop(SCR0);
                }
            }
            return;
        }
        let lbl_not_cell = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(dst, R_FP, FP_OFF_CLOSURE as i32);
            a.mov_rm32_sib(
                dst,
                R_CAGE,
                dst,
                1,
                (CL_OFF_UPVALS + (uv_idx as usize) * 4) as i32,
            );
            let tmp = if dst == SCR1 { Gpr::Rdi } else { SCR1 };
            a.mov32_rr(tmp, dst);
            a.and32_ri(tmp, SV_TAG_MASK);
            a.cmp32_ri(tmp, SV_TAG_CELL as i32);
            a.jcc(Cc::Ne, lbl_not_cell);
            a.and32_ri(dst, !7u32);
            a.mov_ri64(tmp, VAL_PTAG_CELL);
            a.or_rr(dst, tmp);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_not_cell);
        if dst == SCR0 {
            self.emit_unpack_sv_scr0();
        } else {
            let save_tmp = dst == SCR1;
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.push(SCR0);
                if !save_tmp {
                    a.push(SCR1);
                }
                a.mov32_rr(SCR0, dst);
            }
            self.emit_unpack_sv_scr0();
            {
                let mut a = X64Asm::new(&mut self.buf);
                a.mov_rr(dst, SCR0);
                if !save_tmp {
                    a.pop(SCR1);
                }
                a.pop(SCR0);
            }
        }
        X64Asm::new(&mut self.buf).jmp(lbl_done);
        self.buf.set_section(prev_sec);
        self.buf.bind(lbl_done);
    }
}

impl<'a> X64Emitter<'a> {
    /// Use a guarded prototype slot or the shape and epoch checks of
    /// `ibex_rt_instanceof_fast`. Both share the full chain walk.
    /// @ref LLP 0032.002#2.4 — on a miss, let the interpreter own
    /// the entire operation, including hook effects and exception frames.
    pub(super) fn emit_tagged_instanceof(
        &mut self,
        dst: ValId,
        lhs: ValId,
        rhs: ValId,
        deopt: u32,
        checked_rhs: Option<super::Label>,
    ) {
        let lbl_slow = checked_rhs.unwrap_or_else(|| {
            self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        });
        let lbl_false = self.buf.new_label();
        let lbl_true = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        self.load_gp(SCR0, lhs);
        self.load_gp(SCR2, rhs);
        {
            let mut a = X64Asm::new(&mut self.buf);
            // 1. Check `rhs` is `PTAG_OBJECT` & (`CELL_CLOSURE` or non-bound `CELL_NATIVE_FN`)
            if checked_rhs.is_none() {
                a.mov_rr(SCR1, SCR2);
                a.mov_ri64(SCR3, VAL_PTAG_MASK);
                a.and_rr(SCR1, SCR3);
                a.mov_ri64(SCR3, VAL_PTAG_OBJECT);
                a.cmp_rr(SCR1, SCR3);
                a.jcc(Cc::Ne, lbl_slow);
            }
            a.mov32_rr(SCR2, SCR2); // ro_off
            let lbl_have_psv = a.buf.new_label();
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            let miss = super::x86_64_baseline::access::pairs::InstanceSite::emit(
                &self.lir.instances, &mut a, dst, lbl_false, lbl_have_psv,
            );
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if let Some(label) = miss {
                paired::emit(&mut a, self.hir, self.lir, &self.bb_labels, dst);
                debug_assert_eq!(a.buf.active, Section::Hot);
                a.buf.set_section(Section::Far);
                a.buf.bind(label);
            }
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.and32_ri(SCR1, 0xFF);
            let lbl_chk_proto = a.buf.new_label();
            a.cmp32_ri(SCR1, CELL_CLOSURE as i32);
            a.jcc(Cc::E, lbl_chk_proto);
            a.cmp32_ri(SCR1, CELL_NATIVE_FN as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4); // nbid
            a.cmp32_ri(SCR1, 160); // BoundCallback
            a.jcc(Cc::E, lbl_slow);
            a.buf.bind(lbl_chk_proto);
            // Check `rproto != 0` and `rprops != 0` (save `rproto` in `[rbp + OFF_TMP_OUT]` for cache check!)
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 8);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT, SCR1); // save rproto
            a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, 16); // rprops
            a.test32_rr(SCR2, SCR2);
            a.jcc(Cc::E, lbl_slow);
            // Check `po` is `CELL_OBJECT` with `psh != 0`
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0); // pmeta
            a.mov32_rr(SCR3, SCR1);
            a.and32_ri(SCR3, 0xFF);
            a.cmp32_ri(SCR3, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, 4); // psh
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::E, lbl_slow);
            // Probe `e = &vm->instanceof_cache[(psh * 2654435761u) & C_INSTANCEOF_CACHE_MASK]` (sizeof = 16)
            a.mov_rm64(Gpr::Rdi, R_VM, VM_OFF_INSTANCEOF_CACHE as i32);
            a.imul32_rri(SCR1, SCR3, 2654435761u32);
            a.and32_ri(SCR1, C_INSTANCEOF_CACHE_MASK);
            a.shl32_imm(SCR1, 4);
            a.add_rr(Gpr::Rdi, SCR1); // Gpr::Rdi = e
            a.mov_rm32(SCR1, Gpr::Rdi, IOE_OFF_RHS_PROPS_SHAPE as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32(SCR1, Gpr::Rdi, IOE_OFF_PROTO_EPOCH as i32);
            a.mov_rm32(SCR3, R_VM, VM_OFF_PROTO_EPOCH as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32(SCR1, Gpr::Rdi, IOE_OFF_RHS_PROTO as i32);
            a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, lbl_slow);
            a.movzx_rm16(SCR3, Gpr::Rdi, IOE_OFF_PROTO_SLOT as i32); // proto_slot
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.shr32_imm(SCR1, 16); // icap
            // ES2024: if `lhs` is NOT `PTAG_OBJECT`, immediately return `false` (0)!
            // (Matches `ibex_rt_instanceof_fast` BEFORE reading `po->slots[proto_slot]`.)
            a.mov_rr(Gpr::Rdi, SCR0);
            a.buf.emit_bytes(&[0x48, 0xC1, 0xEF, 48]); // shr rdi, 48
            a.cmp32_ri(Gpr::Rdi, (VAL_PTAG_OBJECT >> 48) as i32);
            a.jcc(Cc::Ne, lbl_false);
            // Read `target_proto` from inline slot (`proto_slot < icap`) or overflow slot!
            a.cmp32_rr(SCR3, SCR1);
            let lbl_ov_proto = a.buf.new_label();
            a.jcc(Cc::Ae, lbl_ov_proto);
            a.lea_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
            a.mov_rm32_sib(SCR2, SCR2, SCR3, 4, 0);
            a.jmp(lbl_have_psv);
            a.buf.bind(lbl_ov_proto);
            a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_OVERFLOW as i32);
            a.test32_rr(SCR2, SCR2);
            a.jcc(Cc::E, lbl_slow);
            a.sub32_rr(SCR3, SCR1); // oidx = proto_slot - icap
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, SVA_OFF_LEN as i32);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ae, lbl_slow);
            a.lea_sib(SCR2, R_CAGE, SCR2, 1, SVA_OFF_DATA as i32);
            a.mov_rm32_sib(SCR2, SCR2, SCR3, 4, 0);
            a.buf.bind(lbl_have_psv);
            // Verify `target_proto` (`SCR2`) is `SV_TAG_OBJECT`
            a.mov32_rr(SCR1, SCR2);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_OBJECT as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.and32_ri(SCR2, !7u32); // SCR2 = target_proto
            // Read `cur = lhs->proto` (at +12 for `CELL_OBJECT`, `TA_OFF_PROTO` for `CELL_TYPED_ARRAY`,
            // `AB_OFF_PROTO` for `CELL_ARRAY_BUFFER`, +8 for `CELL_ARRAY`/`CELL_CLOSURE`/`CELL_MAP`/...):
            a.mov32_rr(SCR0, SCR0); // lo_off
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            let lbl_not_plain_obj = a.buf.new_label();
            let lbl_not_ta = a.buf.new_label();
            let lbl_not_ab = a.buf.new_label();
            let lbl_walk = a.buf.new_label();
            a.cmp32_ri(SCR1, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, lbl_not_plain_obj);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
            a.jmp(lbl_walk);
            a.buf.bind(lbl_not_plain_obj);
            a.cmp32_ri(SCR1, CELL_TYPED_ARRAY as i32);
            a.jcc(Cc::Ne, lbl_not_ta);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, TA_OFF_PROTO as i32);
            a.jmp(lbl_walk);
            a.buf.bind(lbl_not_ta);
            a.cmp32_ri(SCR1, CELL_ARRAY_BUFFER as i32);
            a.jcc(Cc::Ne, lbl_not_ab);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, AB_OFF_PROTO as i32);
            a.jmp(lbl_walk);
            a.buf.bind(lbl_not_ab);
            a.cmp32_ri(SCR1, CELL_ARRAY as i32);
            let lbl_off8 = a.buf.new_label();
            a.jcc(Cc::E, lbl_off8);
            a.cmp32_ri(SCR1, CELL_MAP as i32);
            a.jcc(Cc::E, lbl_off8);
            a.cmp32_ri(SCR1, CELL_SET as i32);
            a.jcc(Cc::E, lbl_off8);
            a.cmp32_ri(SCR1, CELL_WEAKMAP as i32);
            a.jcc(Cc::E, lbl_off8);
            a.cmp32_ri(SCR1, CELL_REGEXP as i32);
            a.jcc(Cc::E, lbl_off8);
            a.cmp32_ri(SCR1, CELL_CLOSURE as i32);
            a.jcc(Cc::E, lbl_off8);
            a.cmp32_ri(SCR1, CELL_NATIVE_FN as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.buf.bind(lbl_off8);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 8);
            // Walk up to 8 prototype hops (`SCR0 = cur`, `SCR2 = target_proto`, `SCR3 = hop_count`)!
            a.buf.bind(lbl_walk);
            a.mov_ri32(SCR3, 8);
            let lbl_loop = a.buf.new_label();
            a.buf.bind(lbl_loop);
            a.cmp32_rr(SCR0, SCR2);
            a.jcc(Cc::E, lbl_true);
            a.test32_rr(SCR0, SCR0);
            a.jcc(Cc::E, lbl_false);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR0, 1, 0);
            a.cmp32_ri(SCR1, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, OBJ_OFF_PROTO as i32);
            a.sub_ri32(SCR3, 1);
            a.jcc(Cc::Ne, lbl_loop);
            a.jmp(lbl_slow);

            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            if miss.is_some() {
                a.buf.set_section(Section::Hot);
            }
            a.buf.bind(lbl_true);
            a.mov_ri32(SCR0, 1);
            a.jmp(lbl_done);
            a.buf.bind(lbl_false);
            a.xor32_rr(SCR0, SCR0);
        }
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Emit non-zero `vm->status` exit after a C/Rust slow helper (`LLP 0032.000` §2.2):
    /// distinguishes local `STATUS_BUDGET` (`vm->fp == R_FP`) vs callee `STATUS_BUDGET` (`vm->fp != R_FP`).
    pub(super) fn emit_check_vm_status_after_helper_ex(
        &mut self,
        deopt: u32,
        skip_dst: Option<u8>,
        bc_pc: Option<u32>,
        lbl_cont: Option<super::Label>,
    ) {
        let lbl_err = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, lbl_err);
            if let Some(c) = lbl_cont {
                a.jmp(c);
            }
        }
        let lbl_after = if lbl_cont.is_none() {
            Some(self.buf.new_label())
        } else {
            None
        };
        if let Some(af) = lbl_after {
            X64Asm::new(&mut self.buf).jmp(af);
        }
        self.buf.bind(lbl_err);
        if let Some(resume_pc) = bc_pc {
            let d_map = self.hir.deopts[deopt as usize].reg_map.clone();
            let lbl_local_budget = self.alloc_local_budget_stub(resume_pc, d_map);
            let lbl_callee_budget = self.alloc_callee_budget_stub(deopt, skip_dst.unwrap_or(0xFF));
            let lbl_not_budget = self.buf.new_label();
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(SCR1, STATUS_BUDGET);
            a.jcc(Cc::Ne, lbl_not_budget);
            a.mov_rm64(SCR2, R_VM, VM_OFF_FP as i32);
            a.cmp_rr(SCR2, R_FP);
            a.jcc(Cc::E, lbl_local_budget);
            a.jmp(lbl_callee_budget);
            a.buf.bind(lbl_not_budget);
        }
        if self.hir.has_exc_handlers {
            let tlbl = self.alloc_throw_stub(deopt);
            let mut a = X64Asm::new(&mut self.buf);
            a.cmp32_ri(SCR1, STATUS_THROW);
            a.jcc(Cc::E, tlbl);
        }
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(Gpr::Rax, SCR1);
        }
        self.emit_epilogue_return_eax();
        if let Some(af) = lbl_after {
            self.buf.bind(af);
        }
    }

    /// 16-byte nursery bump fast path for `OP_NEW_CELL` (`LLP 0032.000` §2.2.3),
    /// mirroring `dispatch_call.inc.c:110-132` with `SlowNewCell` fallback on `gc_stress`/full/non-inline SV.
    pub(super) fn emit_alloc_cell(&mut self, dst: ValId, val: ValId, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        self.load_gp(SCR0, val);
        self.emit_pack_sv_scr0();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
            a.movzx_rm8(SCR1, R_VM, VM_OFF_GC_STRESS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32(SCR2, R_VM, VM_OFF_NURSERY_PTR as i32);
            a.lea(SCR3, SCR2, 16);
            a.mov_rm32(SCR1, R_VM, VM_OFF_NURSERY_END as i32);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::A, lbl_slow);
            a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR3);
            a.lea_sib(SCR3, R_CAGE, SCR2, 1, 0);
            a.mov_ri32(SCR1, CELL_UPVAL_CELL as i32);
            a.mov_mr32(SCR3, 0, SCR1);
            a.xor32_rr(SCR1, SCR1);
            a.mov_mr32(SCR3, 4, SCR1);
            a.mov_mr32(SCR3, UPVAL_OFF_VALUE as i32, SCR0);
            a.mov_mr32(SCR3, (UPVAL_OFF_VALUE + 4) as i32, SCR1);
            a.mov_ri64(SCR0, VAL_PTAG_CELL);
            a.or_rr(SCR0, SCR2);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, val);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowNewCell);
        self.emit_restore_alloc_caller_gprs();
        X64Asm::new(&mut self.buf).mov_rr(SCR0, Gpr::Rax);
        self.emit_check_vm_status_after_helper(deopt, Some(lbl_done));
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Lower `OP_DEFINE_OWN` via pure-C `ibex_jit_define_own` (`ibex_try_create_data_prop_fast` +
    /// `ibex_slow_define_own`, `LLP 0032.000` §2.2.2).
    pub(super) fn emit_define_own(
        &mut self,
        obj: ValId,
        key: ValId,
        val: ValId,
        flags: u8,
        bc_pc: u32,
        deopt: u32,
    ) {
        self.load_gp(SCR0, obj);
        X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT, SCR0);
        self.load_gp(SCR0, key);
        X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 8, SCR0);
        self.load_gp(SCR0, val);
        X64Asm::new(&mut self.buf).mov_mr64(Gpr::Rbp, OFF_TMP_OUT - 16, SCR0);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rm64(SCR0, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(SCR0, SCR0, FM_OFF_CODE as i32);
            a.add_ri32(SCR0, bc_pc as i32);
            a.mov_mr64(R_VM, VM_OFF_CUR_IP as i32, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_rm64(Gpr::Rsi, Gpr::Rbp, OFF_TMP_OUT);
            a.mov_rm64(Gpr::Rdx, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.mov_rm64(Gpr::Rcx, Gpr::Rbp, OFF_TMP_OUT - 16);
            a.mov_ri32(Gpr::R8, flags as i32);
        }
        self.emit_call_helper(JitHelperId::SlowDefineOwn);
        self.emit_restore_alloc_caller_gprs();
        self.emit_check_vm_status_after_helper_ex(deopt, None, Some(bc_pc), None);
    }
}

#[cfg(feature = "jit")]
impl X64Emitter<'_> {
    // Count each live replay site separately. Two instructions can share
    // the same exit map, and removed instructions can leave unused maps.
    pub(super) fn packed_uses(h: &crate::hir::HirFunction) -> Vec<u32> {
        use crate::hir::HirOp::{StoreCell, StoreObjOverflowSlot};
        if !h.insts.iter().any(|i| {
            !i.dead && matches!(i.op, StoreCell { .. } | StoreObjOverflowSlot { .. })
        }) {
            return Vec::new();
        }
        Self::snapshot_uses(h)
    }

    pub(super) fn snapshot_uses(h: &crate::hir::HirFunction) -> Vec<u32> {
        use crate::hir::Terminator;
        let mut uses = vec![0u32; h.val_to_inst.len()];
        let snapshot = |d: u32, uses: &mut [u32]| {
            for &(_, v) in &h.deopts[d as usize].reg_map {
                uses[v.0 as usize] += 1;
            }
        };
        for inst in h.insts.iter().filter(|i| !i.dead) {
            inst.op.for_each_use(|v| uses[v.0 as usize] += 1);
            if let Some(d) = crate::rules::inst_deopt_id(&inst.op) {
                snapshot(d, &mut uses);
            }
        }
        for b in &h.blocks {
            if let Terminator::Deopt { deopt } = b.term {
                snapshot(deopt, &mut uses);
            }
        }
        uses
    }

    // @ref LLP 0032.001#2.3 — the only uses of a skipped temporary
    // must be inside the fast path or on its own fallback edge.
    fn packed_window(&self, ids: &[crate::hir::InstId]) -> Option<(usize, PackedPlace, PackedOp)> {
        use crate::hir::{HirOp::*, NumBinOp};
        if self.packed_uses.is_empty() {
            return None;
        }
        let local = |v: ValId, snapshot: Option<u32>| {
            let count = snapshot.map_or(0, |d| {
                self.hir.deopts[d as usize]
                    .reg_map
                    .iter()
                    .filter(|(_, r)| *r == v)
                    .count()
            });
            self.val_term_uses[v.0 as usize] == 0
                && self.packed_uses[v.0 as usize] == 1 + count as u32
        };
        let mut live = ids.iter().enumerate().filter_map(|(n, id)| {
            let i = &self.hir.insts[id.0 as usize];
            (!i.dead).then_some((n + 1, i))
        });
        let destination = |cell: ValId| {
            let Loc::RematUpval(uv) = self.lir.val_loc[cell.0 as usize] else {
                return None;
            };
            std::env::var_os("IBEX_JIT_NO_CELL_FLOW")
                .is_none()
                .then_some(uv)
        };
        let (_, read) = live.next()?;
        let place = match read.op {
            // @ref LLP 0032.001#2.3 — the guarded byte read produces 0..=255.
            // Keep the original integer live for any later comparisons.
            I32ToF64(code) if matches!(self.hir.inst(code).op, InlineStrCharCode { .. }) => {
                let (_, bx) = live.next()?;
                let (last, store) = live.next()?;
                let StoreCell { cell, val, deopt } = store.op else {
                    return None;
                };
                if !matches!(bx.op, BoxF64(v) if v == read.val)
                    || val != bx.val || !local(read.val, None) || !local(val, Some(deopt))
                {
                    return None;
                }
                let place = PackedPlace::Cell(destination(cell)?);
                return Some((last, place, PackedOp::Byte(code)));
            }
            LoadCell(cell) => {
                let Loc::RematUpval(uv) = self.lir.val_loc[cell.0 as usize] else {
                    return None;
                };
                if std::env::var_os("IBEX_JIT_NO_PACKED_CELLS").is_some() {
                    return None;
                }
                PackedPlace::Cell(uv)
            }
            LoadObjOverflowSlot { obj, ov_slot, .. } => {
                let GuardObjShape { shape_id, .. } = self.hir.inst(obj).op else {
                    return None;
                };
                self.hir.overflow_caps.get(&shape_id)?;
                PackedPlace::Overflow(obj, ov_slot)
            }
            _ => return None,
        };
        let (end, mut guard) = live.next()?;
        if let StoreCell { cell, val, deopt } = guard.op
            && matches!(place, PackedPlace::Cell(_))
            && val == read.val
            && local(val, Some(deopt))
        {
            return Some((end, place, PackedOp::Transfer(destination(cell)?, 0)));
        }
        let constant = if matches!(guard.op, ConstF64(_)) {
            let id = guard.val;
            guard = live.next()?.1;
            Some(id)
        } else {
            None
        };
        let GuardNum { val, deopt } = guard.op else {
            return None;
        };
        if val != read.val || !local(read.val, Some(deopt)) || !local(guard.val, None) {
            return None;
        }
        let (n, op) = live.next()?;
        if let GuardIndex { val, .. } = op.op {
            return (matches!(place, PackedPlace::Cell(_))
                && constant.is_none()
                && val == guard.val)
                .then_some((n, place, PackedOp::Index(op.val)));
        }
        let F64Bin {
            op: NumBinOp::Add,
            a,
            b,
        } = op.op
        else {
            return None;
        };
        let ConstF64(bits) = self.hir.inst(b).op else {
            return None;
        };
        let delta = f64::from_bits(bits);
        if a != guard.val || delta != f64::from(delta as i16) || constant.is_some_and(|v| v != b) {
            return None;
        }
        let shared = constant.filter(|&v| !local(v, Some(deopt)));
        let (_, bx) = live.next()?;
        let (last, store) = live.next()?;
        let BoxF64(t) = bx.op else { return None };
        let delta = (delta as i32) << 3;
        let (val, deopt, action) = match (place, &store.op) {
            (PackedPlace::Cell(_), StoreCell { cell, val, deopt }) if shared.is_none() => {
                let action = if matches!(read.op, LoadCell(c) if c == *cell) {
                    PackedOp::Add(delta, None)
                } else {
                    PackedOp::Transfer(destination(*cell)?, delta)
                };
                (*val, *deopt, action)
            }
            (
                PackedPlace::Overflow(base, slot),
                StoreObjOverflowSlot {
                    obj,
                    ov_slot,
                    val,
                    deopt,
                },
            ) if base == *obj
                && slot == *ov_slot
                && std::env::var_os("IBEX_JIT_NO_PACKED_OVERFLOW").is_none() =>
            {
                (*val, *deopt, PackedOp::Add(delta, shared))
            }
            _ => return None,
        };
        (t == op.val && val == bx.val && local(op.val, Some(deopt)) && local(bx.val, Some(deopt)))
            .then_some((last, place, action))
    }

    fn packed_cell(a: &mut X64Asm<'_>, uv: u8, miss: super::Label) {
        a.mov_rm32(SCR2, R_FP, FP_OFF_CLOSURE as i32);
        let slot = (CL_OFF_UPVALS + usize::from(uv) * 4) as i32;
        a.mov_rm32_sib(SCR2, R_CAGE, SCR2, 1, slot);
        a.mov32_rr(SCR1, SCR2);
        a.and32_ri(SCR1, SV_TAG_MASK);
        a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
        a.jcc(Cc::Ne, miss);
        a.and32_ri(SCR2, !SV_TAG_MASK);
        a.jcc(Cc::E, miss);
    }

    pub(super) fn packed_access(
        &mut self,
        ids: &[crate::hir::InstId],
    ) -> Result<Option<usize>, String> {
        let Some((n, place, op)) = self.packed_window(ids) else {
            return self.try_regexp(ids);
        };
        let miss = self.buf.new_label();
        let done = self.buf.new_label();
        // @ref LLP 0032.001#2.3 — the shape guard has already checked
        // the exact inline capacity. No safepoint separates read and write.
        if let PackedPlace::Overflow(obj, _) = place {
            self.load_gp(SCR2, obj);
        } else if let PackedOp::Byte(code) = op {
            self.load_gp(SCR0, code);
        }
        let mut a = X64Asm::new(&mut self.buf);
        let offset = match place {
            PackedPlace::Cell(uv) => {
                Self::packed_cell(&mut a, uv, miss);
                UPVAL_OFF_VALUE as i32
            }
            PackedPlace::Overflow(_, slot) => {
                Self::writable_overflow(&mut a, slot, miss);
                SVA_OFF_DATA as i32 + i32::from(slot) * 4
            }
        };
        if !matches!(op, PackedOp::Byte(_)) {
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, offset);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::Ne, miss);
        }
        match op {
            PackedOp::Byte(_) => {
                a.shl32_imm(SCR0, 3);
                a.or32_ri(SCR0, SV_TAG_SMI);
                a.mov_mr32_sib(R_CAGE, SCR2, 1, offset, SCR0);
            }
            PackedOp::Index(dst) => {
                a.sar32_imm(SCR0, 3);
                self.store_gp(dst, SCR0);
            }
            PackedOp::Add(delta, _) | PackedOp::Transfer(_, delta) => {
                // Keep the tag bits. Signed overflow tests the 29-bit range.
                if delta != 0 {
                    a.mov_ri32(SCR1, delta);
                    a.add32_rr(SCR0, SCR1);
                    a.jcc(Cc::O, miss);
                }
                if let PackedOp::Transfer(uv, _) = op {
                    Self::packed_cell(&mut a, uv, miss);
                }
                a.mov_mr32_sib(R_CAGE, SCR2, 1, offset, SCR0);
                // A constant defined inside the window may be live on
                // the continuation. Materialize it only after the last miss.
                if let PackedOp::Add(_, Some(v)) = op {
                    self.emit_inst(self.hir.inst(v))?;
                }
            }
        }
        X64Asm::new(&mut self.buf).jmp(done);
        self.buf.bind(miss);
        // Every input is untouched on a miss. Keep normal conversions,
        // snapshots, and any required boxing allocation in original order.
        for id in &ids[..n] {
            let i = &self.hir.insts[id.0 as usize];
            if !i.dead {
                self.emit_inst(i)?;
            }
        }
        self.buf.bind(done);
        Ok(Some(n))
    }
}
#[cfg(feature = "jit")]
#[derive(Copy, Clone)]
enum PackedPlace {
    Cell(u8),
    Overflow(ValId, u16),
}
#[cfg(feature = "jit")]
enum PackedOp {
    Byte(ValId),
    Transfer(u8, i32),
    Index(ValId),
    Add(i32, Option<ValId>),
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn captured_indices_and_additions_replay_nonintegers_and_overflow() {
    use crate::hir::HirOp;
    let src = r#"
        function work(text) {
            let index = 0, code = -1, prev, after;
            function copy(n) {
                for (let i=0; i<n; ++i) {
                    prev = index;
                    after = index + 1;
                }
                return after;
            }
            function scan(n) {
                let total = 0;
                for (let i=0; i<n; ++i) {
                    code = text.charCodeAt(index);
                    index = index + 1;
                    total += code;
                }
                return total;
            }
            function up(n) {
                for (let i=0; i<n; ++i) index = index + 1;
                return index;
            }
            function down(n) {
                for (let i=0; i<n; ++i) index = index + (-1);
                return index;
            }
            let sum = 0;
            for (let k=0; k<40; ++k) {
                index = 0;
                sum += scan(6) + up(3) + down(3);
                if (copy(2) !== 7 || prev !== 6 || index !== 6 || code !== 70) throw 6;
            }
            index = 268435455;
            if (copy(2) !== 268435456 || prev !== index) throw 7;
            index = -0;
            if (copy(2) !== 1 || !Object.is(prev, -0)) throw 8;
            index = 268435454;
            if (up(2) !== 268435456) throw 1;
            index = -268435455;
            if (down(2) !== -268435457) throw 2;
            index = 2.5;
            if (copy(2) !== 3.5 || prev !== 2.5) throw 9;
            if (scan(1) !== 99 || index !== 3.5) throw 3;
            index = -1;
            if (!Number.isNaN(scan(1)) || index !== 0) throw 4;
            index = "x";
            if (copy(2) !== "x1" || prev !== "x") throw 10;
            if (up(2) !== "x11") throw 5;
            return sum;
        }
        globalThis.result = work("abcDEF");
    "#;
    crate::slots::check_storage_case(src, 20640.0, |h| {
        h.insts
            .iter()
            .any(|i| !i.dead && matches!(i.op, HirOp::GuardIndex { .. }))
            && h.insts
                .iter()
                .any(|i| !i.dead && matches!(i.op, HirOp::StoreCell { .. }))
    });
}

#[cfg(all(test, feature = "jit", unix, target_arch = "x86_64"))]
#[test]
fn packed_overflow_updates_keep_shared_constants_and_replay_misses() {
    use crate::hir::HirOp;
    // The branch separates the store's exit from the loop guard. The
    // loop reuses the 1.0 defined between the field read and the store.
    let src = r#"
        "use strict";
        function bump(o,n){
            ++o.count;
            if(n===0)return 9;
            let x = 0;
            for(let i=0;i<n;++i) x += 1;
            return x;
        }
        function down(o,n){
            o.count = o.count + (-1);
            if(n===0)return 9;
            let x=0;
            for(let i=0;i<n;++i) x += 2;
            return x;
        }
        let o={};
        for (let i=0;i<16;++i) o["p"+i]=i;
        o.count=2;
        let total=0;
        for(let i=0;i<40;++i) {
            total += bump(o,3) + down(o,2);
            if(o.count!==2) throw 1;
        }
        o.count=268435455;
        if(bump(o,1)!==1 || o.count!==268435456) throw 2;
        o.count=-268435456;
        if(down(o,2)!==4 || o.count!==-268435457) throw 3;
        o.count=2.5;
        if(bump(o,1)!==1 || o.count!==3.5) throw 4;
        o.count="7";
        if(bump(o,1)!==1 || o.count!==8) throw 5;
        o.count="a";
        if(down(o,1)!==2 || o.count!=="a-1") throw 6;
        let calls=0;
        o.count={valueOf(){++calls;return 9}};
        if(bump(o,2)!==2 || o.count!==10 || calls!==1) throw 7;
        Object.freeze(o);
        try {bump(o,1);throw 8;} catch(e) {if(!(e instanceof TypeError)) throw e;}
        let other={};
        for(let i=0;i<16;++i) other["p"+i]=i;
        Object.defineProperty(other, "count", {get(){++calls;return 6;},set(v){++calls;throw v;}});
        try {bump(other,1);throw 9;} catch(e){if(e!==7 || calls!==3) throw e;}
        globalThis.result=total+calls;
    "#;
    crate::slots::check_storage_case(src, 283.0, |h| {
        let ops = || h.insts.iter().filter(|i| !i.dead);
        ops().any(|i| matches!(i.op, HirOp::LoadObjOverflowSlot { .. }))
            && ops().any(|i| matches!(i.op, HirOp::StoreObjOverflowSlot { .. }))
            && ops().any(|i| {
                matches!(i.op, HirOp::ConstF64(bits) if bits == 1.0f64.to_bits()
                && h.value_use_counts().0[i.val.0 as usize] > 1)
            })
    });
}
