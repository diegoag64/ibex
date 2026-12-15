//! x86-64 memory, object, array, TypedArray, and call-dispatch helpers.
pub(super) mod view;

mod numeric_read;
use super::Section;
use super::x86_64::{
    ALLOC_FP, ALLOC_GP, F_SCR0, OFF_FM_PTR, OFF_TA_CACHE_0, OFF_TMP_OUT, R_CAGE, R_FP, R_VM, SCR0,
    SCR1, SCR2, SCR3, X64Emitter,
};
use crate::abi::*;
use crate::arch::x86_64_enc::{Cc, Gpr, X64Asm, Xmm};
use crate::hir::{HirOp, Repr, ValId, ValueType};
use crate::lir::Loc;
use ibex_vm::jit_rt::JitHelperId;

/// @ref LLP 0032.003#2.3 — a second view can observe every bit of a stored double.
/// Mirror the interpreter's f64_to_u64, including non-tagged NaN payloads.
pub(super) fn canonical_bits(a: &mut X64Asm<'_>, value: Xmm) {
    a.movq_gpr_xmm(SCR0, value);
    a.mov_ri64(SCR1, VAL_CANONICAL_NAN);
    a.ucomisd(value, value);
    a.cmov64(Cc::P, SCR0, SCR1);
}

// @ref LLP 0032.003#2.2 — keep the index, generation and cell-kind checks exact.
fn compact_view_checks() -> bool {
    std::env::var_os("IBEX_JIT_NO_COMPACT_VIEW").is_none()
}

/// Resolve an ordinary EPT handle in SCR3 to an entry in SCR0, checking its index, kind and generation.
pub(super) fn ept_entry(a: &mut X64Asm<'_>, kind: u32, dlbl: super::Label) {
    let compact = compact_view_checks();
    a.test32_ri(SCR3, ibex_heap::ept_core::EPT_ARENA_BIT);
    a.jcc(Cc::Ne, dlbl);
    a.mov32_rr(SCR1, SCR3);
    a.and32_ri(SCR1, ibex_heap::ept_core::EPT_INDEX_MASK);
    if compact {
        a.cmp_rm32(SCR1, R_VM, VM_OFF_EPT_LEN as i32);
    } else {
        a.mov_rm32(SCR0, R_VM, VM_OFF_EPT_LEN as i32);
        a.cmp32_rr(SCR1, SCR0);
    }
    a.jcc(Cc::Ae, dlbl);
    a.shl32_imm(SCR1, 4);
    a.mov_rm64(SCR0, R_VM, VM_OFF_EPT_ENTRIES as i32);
    a.add_rr(SCR0, SCR1); // SCR0 = &ept_entries[idx]
    a.shr32_imm(SCR3, ibex_heap::ept_core::EPT_GEN_SHIFT as u8);
    a.test32_rr(SCR3, SCR3);
    a.jcc(Cc::E, dlbl);
    a.shl32_imm(SCR3, 16);
    if compact {
        a.or32_ri(SCR3, kind);
    } else {
        a.mov_ri32(SCR1, kind as i32);
        a.or32_rr(SCR3, SCR1);
    }
    a.mov_rm32(SCR1, SCR0, 12);
    a.and32_ri(SCR1, 0x00FF_00FF);
    a.cmp32_rr(SCR1, SCR3);
    a.jcc(Cc::Ne, dlbl);
}

/// Check kind and backing, return the data pointer in SCR1 and preserve SCR2, RCX and R8–R10.
pub(super) fn typed_array_data(a: &mut X64Asm<'_>, kind: u8, dlbl: super::Label) {
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
    if compact_view_checks() {
        // Keep the cell tag and both kind bytes. Only the flags can vary.
        a.and32_ri(SCR1, 0xffff_00ff);
        a.cmp32_ri(SCR1, (i32::from(kind) << 16) | CELL_TYPED_ARRAY as i32);
        a.jcc(Cc::Ne, dlbl);
    } else {
        a.mov32_rr(SCR3, SCR1);
        a.and32_ri(SCR3, 0xFF);
        a.cmp32_ri(SCR3, CELL_TYPED_ARRAY as i32);
        a.jcc(Cc::Ne, dlbl);
        a.shr32_imm(SCR1, 16);
        a.cmp32_ri(SCR1, kind as i32);
        a.jcc(Cc::Ne, dlbl);
    }
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
    ept_entry(a, ibex_heap::ept_core::EPT_KIND_BUFFER, dlbl);
    a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_OFFSET as i32);
    a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, TA_OFF_BYTE_LEN as i32);
    a.add_rr(SCR1, SCR3);
    a.mov_rm32(Gpr::Rdi, SCR0, 8);
    a.cmp_rr(Gpr::Rdi, SCR1);
    a.jcc(Cc::B, dlbl);
    // SCR1 = data_ptr = ept.ptr + byte_offset
    a.mov_rm64(SCR1, SCR0, 0);
    a.add_rr(SCR1, SCR3);
}

impl<'a> X64Emitter<'a> {
    pub(super) fn emit_guard_inline_ascii_str(&mut self, dst: ValId, val: ValId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.mov32_rr(SCR2, SCR0);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.and32_ri(SCR1, 0xFF | C_FLAG_TWO_BYTE);
            let lbl_ok = a.buf.new_label();
            a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
            a.jcc(Cc::E, lbl_ok);
            a.cmp32_ri(SCR1, CELL_STRING_EXTERNAL as i32);
            a.jcc(Cc::E, lbl_ok);
            a.cmp32_ri(SCR1, CELL_STRING_SLICE as i32);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, STR_SLICE_OFF_PARENT as i32);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR3, 1, 0);
            a.and32_ri(SCR1, 0xFF | C_FLAG_TWO_BYTE);
            a.cmp32_ri(SCR1, CELL_STRING_INLINE as i32);
            a.jcc(Cc::E, lbl_ok);
            a.cmp32_ri(SCR1, CELL_STRING_EXTERNAL as i32);
            a.jcc(Cc::Ne, dlbl);
            a.buf.bind(lbl_ok);
        }
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_guard_obj_shape(
        &mut self,
        dst: ValId, val: ValId, shape_id: u32, min_inline_cap: u16, deopt: u32, checked_tag: bool,
    ) {
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        let publish = self.parent_read(dst);
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        let lbl_ok = self.buf.new_label();
        let lbl_fn_props = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            // @ref LLP 0032.001#2.1 — LoadGlobal constructs a tagged object explicitly.
            if !checked_tag && !matches!(self.hir.inst(val).op, HirOp::LoadGlobal)
                && (!matches!(self.hir.inst(val).op, HirOp::LoadArrayRef { .. })
                    || self.hir.val_ty(val) != ValueType::TAGGED_OBJECT)
            {
                super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
                a.jcc(Cc::Ne, dlbl);
            }
            a.mov32_rr(SCR2, SCR0);
            super::x86_64_slots::global::shape_guard(
                &mut a, shape_id, min_inline_cap, self.hir.overflow_caps.get(&shape_id).copied(),
                lbl_fn_props, dlbl,
            );
        }
        // Cold `fn_props` check (`Array.isArray`, `Object.keys`, etc.) in `farcode` — zero L1i bloat on hot path!
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_fn_props);
        {
            self.guard_callable_storage(shape_id, min_inline_cap, dlbl);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri64(SCR0, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR2);
            a.jmp(lbl_ok);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_ok);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some(publish) = publish { publish(self); }
        self.store_gp(dst, SCR0);
    }

    /// Match a packed array of the requested kind without indexed descriptors.
    /// Each element load checks its backing and bounds.
    pub(super) fn emit_guard_packed_arr(&mut self, dst: ValId, val: ValId, ek: u8, deopt: u32, known: bool) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, val);
        {
            let mut a = X64Asm::new(&mut self.buf);
            if !known {
                super::x86_64_call::check_tag(&mut a, VAL_PTAG_OBJECT);
                a.jcc(Cc::Ne, dlbl);
            }
            a.mov32_rr(SCR2, SCR0); // arr_off
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0); // meta
            a.and32_ri(SCR1, 0xFFFF_00FF | C_FLAG_ARRAY_HAS_INDEX_PROPS);
            let expected = (CELL_ARRAY as u32) | ((ek as u32) << 16);
            a.cmp32_ri(SCR1, expected as i32);
            a.jcc(Cc::Ne, dlbl);
            if ek == ibex_heap::ElementsKind::PackedValues as u8 {
                a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
                a.test32_rr(SCR1, SCR1);
                a.jcc(Cc::L, dlbl); // length must fit the signed integer conversion
            }
        }
        self.store_gp(dst, SCR0);
    }

    /// Direct unboxed load from a guarded `PackedDouble` `CELL_ARRAY` (`elements_kind == 0`).
    pub(super) fn emit_load_packed_double_elem(&mut self, dst: ValId, arr: ValId, idx: ValId, deopt: u32) {
        if matches!(self.hir.inst(arr).op, HirOp::GuardDoubleStorage { .. }) {
            return self.emit_storage_element(arr, idx, deopt, dst, false);
        }
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, arr);
        self.load_gp(SCR3, idx);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0); // arr_off
            a.mov32_rr(SCR3, SCR3); // zero-extend u32 idx
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, dlbl);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, DA_OFF_LEN as i32);
            a.cmp32_rr(SCR3, SCR0);
            a.jcc(Cc::Ae, dlbl);
            a.lea_sib(SCR2, R_CAGE, SCR1, 1, DA_OFF_DATA as i32);
            a.movsd_rm_sib(F_SCR0, SCR2, SCR3, 8, 0);
        }
        self.store_fp(dst, F_SCR0);
    }

    // @ref LLP 0032.001#21-linear-time-compiler-passes-lirrs-rulesrs-librs-x86_64rs--benefits-both-arm-a--arm-b — replay indexed field reads before the array access
    pub(super) fn emit_load_array_ref(&mut self, dst: ValId, arr: ValId, idx: ValId, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        if let (Loc::GpReg(base), Loc::GpReg(index)) = (
            self.lir.val_loc[arr.0 as usize],
            self.lir.val_loc[idx.0 as usize],
        ) && crate::slots::ref_index_in_bounds(self.hir, arr, idx)
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR3, ALLOC_GP[index as usize]);
            a.mov_rm32_sib(SCR0, ALLOC_GP[base as usize], SCR3, 4, SVA_OFF_DATA as i32);
        } else {
            self.emit_checked_ref_element(arr, idx, miss);
        }
        let mut a = X64Asm::new(&mut self.buf);
        if self.hir.val_ty(dst) == ValueType::ANY_TAGGED {
            a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
            a.jcc(Cc::E, miss);
            self.unpack_field(dst);
            self.store_gp(dst, SCR0);
            return;
        }
        // Clear the expected tag, then reject all others, including holes.
        const { assert!(SV_TAG_OBJECT == 0) }
        let tag = if self.hir.val_ty(dst) == ValueType::TAGGED_STRING {
            a.sub_ri32(SCR0, SV_TAG_STRING as i32);
            VAL_PTAG_STRING
        } else {
            debug_assert_eq!(self.hir.val_ty(dst), ValueType::TAGGED_OBJECT);
            VAL_PTAG_OBJECT
        };
        a.test32_ri(SCR0, SV_TAG_MASK);
        a.jcc(Cc::Ne, miss);
        a.mov_ri64(SCR1, tag);
        a.or_rr(SCR0, SCR1);
        self.store_gp(dst, SCR0);
    }

    fn emit_checked_ref_element(&mut self, arr: ValId, idx: ValId, miss: super::Label) {
        self.load_gp(SCR0, arr);
        if self.hir.val_ty(idx).repr == Repr::I32 {
            self.load_gp(SCR3, idx);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR3, SCR3);
            a.test32_rr(SCR3, SCR3);
            a.jcc(Cc::L, miss);
        } else {
            self.guard_exact_i32(idx, SCR3, miss);
        }

        let mut a = X64Asm::new(&mut self.buf);
        if matches!(self.hir.inst(arr).op, HirOp::GuardRefStorage { .. }) {
            a.mov_rm32(SCR1, SCR0, SVA_OFF_LEN as i32);
            a.cmp_rr(SCR3, SCR1);
            a.jcc(Cc::Ae, miss);
            a.mov_rm32_sib(SCR0, SCR0, SCR3, 4, SVA_OFF_DATA as i32);
        } else {
            Self::guard_ref_array(&mut a, miss);
            a.cmp_rr(SCR3, SCR0);
            a.jcc(Cc::Ae, miss);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, miss);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, SVA_OFF_LEN as i32);
            a.cmp32_rr(SCR3, SCR0);
            a.jcc(Cc::Ae, miss);
            a.lea_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
            a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
        }
    }

    /// @ref LLP 0032.003#2.1 — guard both lengths and reject empty slots before unpacking.
    pub(super) fn emit_load_packed_values_elem(&mut self, dst: ValId, arr: ValId, idx: ValId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let lbl_done = self.buf.new_label();
        let lbl_unpack_slow = self.buf.new_label();
        self.load_gp(SCR0, arr);
        self.load_gp(SCR3, idx);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0); // arr_off
            a.mov32_rr(SCR3, SCR3); // zero-extend u32 idx
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ae, dlbl);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, ARR_OFF_STORAGE as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, dlbl);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR1, 1, SVA_OFF_LEN as i32);
            a.cmp32_rr(SCR3, SCR0);
            a.jcc(Cc::Ae, dlbl);
            a.lea_sib(SCR2, R_CAGE, SCR1, 1, SVA_OFF_DATA as i32);
            a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0); // sv
            a.cmp32_ri(SCR0, SV_EMPTY_BITS as i32);
            a.jcc(Cc::E, dlbl);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            let lbl_not_obj = a.buf.new_label();
            a.test32_rr(SCR1, SCR1); // STAG_OBJECT == 0
            a.jcc(Cc::Ne, lbl_not_obj);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            a.jmp(lbl_done);
            a.buf.bind(lbl_not_obj);
            let lbl_not_smi = a.buf.new_label();
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32); // STAG_SMI == 4
            a.jcc(Cc::Ne, lbl_not_smi);
            a.sar32_imm(SCR0, 3);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_done);
            a.buf.bind(lbl_not_smi);
            a.cmp32_ri(SCR1, SV_TAG_STRING as i32); // STAG_STRING == 1
            a.jcc(Cc::Ne, lbl_unpack_slow);
            a.and32_ri(SCR0, !7u32);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.or_rr(SCR0, SCR1);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_unpack_slow);
        self.emit_unpack_sv_scr0();
        X64Asm::new(&mut self.buf).jmp(lbl_done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Direct unboxed TypedArray element load (`ta` was guarded by `GuardTypedArray`, `idx` is unboxed `i32`!)
    /// Returns unboxed `f64` directly in `F_SCR0` (no NaN-boxing, no `call_rel`, no EPT lookup on cache hit!).
    pub(super) fn emit_load_typed_array_elem(
        &mut self,
        dst: ValId,
        ta: ValId,
        idx: ValId,
        kind: u8,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, ta);
        self.load_gp(SCR3, idx);
        self.load_cached_ta(dst, ta, kind, dlbl, false);
    }

    /// The caller sets SCR0 to the view and SCR3 to its index. A fused
    /// conversion leaves all 64 bits significant until bounds succeed.
    pub(super) fn load_cached_ta(
        &mut self, dst: ValId, ta: ValId, kind: u8, dlbl: super::Label, wide: bool,
    ) {
        let probe = view::Probe::new(view::slot(self.hir, ta), wide);
        let lbl_cache_miss = self.buf.new_label();
        let lbl_do_load = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0); // ta_off
            if !wide { a.mov32_rr(SCR3, SCR3); }
            // Fast 4-entry per-frame TA cache probe:
            probe.load_data(&mut a, lbl_cache_miss, dlbl);
            a.buf.bind(lbl_do_load);
            match kind {
                8 => {
                    // Float64Array -> unboxed f64 directly into `F_SCR0`!
                    a.movsd_rm_sib(F_SCR0, SCR2, SCR3, 8, 0);
                }
                5 => {
                    // Int32Array -> signed i32 -> f64
                    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
                    a.cvtsi2sd_r32(F_SCR0, SCR0);
                }
                6 => {
                    // Uint32Array -> zero-extended u64 -> f64
                    a.mov_rm32_sib(SCR0, SCR2, SCR3, 4, 0);
                    a.cvtsi2sd_r64(F_SCR0, SCR0);
                }
                0 => {
                    // Uint8Array -> zero-extended u8 -> f64
                    a.movzx_rm8_sib(SCR0, SCR2, SCR3, 1, 0);
                    a.cvtsi2sd_r32(F_SCR0, SCR0);
                }
                _ => a.jmp(dlbl),
            }
        }
        // Cold cache-refill in `farcode` (fires ONLY after `SlowBudget`/GC invalidated the 4-entry TA cache,
        // i.e. 1 in 4096 iterations!): re-resolves EPT & refills cache without deopting!
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_cache_miss);
        {
            let mut a = X64Asm::new(&mut self.buf);
            probe.refill_address(&mut a);
            // `SCR2 = ta_off`, `SCR3 = idx`, `Gpr::Rdi = &cache[slot]`!
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4); // len
            if wide { a.cmp_rr(SCR3, SCR0); } else { a.cmp32_rr(SCR3, SCR0); }
            a.jcc(Cc::Ae, dlbl);
            a.mov_mr32(Gpr::Rdi, 8, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
            a.test32_ri(SCR0, ibex_heap::ept_core::EPT_ARENA_BIT);
            a.jcc(Cc::Ne, dlbl);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, ibex_heap::ept_core::EPT_INDEX_MASK);
            a.shl32_imm(SCR1, 4);
            a.mov_rm64(SCR0, R_VM, VM_OFF_EPT_ENTRIES as i32);
            a.add_rr(SCR0, SCR1);
            // Verify buffer still live (`tag_flags` gen matches!)
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
            a.shr32_imm(SCR1, ibex_heap::ept_core::EPT_GEN_SHIFT as u8);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, dlbl);
            a.shl32_imm(SCR1, 16);
            a.or32_ri(SCR1, ibex_heap::ept_core::EPT_KIND_BUFFER);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3); // save idx
            a.mov_rm32(SCR3, SCR0, 12);
            a.and32_ri(SCR3, 0x00FF_00FF);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_OFFSET as i32);
            a.mov_rm64(SCR1, SCR0, 0);
            a.add_rr(SCR1, SCR3);
            a.mov_mr32(Gpr::Rdi, 0, SCR2);
            a.mov_ri32(SCR0, kind as i32);
            a.mov_mr32(Gpr::Rdi, 4, SCR0);
            a.mov_mr64(Gpr::Rdi, 16, SCR1);
            a.mov_rr(SCR2, SCR1);
            a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.jmp(lbl_do_load);
        }
        self.buf.set_section(Section::Hot);
        self.store_fp(dst, F_SCR0);
    }

    /// Direct unboxed TypedArray element store (`ta` guarded by `GuardTypedArray`, `idx` is `i32`, `val` is unboxed `f64`).
    pub(super) fn emit_store_typed_array_elem(
        &mut self,
        ta: ValId,
        idx: ValId,
        val: ValId,
        kind: u8,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_fp(F_SCR0, val);
        self.load_gp(SCR0, ta);
        self.load_gp(SCR3, idx);
        let probe = view::Probe::new(view::slot(self.hir, ta), false);
        let lbl_cache_miss = self.buf.new_label();
        let lbl_do_store = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0);
            a.mov32_rr(SCR3, SCR3);
            probe.load_data(&mut a, lbl_cache_miss, dlbl);
            a.buf.bind(lbl_do_store);
            match kind {
                8 => {
                    canonical_bits(&mut a, F_SCR0);
                    a.mov_mr64_sib(SCR2, SCR3, 8, 0, SCR0);
                }
                5 | 6 => {
                    a.cvttsd2si_r64(SCR0, F_SCR0);
                    a.mov_ri64(SCR1, i64::MIN as u64);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, dlbl);
                    a.mov_mr32_sib(SCR2, SCR3, 4, 0, SCR0);
                }
                0 => {
                    a.cvttsd2si_r64(SCR0, F_SCR0);
                    a.mov_ri64(SCR1, i64::MIN as u64);
                    a.cmp_rr(SCR0, SCR1);
                    a.jcc(Cc::E, dlbl);
                    a.buf.emit_bytes(&[0x88, 0x04, 0x32]); // mov [rdx + rsi], al
                }
                _ => a.jmp(dlbl),
            }
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_cache_miss);
        {
            let mut a = X64Asm::new(&mut self.buf);
            probe.refill_address(&mut a);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
            a.cmp32_rr(SCR3, SCR0);
            a.jcc(Cc::Ae, dlbl);
            a.mov_mr32(Gpr::Rdi, 8, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
            a.test32_ri(SCR0, ibex_heap::ept_core::EPT_ARENA_BIT);
            a.jcc(Cc::Ne, dlbl);
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, ibex_heap::ept_core::EPT_INDEX_MASK);
            a.shl32_imm(SCR1, 4);
            a.mov_rm64(SCR0, R_VM, VM_OFF_EPT_ENTRIES as i32);
            a.add_rr(SCR0, SCR1);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
            a.shr32_imm(SCR1, ibex_heap::ept_core::EPT_GEN_SHIFT as u8);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, dlbl);
            a.shl32_imm(SCR1, 16);
            a.or32_ri(SCR1, ibex_heap::ept_core::EPT_KIND_BUFFER);
            a.mov_mr32(Gpr::Rbp, OFF_TMP_OUT - 8, SCR3);
            a.mov_rm32(SCR3, SCR0, 12);
            a.and32_ri(SCR3, 0x00FF_00FF);
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_OFFSET as i32);
            a.mov_rm64(SCR1, SCR0, 0);
            a.add_rr(SCR1, SCR3);
            a.mov_mr32(Gpr::Rdi, 0, SCR2);
            a.mov_ri32(SCR0, kind as i32);
            a.mov_mr32(Gpr::Rdi, 4, SCR0);
            a.mov_mr64(Gpr::Rdi, 16, SCR1);
            a.mov_rr(SCR2, SCR1);
            a.mov_rm32(SCR3, Gpr::Rbp, OFF_TMP_OUT - 8);
            a.jmp(lbl_do_store);
        }
        self.buf.set_section(Section::Hot);
    }

    /// Resolve a guarded TypedArray's raw host data pointer (`ept.ptr + byte_offset`) once in a preheader!
    /// Must NEVER cross an `Effect::MAY_GC` safepoint (verified by `check_lir`).
    pub(super) fn emit_load_ta_data_ptr(&mut self, dst: ValId, ta: ValId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.load_gp(SCR0, ta);
        let lbl_done = self.buf.new_label();
        let lbl_miss = self.buf.new_label();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR0); // ta_off
            // Fast path: grab cached `data_ptr` from the 4-entry TA cache populated by `GuardTypedArray`!
            a.lea(Gpr::Rdi, Gpr::Rbp, view::slot(self.hir, ta));
            a.mov_rm32(SCR3, Gpr::Rdi, 0);
            a.cmp32_rr(SCR3, SCR2);
            a.jcc(Cc::Ne, lbl_miss);
            a.mov_rm64(SCR0, Gpr::Rdi, 16);
            // Cold EPT lookup if cache entry wasn't populated yet (in `farcode` so `LoadTaDataPtr` hot path is 12 insns!)
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.buf.bind(lbl_miss);
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_EPT as i32);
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
            a.mov_rm32_sib(SCR3, R_CAGE, SCR2, 1, TA_OFF_BYTE_OFFSET as i32);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, TA_OFF_BYTE_LEN as i32);
            a.add_rr(SCR1, SCR3);
            a.mov_rm32(Gpr::Rdi, SCR0, 8);
            a.cmp_rr(Gpr::Rdi, SCR1);
            a.jcc(Cc::B, dlbl);
            a.mov_rm64(SCR0, SCR0, 0);
            a.add_rr(SCR0, SCR3);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Ultra-tight 2-instruction direct TypedArray element load after `LoadTaDataPtr` + `GuardBounds`!
    pub(super) fn emit_load_ta_elem_fast(
        &mut self,
        dst: ValId,
        data_ptr: ValId,
        idx: ValId,
        kind: u8,
    ) {
        let dp_reg = match self.lir.val_loc[data_ptr.0 as usize] {
            Loc::GpReg(r) => ALLOC_GP[r as usize],
            _ => {
                self.load_gp(SCR2, data_ptr);
                SCR2
            }
        };
        let idx_reg = match self.lir.val_loc[idx.0 as usize] {
            Loc::GpReg(r) => {
                // Zero-extend u32 into `SCR3` (1 cycle, zero overhead if already u32!)
                let gr = ALLOC_GP[r as usize];
                X64Asm::new(&mut self.buf).mov32_rr(SCR3, gr);
                SCR3
            }
            _ => {
                self.load_gp(SCR3, idx);
                X64Asm::new(&mut self.buf).mov32_rr(SCR3, SCR3);
                SCR3
            }
        };
        self.load_ta_at(dst, dp_reg, idx_reg, kind);
    }

    pub(super) fn load_ta_at(&mut self, dst: ValId, dp_reg: Gpr, idx_reg: Gpr, kind: u8) {
        let dst_xmm = match self.lir.val_loc[dst.0 as usize] {
            Loc::FpReg(r) => Some(ALLOC_FP[r as usize]),
            _ => None,
        };
        let tx = dst_xmm.unwrap_or(F_SCR0);
        {
            let mut a = X64Asm::new(&mut self.buf);
            match kind {
                8 => {
                    // Float64Array -> load directly into XMM!
                    a.movsd_rm_sib(tx, dp_reg, idx_reg, 8, 0);
                }
                5 => {
                    a.mov_rm32_sib(SCR0, dp_reg, idx_reg, 4, 0);
                    a.cvtsi2sd_r32(tx, SCR0);
                }
                6 => {
                    a.mov_rm32_sib(SCR0, dp_reg, idx_reg, 4, 0);
                    a.cvtsi2sd_r64(tx, SCR0);
                }
                0 => {
                    a.movzx_rm8_sib(SCR0, dp_reg, idx_reg, 1, 0);
                    a.cvtsi2sd_r32(tx, SCR0);
                }
                _ => {
                    a.xor32_rr(SCR0, SCR0);
                    a.cvtsi2sd_r32(tx, SCR0);
                }
            }
        }
        if dst_xmm.is_none() {
            self.store_fp(dst, F_SCR0);
        }
    }

    /// Ultra-tight direct TypedArray element store after `LoadTaDataPtr` + `GuardBounds`!
    pub(super) fn emit_store_ta_elem_fast(
        &mut self,
        data_ptr: ValId,
        idx: ValId,
        val: ValId,
        kind: u8,
        deopt: u32,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let dp_reg = match self.lir.val_loc[data_ptr.0 as usize] {
            Loc::GpReg(r) => ALLOC_GP[r as usize],
            _ => {
                self.load_gp(SCR2, data_ptr);
                SCR2
            }
        };
        self.load_gp(SCR3, idx);
        let src_xmm = match self.lir.val_loc[val.0 as usize] {
            Loc::FpReg(r) => ALLOC_FP[r as usize],
            _ => {
                self.load_fp(F_SCR0, val);
                F_SCR0
            }
        };
        let mut a = X64Asm::new(&mut self.buf);
        a.mov32_rr(SCR3, SCR3);
        match kind {
            8 => {
                canonical_bits(&mut a, src_xmm);
                a.mov_mr64_sib(dp_reg, SCR3, 8, 0, SCR0);
            }
            5 | 6 => {
                a.cvttsd2si_r64(SCR0, src_xmm);
                a.mov_ri64(SCR1, i64::MIN as u64);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, dlbl);
                a.mov_mr32_sib(dp_reg, SCR3, 4, 0, SCR0);
            }
            0 => {
                a.cvttsd2si_r64(SCR0, src_xmm);
                a.mov_ri64(SCR1, i64::MIN as u64);
                a.cmp_rr(SCR0, SCR1);
                a.jcc(Cc::E, dlbl);
                // Store `al` to `[dp_reg + SCR3]` via `mov [SCR2 + SCR3], al`
                a.mov_rr(SCR2, dp_reg);
                a.buf.emit_bytes(&[0x88, 0x04, 0x32]);
            }
            _ => a.jmp(dlbl),
        }
    }

    pub(super) fn emit_load_obj_slot(&mut self, dst: ValId, obj: ValId, slot: u16) {
        self.load_gp(SCR0, obj);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR0, SCR0);
            a.mov_rm32_sib(
                SCR0,
                R_CAGE,
                SCR0,
                1,
                (OBJ_OFF_SLOTS + (slot as usize) * 4) as i32,
            );
        }
        self.unpack_field(dst);
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_store_obj_slot(
        &mut self, obj: ValId, slot: u16, val: ValId, deopt: u32, packed: Option<super::Label>,
    ) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let lbl_slow = self.buf.new_label();
        let lbl_wb_done = self.buf.new_label();
        self.load_gp(SCR2, obj);
        let needs_barrier = self.pack_slot_value(val, lbl_slow);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov32_rr(SCR2, SCR2);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.test32_ri(SCR1, C_FLAG_FROZEN);
            a.jcc(Cc::Ne, lbl_slow);
            // The adjacent copy has already checked the tag and frozen flag.
            if let Some(ready) = packed {
                a.buf.bind(ready);
            }
            a.mov_mr32_sib(R_CAGE, SCR2, 1, (OBJ_OFF_SLOTS + (slot as usize) * 4) as i32, SCR0);
        }
        if needs_barrier {
            self.emit_slot_barrier(lbl_wb_done);
        }

        // @ref LLP 0032.002#2.4 — a selected or computed double may need a fresh box.
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, obj);
        self.load_gp(SCR2, val);
        let selected = matches!(self.hir.inst(val).op, HirOp::BlockParam { .. });
        let numeric = self.lir.box_numeric_fields
            && matches!(self.hir.inst(val).op, HirOp::BoxF64(_))
            && matches!(self.hir.inst(obj).op, HirOp::GuardObjShape { min_inline_cap, .. } if slot < min_inline_cap);
        if (selected || numeric) && matches!(self.hir.inst(obj).op, HirOp::GuardObjShape { .. })
            && std::env::var_os("IBEX_JIT_NO_FIELD_BOX").is_none()
        {
            self.box_number(super::x86_64_slots::BoxTarget::Inline(slot), lbl_wb_done);
        }
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rcx, SCR2);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_ri32(Gpr::Rdx, slot as i32);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowPutOwnSlot);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_wb_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_wb_done);
    }

    pub(super) fn emit_slot_barrier(&mut self, lbl_wb_done: super::Label) {
        {
            let mut a = X64Asm::new(&mut self.buf);
            // Skip write barrier completely when the written `SmallValue` is NOT a heap pointer
            // (`SMI` / `IMMEDIATE` / `SYM_OR_CAP`)!
            a.mov32_rr(SCR1, SCR0);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32);
            a.jcc(Cc::E, lbl_wb_done);
            a.cmp32_ri(SCR1, SV_TAG_IMMEDIATE as i32);
            a.jcc(Cc::E, lbl_wb_done);
            a.cmp32_ri(SCR1, SV_TAG_SYM_OR_CAP as i32);
            a.jcc(Cc::E, lbl_wb_done);
            // Only heap-pointer SmallValues need the generational write barrier!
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
        }
        let lbl_wb = self.buf.new_label();
        X64Asm::new(&mut self.buf).jmp(lbl_wb);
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
    }

    pub(super) fn emit_get_by_val(&mut self, dst: ValId, obj: ValId, key: ValId, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))] self.try_product_read(obj, key, lbl_done);
        if self.uses_ta_cache {
            self.load_gp(SCR0, obj);
            self.load_gp(SCR1, key);
            self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::GetByVal, Gpr::Rdi);
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
        } else {
            // @ref LLP 0032.001#2.3 — only the slow stub is safe without a caller cache.
            X64Asm::new(&mut self.buf).jmp(lbl_slow);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, obj);
        self.emit_proxy_get_exit(deopt);
        self.load_gp(SCR2, key);
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::GetByValSlow, SCR1);
        if self.uses_ta_cache {
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(SCR1, SCR1);
            for k in 0..4 {
                a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - k * 24, SCR1);
            }
        }
        self.emit_check_vm_status_after_helper(deopt, Some(lbl_done));
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        if let Some((v, label)) = self.carry_read && v == dst { self.buf.bind(label); }
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_put_by_val(&mut self, obj: ValId, key: ValId, val: ValId, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        if let Some(index) = self.literal_array_index(obj, key, val) {
            self.emit_numeric_array_store(obj, index, val, lbl_slow);
        } else {
            self.load_gp(SCR0, obj);
            self.load_gp(SCR1, key);
            self.load_gp(SCR3, val);
            self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::PutByVal, Gpr::Rdi);
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, obj);
        self.load_gp(SCR2, key);
        self.load_gp(SCR3, val);
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::PutByValSlow, SCR1);
        if self.uses_ta_cache {
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(SCR1, SCR1);
            for k in 0..4 {
                a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - k * 24, SCR1);
            }
        }
        self.emit_check_vm_status_after_helper(deopt, Some(lbl_done));
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
    }

    pub(super) fn emit_get_length(&mut self, dst: ValId, obj: ValId, deopt: u32) {
        let lbl_arr = self.buf.new_label();
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        self.load_gp(SCR0, obj);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, lbl_arr);
            a.mov32_rr(SCR0, SCR0);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR0, 1, 4);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_done);

            a.buf.bind(lbl_arr);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov32_rr(SCR2, SCR0);
            a.movzx_rm8_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.cmp32_ri(SCR1, CELL_ARRAY as i32);
            let lbl_ta = a.buf.new_label();
            a.jcc(Cc::Ne, lbl_ta);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_done);

            a.buf.bind(lbl_ta);
            a.cmp32_ri(SCR1, CELL_TYPED_ARRAY as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov_rm32_sib(SCR0, R_CAGE, SCR2, 1, 4);
            a.cvtsi2sd_r32(F_SCR0, SCR0);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowGetLength);
        self.emit_restore_alloc_caller_gprs();
        // @ref LLP 0032.003#2.1 — no getter has run on a retry.
        let retry = self.alloc_deopt_stub(deopt);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri64(SCR1, VAL_ETAG_EMPTY);
            a.cmp_rr(SCR0, SCR1);
            a.jcc(Cc::E, retry);
        }
        self.emit_check_vm_status_after_helper(deopt, Some(lbl_done));
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Compact shared-stub `GetById`/`GetGlobalById` (`5`-byte `call_rel(get_by_id_stub)` on the hot path,
    /// shrinking EVERY `GetById` site by ~260 B of hot L1i code!).
    /// `get_by_id_stub` inputs: `SCR0 = obj`, `SCR2 = ic * SIZE_PIC4`.
    /// Outputs: on hit, `SCR0 = val`, `SCR1 = 1`; on miss, `SCR1 = 0`.
    pub(super) fn emit_get_by_id(
        &mut self,
        dst: ValId,
        obj: Option<ValId>,
        atom: u16,
        ic: u8,
        getter_meta: Option<(u8, u32, u32)>,
        deopt: u32,
    ) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        if let Some(ov) = obj {
            self.load_gp(SCR0, ov);
            #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
            {
                self.lookup_method(dst, ov, lbl_done);
                self.cached_method_value(dst, ov, ic, lbl_done);
            }
        } else {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
        }
        // Inline 1st-entry `Pic4` hit-path (`LLP 0032.002` §2.3) for `C_PIC_OWN_INLINE` on `CELL_OBJECT`
        // with mandatory `slot < inline_cap` check & exact `STAG_{OBJECT=0,STRING=1,SMI=4}` inline unpack!
        let lbl_stub = self.buf.new_label();
        if !self.cached_pair(ic, super::x86_64_slots::PairAccess::Read(lbl_stub), lbl_done) && !self.cached_own_read(dst, lbl_stub, lbl_done) {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR2, SCR0);
            a.mov_ri64(SCR1, VAL_PTAG_MASK);
            a.and_rr(SCR2, SCR1);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.cmp_rr(SCR2, SCR1);
            a.jcc(Cc::Ne, lbl_stub);
            a.mov32_rr(SCR2, SCR0); // obj_off
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0); // obj_meta
            a.mov32_rr(SCR3, SCR1);
            a.and32_ri(SCR3, 0xFF);
            a.cmp32_ri(SCR3, CELL_OBJECT as i32);
            a.jcc(Cc::Ne, lbl_stub);
            a.mov_rm64(Gpr::Rdi, Gpr::Rbp, OFF_FM_PTR);
            a.mov_rm64(Gpr::Rdi, Gpr::Rdi, FM_OFF_ICS as i32);
            let pic_off = (ic as i32) * (SIZE_PIC4 as i32);
            a.mov_rm32(SCR3, Gpr::Rdi, pic_off + (PIC_OFF_SHAPE_ID as i32));
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 4); // obj_shape
            a.cmp32_rr(SCR3, SCR1);
            a.jcc(Cc::Ne, lbl_stub);
            a.mov_rm32(SCR3, Gpr::Rdi, pic_off + (PIC_OFF_KIND_EPOCH as i32));
            a.and32_ri(SCR3, 0xFF);
            a.cmp32_ri(SCR3, C_PIC_OWN_INLINE as i32);
            a.jcc(Cc::Ne, lbl_stub);
            a.mov_rm32(SCR3, Gpr::Rdi, pic_off + (PIC_OFF_SLOT as i32)); // slot
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.shr32_imm(SCR1, 16); // inline_cap
            a.cmp32_rr(SCR3, SCR1); // MANDATORY `slot < inline_cap` check!
            a.jcc(Cc::Ae, lbl_stub);
            a.lea_sib(SCR2, R_CAGE, SCR2, 1, OBJ_OFF_SLOTS as i32);
            a.mov_rm32_sib(SCR2, SCR2, SCR3, 4, 0); // sv (preserve `SCR0 = obj` until tag matches!)
            a.cmp32_ri(SCR2, SV_EMPTY_BITS as i32);
            a.jcc(Cc::E, lbl_stub);
            a.mov32_rr(SCR1, SCR2);
            a.and32_ri(SCR1, SV_TAG_MASK);
            let lbl_not_obj = a.buf.new_label();
            a.test32_rr(SCR1, SCR1); // STAG_OBJECT == 0
            a.jcc(Cc::Ne, lbl_not_obj);
            a.mov32_rr(SCR0, SCR2);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
            a.jmp(lbl_done);
            a.buf.bind(lbl_not_obj);
            let lbl_not_smi = a.buf.new_label();
            a.cmp32_ri(SCR1, SV_TAG_SMI as i32); // STAG_SMI == 4
            a.jcc(Cc::Ne, lbl_not_smi);
            a.sar32_imm(SCR2, 3);
            a.cvtsi2sd_r32(F_SCR0, SCR2);
            a.movq_gpr_xmm(SCR0, F_SCR0);
            a.jmp(lbl_done);
            a.buf.bind(lbl_not_smi);
            a.cmp32_ri(SCR1, SV_TAG_STRING as i32); // STAG_STRING == 1
            a.jcc(Cc::Ne, lbl_stub);
            a.mov32_rr(SCR0, SCR2);
            a.and32_ri(SCR0, !7u32);
            a.mov_ri64(SCR1, VAL_PTAG_STRING);
            a.or_rr(SCR0, SCR1);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_stub);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri32(SCR2, (ic as i32) * (SIZE_PIC4 as i32));
            a.mov_ri32(Gpr::Rdi, atom as i32);
        }
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::GetById, SCR1);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, lbl_done);
        }

        // Cold slow path in `farcode`: delegate to VM-wide `JitStubId::GetByIdSlow` (~25 B vs ~240 B!).
        self.buf.bind(lbl_slow);
        if let Some(ov) = obj {
            self.load_gp(SCR0, ov);
            self.emit_proxy_get_exit(deopt);
        } else {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR0, R_VM, VM_OFF_GLOBAL_OBJ as i32);
            a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
            a.or_rr(SCR0, SCR1);
        }
        let pic_off = (ic as u32) * (SIZE_PIC4 as u32);
        let packed_ai = (atom as u32) | (pic_off << 16);
        let (packed_pc, packed_dst) = if let Some((dst_bc_reg, bc_pc, post_pc)) = getter_meta {
            (bc_pc | ((post_pc - bc_pc) << 24), dst_bc_reg as u32)
        } else {
            (0u32, 0x100u32)
        };
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_ri32(Gpr::Rdi, packed_ai as i32);
            a.mov_ri32(Gpr::Rsi, packed_pc as i32);
            a.mov_ri32(Gpr::Rdx, packed_dst as i32);
        }
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::GetByIdSlow, SCR1);
        if self.uses_ta_cache {
            let mut a = X64Asm::new(&mut self.buf);
            a.xor32_rr(SCR1, SCR1);
            for k in 0..4 {
                a.mov_mr32(Gpr::Rbp, OFF_TA_CACHE_0 - k * 24, SCR1);
            }
        }
        if let Some((dst_bc_reg, bc_pc, _)) = getter_meta {
            self.emit_check_vm_status_after_helper_ex(deopt, Some(dst_bc_reg), Some(bc_pc), Some(lbl_done));
        } else {
            self.emit_check_vm_status_after_helper(deopt, Some(lbl_done));
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    /// Compact shared-stub `PutById` (`5`-byte `call_rel(put_by_id_stub)` on the hot path!).
    /// `put_by_id_stub` inputs: `SCR0 = obj`, `SCR3 = val`, `SCR2 = ic * SIZE_PIC4`.
    /// Outputs: `SCR1 = 1` on inline hit (nursery fast-write or write-barrier done!), `SCR1 = 0` on miss.
    pub(super) fn emit_put_by_id(&mut self, obj: ValId, val: ValId, atom: u16, ic: u8, deopt: u32) {
        let done = self.buf.new_label();
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        self.try_record_add(obj, val, ic, done);
        #[cfg(all(unix, feature = "jit", target_arch = "x86_64"))]
        self.returned_smi_add(obj, val, atom, ic, deopt, done);
        self.ordinary_put(obj, val, atom, ic, deopt, done);
    }

    pub(super) fn ordinary_put(&mut self, obj: ValId, val: ValId, atom: u16, ic: u8, deopt: u32, lbl_done: super::Label) {
        let lbl_slow = self.buf.new_label();
        let pic_off = (ic as i32) * (SIZE_PIC4 as i32);
        self.load_gp(SCR0, obj);
        self.load_gp(SCR3, val);
        self.cached_pair(ic, super::x86_64_slots::PairAccess::Write, lbl_done);
        X64Asm::new(&mut self.buf).mov_ri32(SCR2, pic_off);
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::PutById, SCR1);
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
        }

        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, obj);
        self.load_gp(SCR3, val);
        let packed_ai = (atom as u32) | ((pic_off as u32) << 16);
        X64Asm::new(&mut self.buf).mov_ri32(Gpr::Rdi, packed_ai as i32);
        self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::PutByIdSlow, SCR1);
        // Dispatch at the original write. Only a loop entry needs retirement.
        let retry = if self.hir.entry_bc_pc == 0 {
            self.alloc_deopt_stub_with_reason(deopt, ibex_vm::jit_exit::JIT_EXIT_REASON_COLD_OP)
        } else {
            self.alloc_deopt_stub(deopt)
        };
        let mut a = X64Asm::new(&mut self.buf);
        a.test32_rr(SCR1, SCR1);
        a.jcc(Cc::Ne, retry);
        a.jmp(lbl_done);
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
    }

    /// Fast inline nursery bump for `NewObjectWithBuffer(tid)` matching `inline_new_object_buf_fast`
    /// (`dispatch_abi.h:1367`). Slow path (unready template, `gc_stress`, or nursery full) lives in
    /// `farcode` and calls `ibex_slow_new_object_buf(vm, tid)`.
    pub(super) fn emit_alloc_obj_buf(&mut self, dst: ValId, tid: u16, deopt: u32) {
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        let dlbl = self.alloc_deopt_stub(deopt);
        {
            let mut a = X64Asm::new(&mut self.buf);
            allocate_from_template(&mut a, tid, lbl_slow);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_ri32(Gpr::Rsi, tid as i32);
        }
        self.emit_call_helper(JitHelperId::SlowNewObjectBuf);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
        self.store_gp(dst, SCR0);
    }

    pub(super) fn emit_alloc_helper(&mut self, dst: ValId, arg_u32: u32, helper: JitHelperId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdi, R_VM);
            a.mov_ri32(Gpr::Rsi, arg_u32 as i32);
        }
        self.emit_call_helper(helper);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR1, R_VM, VM_OFF_STATUS as i32);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::Ne, dlbl);
        }
        self.store_gp(dst, Gpr::Rax);
    }

    /// Store the tagged value in SCR0 through a validated cell offset in SCR2.
    pub(super) fn emit_store_cell(&mut self, cell: ValId, val: ValId, deopt: u32) {
        let dlbl = self.alloc_deopt_stub(deopt);
        let lbl_slow = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        if let crate::lir::Loc::RematUpval(uv_idx) = self.lir.val_loc[cell.0 as usize] {
            self.load_gp(SCR0, val);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32(SCR2, R_FP, FP_OFF_CLOSURE as i32);
            a.mov_rm32_sib(
                SCR2,
                R_CAGE,
                SCR2,
                1,
                (CL_OFF_UPVALS + (uv_idx as usize) * 4) as i32,
            );
            a.mov32_rr(SCR1, SCR2);
            a.and32_ri(SCR1, SV_TAG_MASK);
            a.cmp32_ri(SCR1, SV_TAG_CELL as i32);
            a.jcc(Cc::Ne, lbl_slow);
            a.and32_ri(SCR2, !7u32);
        } else {
            self.load_gp(SCR2, cell);
            self.load_gp(SCR0, val);
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rr(SCR1, SCR2);
            a.mov_ri64(SCR3, VAL_PTAG_MASK);
            a.and_rr(SCR1, SCR3);
            a.mov_ri64(SCR3, VAL_PTAG_CELL);
            a.cmp_rr(SCR1, SCR3);
            a.jcc(Cc::Ne, lbl_slow);
            a.mov32_rr(SCR2, SCR2);
        }
        let object = self.hir.inst(val).op.creates_object();
        if object {
            // @ref LLP 0032.001#2.3 — object offsets already have STAG_OBJECT.
            // A nursery or remembered cell needs no further write barrier.
            // Send all other stores through the usual barrier before returning.
            const { assert!(SV_TAG_OBJECT == 0) }
            let store = self.buf.new_label();
            let barrier = self.buf.new_label();
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_rm32_sib(SCR1, R_CAGE, SCR2, 1, 0);
            a.test32_ri(SCR1, ibex_heap::FLAG_REMEMBERED);
            a.jcc(Cc::Ne, store);
            a.mov32_rr(SCR1, SCR2);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_START as i32);
            a.sub32_rr(SCR1, SCR3);
            a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_SIZE as i32);
            a.cmp32_rr(SCR1, SCR3);
            a.jcc(Cc::Ae, barrier);
            a.buf.bind(store);
            a.mov_mr32_sib(R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32, SCR0);
            a.buf.set_section(Section::Far);
            a.buf.bind(barrier);
        }
        if matches!(self.hir.inst(val).op, HirOp::BoxF64(_))
            && std::env::var_os("IBEX_JIT_NO_NUMERIC_CELLS").is_none()
        {
            // @ref LLP 0032.001#2.3 — a packed integer has no pointer to trace.
            let mut a = X64Asm::new(&mut self.buf);
            let boxed = std::env::var_os("IBEX_JIT_NO_CELL_BOX").is_none().then(|| a.buf.new_label());
            super::x86_64_vm_stubs::pack_number(&mut a, SCR3, boxed.unwrap_or(lbl_slow));
            a.mov_mr32_sib(R_CAGE, SCR2, 1, UPVAL_OFF_VALUE as i32, SCR3);
            // @ref LLP 0032.001#2.3 — only the checked cell can take this edge.
            if let Some(label) = boxed {
                a.buf.set_section(Section::Far);
                a.buf.bind(label);
                self.box_number(super::x86_64_slots::BoxTarget::CheckedStorage(UPVAL_OFF_VALUE as i32), lbl_done);
            }
        } else {
            self.emit_call_vm_stub(ibex_vm::jit_rt::JitStubId::StoreCell, SCR1);
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(SCR1, SCR1);
            a.jcc(Cc::E, lbl_slow);
            if object {
                a.jmp(lbl_done);
            }
        }
        self.buf.set_section(Section::Far);
        self.buf.bind(lbl_slow);
        self.load_gp(SCR0, cell);
        self.load_gp(SCR2, val);
        self.emit_save_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.mov_mr64(R_VM, VM_OFF_FP as i32, R_FP);
            a.mov_rr(Gpr::Rdx, SCR2);
            a.mov_rr(Gpr::Rsi, SCR0);
            a.mov_rr(Gpr::Rdi, R_VM);
        }
        self.emit_call_helper(JitHelperId::SlowStoreCell);
        self.emit_restore_alloc_caller_gprs();
        {
            let mut a = X64Asm::new(&mut self.buf);
            a.test32_rr(Gpr::Rax, Gpr::Rax);
            a.jcc(Cc::Ne, dlbl);
            a.jmp(lbl_done);
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
    }
}

// @ref LLP 0032.002#2.4 — no allocation on a failed template or nursery guard.
pub(super) fn allocate_from_template(a: &mut X64Asm<'_>, tid: u16, lbl_slow: super::Label) {
    allocate_record_template(a, tid, lbl_slow, false);
}

// @ref LLP 0032.003#2.3 — the pair path allocates only the two verified
// slots. Both paths initialize every live field before a possible exit.
pub(super) fn allocate_record_template(a: &mut X64Asm<'_>, tid: u16, lbl_slow: super::Label, pair: bool) {
    a.movzx_rm8(SCR0, R_VM, VM_OFF_GC_STRESS as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::Ne, lbl_slow);
    a.mov_rm64(SCR2, R_VM, VM_OFF_OBJ_TMPLS as i32);
    a.add_ri32(SCR2, i32::from(tid) * SIZE_OBJ_TMPL as i32);
    a.mov_rm32(SCR0, SCR2, OTMPL_OFF_READY as i32);
    a.test32_rr(SCR0, SCR0);
    a.jcc(Cc::E, lbl_slow);
    a.mov_rm32(SCR0, R_VM, VM_OFF_NURSERY_PTR as i32);
    if pair {
        const COUNT: i32 = core::mem::offset_of!(ibex_vm::abi::ObjTmplEntry, slot_count) as i32;
        a.movzx_rm16(SCR1, SCR2, COUNT);
        a.cmp32_ri(SCR1, 2);
        a.jcc(Cc::Ne, lbl_slow);
        a.lea(SCR1, SCR0, ibex_heap::object_size(2) as i32);
    } else {
        a.mov_rm32(SCR1, SCR2, OTMPL_OFF_ALLOC_BYTES as i32);
        a.add_rr(SCR1, SCR0);
    }
    a.mov_rm32(SCR3, R_VM, VM_OFF_NURSERY_END as i32);
    a.cmp_rr(SCR1, SCR3);
    a.jcc(Cc::A, lbl_slow);
    a.mov_mr32(R_VM, VM_OFF_NURSERY_PTR as i32, SCR1);
    a.lea_sib(SCR3, R_CAGE, SCR0, 1, 0);
    if pair {
        a.mov_ri32(SCR1, i32::from(CELL_OBJECT) | (2 << 16));
    } else {
        a.movzx_rm16(Gpr::Rdi, SCR2, OTMPL_OFF_INLINE_CAP as i32);
        a.mov32_rr(SCR1, Gpr::Rdi);
        a.shl32_imm(SCR1, 16);
        a.add_ri32(SCR1, CELL_OBJECT as i32);
    }
    a.mov_mr32(SCR3, 0, SCR1);
    a.mov_rm32(SCR1, SCR2, OTMPL_OFF_SHAPE_ID as i32);
    a.mov_mr32(SCR3, 4, SCR1);
    a.xor32_rr(SCR1, SCR1);
    a.mov_mr32(SCR3, OBJ_OFF_OVERFLOW as i32, SCR1);
    a.mov_rm32(SCR1, R_VM, VM_OFF_OBJECT_PROTO as i32);
    a.mov_mr32(SCR3, OBJ_OFF_PROTO as i32, SCR1);
    a.mov_rm64(SCR2, SCR2, OTMPL_OFF_SLOTS as i32);
    if pair {
        a.mov_rm64(SCR1, SCR2, 0);
        a.mov_mr64(SCR3, OBJ_OFF_SLOTS as i32, SCR1);
        a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
        a.or_rr(SCR0, SCR1);
        return;
    }
    // Ordinary literals copy the full template capacity, commonly four slots.
    let lbl_loop_check = a.buf.new_label();
    let lbl_finish_tag = a.buf.new_label();
    a.cmp32_ri(Gpr::Rdi, 4);
    a.jcc(Cc::Ne, lbl_loop_check);
    a.mov_rm64(SCR1, SCR2, 0);
    a.mov_mr64(SCR3, OBJ_OFF_SLOTS as i32, SCR1);
    a.mov_rm64(SCR1, SCR2, 8);
    a.mov_mr64(SCR3, (OBJ_OFF_SLOTS + 8) as i32, SCR1);
    a.jmp(lbl_finish_tag);

    a.buf.bind(lbl_loop_check);
    a.test32_rr(Gpr::Rdi, Gpr::Rdi);
    a.jcc(Cc::E, lbl_finish_tag);
    let lbl_copy = a.buf.new_label();
    a.buf.bind(lbl_copy);
    a.sub_ri32(Gpr::Rdi, 1);
    a.mov_rm32_sib(SCR1, SCR2, Gpr::Rdi, 4, 0);
    a.mov_mr32_sib(SCR3, Gpr::Rdi, 4, OBJ_OFF_SLOTS as i32, SCR1);
    a.test32_rr(Gpr::Rdi, Gpr::Rdi);
    a.jcc(Cc::Ne, lbl_copy);

    a.buf.bind(lbl_finish_tag);
    a.mov_ri64(SCR1, VAL_PTAG_OBJECT);
    a.or_rr(SCR0, SCR1);
}
