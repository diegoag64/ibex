//! @ref LLP 0032.003#2.2 — checked numeric array updates. The low bit
//! distinguishes a small-value backing from a packed double backing.
use super::*;
use ibex_heap::ElementsKind;
use ibex_value::{SMI_MAX, SMI_MIN};

impl Arm64Emitter<'_> {
    pub(super) fn numeric_storage(&mut self, dst: ValId, arr: ValId, writable: bool, deopt: u32) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_gp(9, arr);
        let mut a = Arm64Asm::new(&mut self.buf);
        a.mov_imm64(10, VAL_PTAG_MASK);
        a.and_x(11, 9, 10);
        a.mov_imm64(10, VAL_PTAG_OBJECT);
        a.cmp_x(11, 10);
        a.b_cond(ArmCond::Ne, miss);
        a.mov_w(9, 9);
        a.add_x(9, X_CAGE, 9);
        checked_backing(&mut a, writable, miss);
        a.cmp_w_imm(10, 0);
        a.cset_w(10, ArmCond::Ne);
        a.add_x(9, 11, 10);
        self.store_gp(dst, 9);
    }

    pub(super) fn unsigned_int(
        &mut self,
        dst: ValId,
        val: ValId,
        max: i32,
        truncate: bool,
        deopt: u32,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        self.load_fp(0, val);
        checked_unsigned(&mut Arm64Asm::new(&mut self.buf), max, truncate, miss);
        self.store_gp(dst, 9);
    }

    pub(super) fn numeric_element(
        &mut self,
        v: ValId,
        arr: ValId,
        idx: ValId,
        deopt: u32,
        write: bool,
    ) {
        let miss = self.alloc_deopt_stub(deopt);
        let integer = !write && self.hir.val_ty(v).repr == Repr::I32;
        self.load_gp(11, arr);
        self.load_gp(12, idx);
        if write {
            debug_assert!(matches!(
                self.hir.inst(arr).op,
                HirOp::GuardNumericStorage { writable: true, .. }
            ));
            self.load_gp(9, v);
        }
        let mut a = Arm64Asm::new(&mut self.buf);
        let double = a.buf.new_label();
        let done = a.buf.new_label();
        a.mov_w(12, 12);
        a.mov_imm64(10, 1);
        a.and_x(10, 11, 10);
        a.sub_x(11, 11, 10);
        a.ldr_w(13, 11, SVA_OFF_LEN as u32);
        a.cmp_w(12, 13);
        a.b_cond(ArmCond::Cs, miss);
        a.cbz_w(10, double);
        a.add_x_lsl(11, 11, 12, 2);
        if write {
            // A checked read of this exact slot dominates the store. Only
            // an in-range SMI can replace it without a write barrier.
            a.mov_imm64(10, (-SMI_MIN) as u64);
            a.add_w(10, 9, 10);
            a.mov_imm64(13, (SMI_MAX - SMI_MIN) as u64);
            a.cmp_w(10, 13);
            a.b_cond(ArmCond::Hi, miss);
            a.lsl_w_imm(9, 9, 3);
            a.add_x_imm(9, 9, SV_TAG_SMI);
            a.str_w(9, 11, SVA_OFF_DATA as u32);
        } else {
            a.ldr_w(9, 11, SVA_OFF_DATA as u32);
            a.mov_imm64(10, u64::from(SV_TAG_MASK));
            a.and_w(10, 9, 10);
            a.cmp_w_imm(10, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, miss);
            a.asr_w_imm(9, 9, 3);
            if integer {
                a.cmp_w_imm(9, 0);
                a.b_cond(ArmCond::Lt, miss);
            } else {
                a.scvtf_d_w(0, 9);
            }
        }
        a.b(done);
        a.buf.bind(double);
        a.add_x_lsl(11, 11, 12, 3);
        if write {
            a.scvtf_d_w(0, 9);
            a.str_d(0, 11, DA_OFF_DATA as u32);
        } else {
            a.ldr_d(0, 11, DA_OFF_DATA as u32);
            if integer {
                checked_unsigned(&mut a, SMI_MAX, false, miss);
            }
        }
        a.buf.bind(done);
        if integer {
            self.store_gp(v, 9);
        } else if !write {
            self.store_fp(v, 0);
        }
    }
}

// Input d0, output x9. Only a value consumed by ToInt32 can truncate.
// FCVTZS converts NaN to zero, so check unordered inputs explicitly.
fn checked_unsigned(a: &mut Arm64Asm<'_>, max: i32, truncate: bool, miss: Label) {
    a.fcvtzs_x_d(9, 0);
    if truncate {
        a.fcmp_d(0, 0);
        a.b_cond(ArmCond::Vs, miss);
    } else {
        a.scvtf_d_w(1, 9);
        a.fmov_x_d(10, 0);
        a.fmov_x_d(11, 1);
        a.cmp_x(10, 11);
        a.b_cond(ArmCond::Ne, miss);
    }
    a.mov_imm64(10, max as u64);
    a.cmp_x(9, 10);
    a.b_cond(ArmCond::Hi, miss);
}

// x9 addresses the candidate array. Return the checked storage kind
// in w10, the backing in x11 and the initialized length in w12.
pub(super) fn checked_backing(a: &mut Arm64Asm<'_>, writable: bool, miss: Label) {
    a.ldr_w(10, 9, 0);
    let flags = C_FLAG_ARRAY_HAS_INDEX_PROPS | if writable { C_FLAG_FROZEN } else { 0 };
    a.mov_imm64(11, u64::from(0xff | flags));
    a.and_w(11, 10, 11);
    a.cmp_w_imm(11, u32::from(CELL_ARRAY));
    a.b_cond(ArmCond::Ne, miss);
    const {
        assert!(ElementsKind::PackedDouble as u32 == 0);
        assert!(ElementsKind::PackedValues as u32 == 1);
        assert!(ElementsKind::HoleyValues as u32 == 2);
        assert!(DA_OFF_LEN == SVA_OFF_LEN);
    }
    a.lsr_w_imm(10, 10, 16);
    a.cmp_w_imm(10, ElementsKind::HoleyValues as u32);
    a.b_cond(ArmCond::Hi, miss);
    a.ldr_w(11, 9, ARR_OFF_STORAGE as u32);
    a.cbz_w(11, miss);
    a.add_x(11, X_CAGE, 11);
    // Only initialized slots are accessible. The sign bit must be clear
    // so an in-bounds index can advance without overflowing an i32.
    a.ldr_w(12, 11, SVA_OFF_LEN as u32);
    a.ldr_w(13, 9, 4);
    a.cmp_w_imm(12, 0);
    a.b_cond(ArmCond::Lt, miss);
    a.cmp_w(12, 13);
    a.b_cond(ArmCond::Hi, miss);
}
