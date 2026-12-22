//! Split AArch64 (ARM64) instruction encoder (`arch/aarch64_enc.rs`), keeping `arch/aarch64.rs`
//! cleanly under the 1,500-line structural cap (`rules/RULES.md`).

use super::{CodeBuf, FixupKind, Label};

pub(super) const X_VM: u32 = 19;
pub(super) const X_FP: u32 = 20;
pub(super) const X_CAGE: u32 = 21;
pub(super) const X_ROOTS: u32 = 22;
pub(super) const X_OUT: u32 = 23;
pub(super) const X_FP_REGS: u32 = 14;
pub(super) const X_SCR0: u32 = 9;
pub(super) const X_SCR1: u32 = 10;
pub(super) const X_SCR2: u32 = 11;
pub(super) const X_SCR3: u32 = 12;
pub(super) const X_TMP: u32 = 13;
pub(super) const X_ZR: u32 = 31;
pub(super) const X_SP: u32 = 31;
pub(super) const X_FP_REG: u32 = 29;
pub(super) const X_LR: u32 = 30;

pub(super) const ALLOC_GP: [u32; 5] = [24, 25, 26, 27, 28];
pub(super) const ALLOC_FP: [u32; 6] = [8, 9, 10, 11, 12, 13];
pub(super) const D_SCR0: u32 = 0;
pub(super) const D_SCR1: u32 = 1;

#[derive(Copy, Clone, Debug)]
#[repr(u32)]
pub enum ArmCond {
    Eq = 0x0,
    Ne = 0x1,
    Cs = 0x2, // unsigned >=
    Cc = 0x3, // unsigned <
    Vs = 0x6, // unordered NaN
    Vc = 0x7, // ordered
    Hi = 0x8, // unsigned >
    Ls = 0x9, // unsigned <=
    Ge = 0xA, // signed >=
    Lt = 0xB, // signed <
    Gt = 0xC, // signed >
    Le = 0xD, // signed <=
}

pub(super) enum RegPair {
    Gp(u32, u32),
    Fp(u32, u32),
}

impl RegPair {
    // STP [sp, #imm]. The signed offset counts eight-byte words.
    fn stack_store(self, offset: u32) -> u32 {
        debug_assert!(offset <= 504 && offset.is_multiple_of(8));
        let (op, x, y) = match self {
            Self::Gp(x, y) => (0xa900_0000, x, y),
            Self::Fp(x, y) => (0x6d00_0000, x, y),
        };
        op | ((offset / 8) << 15) | (y << 10) | (X_SP << 5) | x
    }
}

pub struct Arm64Asm<'a> {
    pub buf: &'a mut CodeBuf,
}

impl<'a> Arm64Asm<'a> {
    pub fn new(buf: &'a mut CodeBuf) -> Self {
        Self { buf }
    }

    #[inline]
    fn ins(&mut self, word: u32) {
        self.buf.emit_u32(word);
    }

    // SCR0 comes from a 32-bit load, so bits 32..47 are already clear.
    pub(super) fn unpack_sv(&mut self, miss: Option<Label>) {
        use super::Section;
        use crate::abi::*;
        let lbl_far = self.buf.new_label();
        // @ref LLP 0032.001#2.3 — the low tag selects the high pointer bits.
        const {
            assert!(SV_TAG_MASK == 7 && SV_TAG_OBJECT == 0 && SV_TAG_STRING == 1);
            assert!(VAL_PTAG_OBJECT == (!0u64 << 49));
            assert!(VAL_PTAG_STRING == (!1u64 << 49));
        }
        let non_pointer = self.buf.new_label();
        let non_object = self.buf.new_label();
        let lbl_done = self.buf.new_label();
        {
            let a = &mut *self;
            a.and_w_low_three(X_SCR1, X_SCR0);
            a.cbnz_w(X_SCR1, non_object);
            a.movk_x(X_SCR0, (VAL_PTAG_OBJECT >> 48) as u16, 48);

            a.buf.set_section(Section::Far);
            a.buf.bind(non_object);
            // Checked reads defer holes, BigInts, symbols and host capabilities.
            // None can be an object. Reuse the tag that sent us here.
            if let Some(miss) = miss {
                const { assert!(SV_EMPTY_BITS & SV_TAG_MASK != SV_TAG_OBJECT) }
                a.cmp_w_imm(X_SCR0, SV_EMPTY_BITS);
                a.b_cond(ArmCond::Eq, miss);
                for tag in [ibex_value::value_core::STAG_BIGINT, SV_TAG_SYM_OR_CAP] {
                    a.cmp_w_imm(X_SCR1, tag);
                    a.b_cond(ArmCond::Eq, miss);
                }
            }
            a.cmp_w_imm(X_SCR1, SV_TAG_STRING);
            a.b_cond(ArmCond::Ne, non_pointer);
            a.eor_w(X_SCR0, X_SCR0, X_SCR1);
            a.movk_x(X_SCR0, (VAL_PTAG_STRING >> 48) as u16, 48);
            a.b(lbl_done);
            a.buf.bind(non_pointer);
            a.cmp_w_imm(X_SCR1, SV_TAG_SMI);
            a.b_cond(ArmCond::Ne, lbl_far);
            a.asr_w_imm(X_SCR0, X_SCR0, 3);
            a.scvtf_d_w(D_SCR0, X_SCR0);
            a.fmov_x_d(X_SCR0, D_SCR0);
            a.b(lbl_done);

            a.buf.bind(lbl_far);
            let lbl_not_bd = a.buf.new_label();
            let lbl_imm = a.buf.new_label();
            a.cmp_w_imm(X_SCR1, SV_TAG_BOXED_DOUBLE);
            a.b_cond(ArmCond::Ne, lbl_not_bd);
            a.mov_imm64(X_SCR2, (!7u32) as u64);
            a.and_w(X_SCR0, X_SCR0, X_SCR2);
            a.add_x(X_SCR0, X_CAGE, X_SCR0);
            a.ldr_x(X_SCR0, X_SCR0, BD_OFF_VAL as u32);
            a.b(lbl_done);

            a.buf.bind(lbl_not_bd);
            a.cmp_w_imm(X_SCR1, SV_TAG_IMMEDIATE);
            a.b_cond(ArmCond::Eq, lbl_imm);
            // @ref LLP 0001#31-value-representation-64-bit-register-value-32-bit-heap-smallvalue — retain the exact tag across a slot copy.
            let symbol_or_cap = a.buf.new_label();
            let pointer = a.buf.new_label();
            a.cmp_w_imm(X_SCR1, SV_TAG_SYM_OR_CAP);
            a.b_cond(ArmCond::Eq, symbol_or_cap);
            a.mov_imm64(X_SCR2, (!7u32) as u64);
            a.and_w(X_SCR0, X_SCR0, X_SCR2);
            a.mov_imm64(X_SCR2, VAL_PTAG_CELL);
            a.cmp_w_imm(X_SCR1, SV_TAG_CELL);
            a.b_cond(ArmCond::Eq, pointer);
            a.mov_imm64(X_SCR2, VAL_PTAG_BIGINT);
            a.buf.bind(pointer);
            a.orr_x(X_SCR0, X_SCR0, X_SCR2);
            a.b(lbl_done);

            a.buf.bind(symbol_or_cap);
            // Bit 3 becomes bit 47 of the extended immediate tag.
            const { assert!(VAL_ETAG_SYMBOL | (1 << 47) == ibex_value::value_core::ETAG_HOST_CAP) }
            a.mov_imm64(X_SCR1, 8);
            a.and_w(X_SCR1, X_SCR0, X_SCR1);
            a.lsr_w_imm(X_SCR0, X_SCR0, 4);
            a.mov_imm64(X_SCR2, VAL_ETAG_SYMBOL);
            a.add_x_lsl(X_SCR2, X_SCR2, X_SCR1, 44);
            a.orr_x(X_SCR0, X_SCR0, X_SCR2);
            a.b(lbl_done);

            a.buf.bind(lbl_imm);
            a.lsr_w_imm(X_SCR0, X_SCR0, 3);
            let tags = [VAL_ETAG_UNDEFINED, VAL_ETAG_NULL, VAL_ETAG_FALSE, VAL_ETAG_TRUE];
            let labels = tags.map(|_| a.buf.new_label());
            for (i, label) in labels.into_iter().enumerate() {
                a.cmp_w_imm(X_SCR0, i as u32 + 1);
                a.b_cond(ArmCond::Eq, label);
            }
            a.mov_imm64(X_SCR0, VAL_ETAG_EMPTY);
            a.b(lbl_done);
            for (label, tag) in labels.into_iter().zip(tags) {
                a.buf.bind(label);
                a.mov_imm64(X_SCR0, tag);
                a.b(lbl_done);
            }
        }
        self.buf.set_section(Section::Hot);
        self.buf.bind(lbl_done);
    }

    pub fn ret(&mut self) {
        self.ins(0xD65F_03C0);
    }

    pub fn mov_x(&mut self, rd: u32, rm: u32) {
        if rd == rm {
            return;
        }
        // ORR Xd, XZR, Xm
        self.ins(0xAA00_03E0 | (rm << 16) | rd);
    }

    pub fn mov_w(&mut self, rd: u32, rm: u32) {
        // ORR Wd, WZR, Wm (zero-extends to 64-bit!)
        self.ins(0x2A00_03E0 | (rm << 16) | rd);
    }

    pub fn movz_x(&mut self, rd: u32, imm16: u16, shift: u32) {
        let hw = (shift / 16) & 3;
        self.ins(0xD280_0000 | (hw << 21) | ((imm16 as u32) << 5) | rd);
    }

    pub fn movk_x(&mut self, rd: u32, imm16: u16, shift: u32) {
        let hw = (shift / 16) & 3;
        self.ins(0xF280_0000 | (hw << 21) | ((imm16 as u32) << 5) | rd);
    }

    pub fn mov_imm64(&mut self, rd: u32, val: u64) {
        // @ref LLP 0029#3.3 — start at the lowest nonzero halfword so
        // a tag in bits 48..63 needs only MOVZ. Zero also needs one move.
        let first = (val.trailing_zeros() / 16).min(3);
        self.movz_x(rd, (val >> (first * 16)) as u16, first * 16);
        for half in first + 1..4 {
            let bits = (val >> (half * 16)) as u16;
            if bits != 0 {
                self.movk_x(rd, bits, half * 16);
            }
        }
    }

    pub fn add_x_imm(&mut self, rd: u32, rn: u32, imm12: u32) {
        debug_assert!(imm12 < 4096);
        self.ins(0x9100_0000 | (imm12 << 10) | (rn << 5) | rd);
    }

    pub fn add_x_offset(&mut self, dst: u32, base: u32, tmp: u32, offset: u32) {
        if offset < 4096 {
            self.add_x_imm(dst, base, offset);
        } else {
            debug_assert_ne!(base, tmp);
            self.mov_imm64(tmp, u64::from(offset));
            self.add_x(dst, base, tmp);
        }
    }

    pub fn sub_x_imm(&mut self, rd: u32, rn: u32, imm12: u32) {
        debug_assert!(imm12 < 4096);
        self.ins(0xD100_0000 | (imm12 << 10) | (rn << 5) | rd);
    }

    // ADD Xd, Xn, Wm, UXTW. Discard the high tag of a checked pointer.
    pub fn add_x_uxtw(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x8B20_4000 | (rm << 16) | (rn << 5) | rd);
    }

    // AND Wd, Wn, #7.
    pub fn and_w_low_three(&mut self, rd: u32, rn: u32) {
        self.ins(0x1200_0800 | (rn << 5) | rd);
    }

    pub fn add_x(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x8B00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn add_x_lsl(&mut self, rd: u32, rn: u32, rm: u32, shift: u32) {
        debug_assert!(shift < 64);
        self.ins(0x8B00_0000 | (rm << 16) | (shift << 10) | (rn << 5) | rd);
    }

    pub fn add_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x0B00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn adds_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x2B00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn sub_x(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0xCB00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn sub_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x4B00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn sub_w_imm(&mut self, rd: u32, rn: u32, imm12: u32) {
        debug_assert!(imm12 < 4096);
        self.ins(0x5100_0000 | (imm12 << 10) | (rn << 5) | rd);
    }

    pub fn madd_x(&mut self, rd: u32, rn: u32, rm: u32, ra: u32) {
        self.ins(0x9B00_0000 | (rm << 16) | (ra << 10) | (rn << 5) | rd);
    }

    pub fn udiv_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x1ac0_0800 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn smull(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x9B20_7C00 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn add_x_sxtw(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x8B20_C000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn cmp_x_sxtw(&mut self, rn: u32, rm: u32) {
        self.ins(0xEB20_C01F | (rm << 16) | (rn << 5));
    }

    pub fn mul_w(&mut self, rd: u32, rn: u32, rm: u32) {
        // MADD Wd, Wn, Wm, WZR
        self.ins(0x1B00_7C00 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn and_x(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x8A00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn orr_x(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0xAA00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn eor_x(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0xCA00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn and_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x0A00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn orr_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x2A00_0000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn eor_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.eor_w_lsl(rd, rn, rm, 0);
    }

    pub fn eor_w_lsl(&mut self, rd: u32, rn: u32, rm: u32, shift: u32) {
        assert!(shift < 32);
        self.ins(0x4A00_0000 | (rm << 16) | (shift << 10) | (rn << 5) | rd);
    }

    pub fn mvn_w(&mut self, rd: u32, rm: u32) {
        // ORN Wd, WZR, Wm
        self.ins(0x2A20_03E0 | (rm << 16) | rd);
    }

    pub fn lslv_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x1AC0_2000 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn asrv_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x1AC0_2800 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn lsrv_w(&mut self, rd: u32, rn: u32, rm: u32) {
        self.ins(0x1AC0_2400 | (rm << 16) | (rn << 5) | rd);
    }

    pub fn lsr_x_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        debug_assert!(shift < 64);
        // UBFM Xd, Xn, #shift, #63
        self.ins(0xD340_FC00 | (shift << 16) | (rn << 5) | rd);
    }

    pub fn lsr_w_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        debug_assert!(shift < 32);
        // UBFM Wd, Wn, #shift, #31
        self.ins(0x5300_7C00 | (shift << 16) | (rn << 5) | rd);
    }

    pub fn asr_w_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        debug_assert!(shift < 32);
        // SBFM Wd, Wn, #shift, #31
        self.ins(0x1300_7C00 | (shift << 16) | (rn << 5) | rd);
    }

    pub fn lsl_w_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        debug_assert!(shift > 0 && shift < 32);
        let immr = (32 - shift) & 31;
        let imms = 31 - shift;
        self.ins(0x5300_0000 | (immr << 16) | (imms << 10) | (rn << 5) | rd);
    }

    pub fn cmp_x(&mut self, rn: u32, rm: u32) {
        // SUBS XZR, Xn, Xm
        self.ins(0xEB00_001F | (rm << 16) | (rn << 5));
    }

    // TST Wn, #0x600. Rotate the two low bits right by 23.
    pub fn tst_write_flags(&mut self, rn: u32) {
        const { assert!(crate::abi::C_FLAG_FROZEN | ibex_heap::FLAG_IMMUTABLE_PROTO == 0x600) }
        self.ins(0x7217_041F | (rn << 5));
    }

    // @ref LLP 0032.001#2.1 — bias undefined to zero and null to bit 47.
    // TST Xtmp, #0xffff7fffffffffff checks every other bit, including the payload.
    pub fn test_nullish(&mut self, value: u32, tmp: u32) {
        use crate::abi::{VAL_ETAG_NULL, VAL_ETAG_UNDEFINED};
        const BIAS: u64 = VAL_ETAG_UNDEFINED.wrapping_neg();
        const {
            assert!(BIAS == 13 << 47);
            assert!(VAL_ETAG_NULL.wrapping_add(BIAS) == 1 << 47);
        }
        debug_assert_ne!(value, tmp);
        self.mov_imm64(tmp, BIAS >> 47);
        self.add_x_lsl(tmp, value, tmp, 47);
        self.ins(0xF250_F81F | (tmp << 5));
    }

    // TST Wn, #!(1 << bit). Rotate 31 contiguous ones until the
    // missing high bit reaches the requested position.
    pub fn tst_except_bit(&mut self, rn: u32, bit: u32) {
        debug_assert!(bit < 32);
        self.ins(0x7200_781f | ((31 - bit) << 16) | (rn << 5));
    }

    // ANDS WZR, Wn, Wm
    pub fn tst_w(&mut self, rn: u32, rm: u32) {
        self.ins(0x6A00_001F | (rm << 16) | (rn << 5));
    }

    pub fn ccmp_w(&mut self, rn: u32, rm: u32, nzcv: u32, cond: ArmCond) {
        assert!(nzcv < 16);
        self.ins(0x7A40_0000 | (rm << 16) | ((cond as u32) << 12) | (rn << 5) | nzcv);
    }

    pub fn cmp_w(&mut self, rn: u32, rm: u32) {
        // SUBS WZR, Wn, Wm
        self.ins(0x6B00_001F | (rm << 16) | (rn << 5));
    }

    pub fn cmp_w_const(&mut self, rn: u32, tmp: u32, n: u32) {
        if n < 4096 {
            self.cmp_w_imm(rn, n);
        } else {
            self.mov_imm64(tmp, u64::from(n));
            self.cmp_w(rn, tmp);
        }
    }

    pub fn subs_w_imm(&mut self, rd: u32, rn: u32, imm12: u32) {
        debug_assert!(imm12 < 4096);
        self.ins(0x7100_0000 | (imm12 << 10) | (rn << 5) | rd);
    }

    // @ref LLP 0032.001#2.3 — test equality with a negative high halfword.
    pub fn cmp_pointer_tag(&mut self, rn: u32, tmp: u32, tag: u64) {
        const { assert!(crate::abi::VAL_PTAG_MASK == 0xffff << 48) }
        let magnitude = (tag.wrapping_neg() >> 48) as u32;
        debug_assert!(tag << 16 == 0 && (1..4096).contains(&magnitude));
        // ASR Xtmp, Xn, #48 then CMN Wtmp, #magnitude. Only Z is consumed.
        self.ins(0x9370_FC00 | (rn << 5) | tmp);
        self.ins(0x3100_001F | (magnitude << 10) | (tmp << 5));
    }

    // @ref LLP 0032.001#2.3 — a successful check leaves the address in X_SCR2.
    pub(super) fn guard_shape(
        &mut self,
        shape: u32,
        min: u16,
        exact: Option<u32>,
        global: bool,
        miss: Label,
    ) {
        use crate::abi::{CELL_OBJECT, VAL_PTAG_OBJECT};
        // LoadGlobal supplies the tag. The live cell and its layout still need checking.
        if !global {
            self.cmp_pointer_tag(X_SCR0, X_SCR2, VAL_PTAG_OBJECT);
            self.b_cond(ArmCond::Ne, miss);
        }
        self.add_x_uxtw(X_SCR2, X_CAGE, X_SCR0);
        // @ref LLP 0032.001#2.3 — check kind and shape together. An
        // exact layout includes the capacity in the same equality.
        if exact.is_some_and(|cap| cap < u32::from(min) || cap > u32::from(u16::MAX)) {
            self.b(miss);
            return;
        }
        let expected = (u64::from(shape) << 32)
            | (u64::from(exact.unwrap_or(0)) << 16)
            | u64::from(CELL_OBJECT);
        self.ldr_x(X_SCR1, X_SCR2, 0);
        self.mov_imm64(X_SCR3, expected);
        self.eor_x(X_SCR1, X_SCR1, X_SCR3);
        if exact.is_some() {
            self.ins(0xF270_DC1F | (X_SCR1 << 5)); // TST Xn, #0xffffffffffff00ff
            self.b_cond(ArmCond::Ne, miss);
            return;
        }
        self.ins(0xF260_9C1F | (X_SCR1 << 5)); // TST Xn, #0xffffffff000000ff
        if min == 0 {
            self.b_cond(ArmCond::Ne, miss);
        } else {
            // XOR left the live capacity in bits 16..31. Flags below
            // it cannot satisfy a larger bound. A mismatch clears C.
            self.movz_x(X_SCR3, min, 16);
            self.ccmp_w(X_SCR1, X_SCR3, 0, ArmCond::Eq);
            self.b_cond(ArmCond::Cc, miss);
        }
    }

    pub fn cmp_w_imm(&mut self, rn: u32, imm12: u32) {
        self.subs_w_imm(X_ZR, rn, imm12);
    }

    pub fn csel_w(&mut self, rd: u32, rn: u32, rm: u32, cond: ArmCond) {
        self.ins(0x1A80_0000 | (rm << 16) | ((cond as u32) << 12) | (rn << 5) | rd);
    }

    pub fn cset_w(&mut self, rd: u32, cond: ArmCond) {
        // CSINC Wd, WZR, WZR, invert(cond)
        let inv = (cond as u32) ^ 1;
        self.ins(0x1A9F_07E0 | (inv << 12) | rd);
    }

    /// Unsigned offset loads/stores (`off` must be a multiple of access width and `< 4096 * width`).
    pub fn ldr_x(&mut self, rt: u32, rn: u32, byte_off: u32) {
        if byte_off < 32768 && (byte_off & 7) == 0 {
            self.ins(0xF940_0000 | ((byte_off >> 3) << 10) | (rn << 5) | rt);
        } else {
            self.mov_imm64(X_TMP, byte_off as u64);
            self.add_x(X_TMP, rn, X_TMP);
            self.ins(0xF940_0000 | (X_TMP << 5) | rt);
        }
    }

    pub fn str_x(&mut self, rt: u32, rn: u32, byte_off: u32) {
        if byte_off < 32768 && (byte_off & 7) == 0 {
            self.ins(0xF900_0000 | ((byte_off >> 3) << 10) | (rn << 5) | rt);
        } else {
            self.mov_imm64(X_TMP, byte_off as u64);
            self.add_x(X_TMP, rn, X_TMP);
            self.ins(0xF900_0000 | (X_TMP << 5) | rt);
        }
    }

    pub fn ldr_w(&mut self, rt: u32, rn: u32, byte_off: u32) {
        if byte_off < 16384 && (byte_off & 3) == 0 {
            self.ins(0xB940_0000 | ((byte_off >> 2) << 10) | (rn << 5) | rt);
        } else {
            self.mov_imm64(X_TMP, byte_off as u64);
            self.add_x(X_TMP, rn, X_TMP);
            self.ins(0xB940_0000 | (X_TMP << 5) | rt);
        }
    }

    pub fn str_w(&mut self, rt: u32, rn: u32, byte_off: u32) {
        if byte_off < 16384 && (byte_off & 3) == 0 {
            self.ins(0xB900_0000 | ((byte_off >> 2) << 10) | (rn << 5) | rt);
        } else {
            self.mov_imm64(X_TMP, byte_off as u64);
            self.add_x(X_TMP, rn, X_TMP);
            self.ins(0xB900_0000 | (X_TMP << 5) | rt);
        }
    }

    pub fn ldrh_w(&mut self, rt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off < 8192 && byte_off & 1 == 0);
        self.ins(0x7940_0000 | ((byte_off >> 1) << 10) | (rn << 5) | rt);
    }

    pub fn ldrb_w(&mut self, rt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off < 4096);
        self.ins(0x3940_0000 | (byte_off << 10) | (rn << 5) | rt);
    }

    pub fn strb_w(&mut self, rt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off < 4096);
        self.ins(0x3900_0000 | (byte_off << 10) | (rn << 5) | rt);
    }

    pub fn ldr_d(&mut self, dt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off < 32768 && (byte_off & 7) == 0);
        self.ins(0xFD40_0000 | ((byte_off >> 3) << 10) | (rn << 5) | dt);
    }

    pub fn ldp_d(&mut self, dt: u32, dt2: u32, rn: u32) {
        self.ins(0x6D40_0000 | (dt2 << 10) | (rn << 5) | dt);
    }

    // Register offsets in elements. W accesses scale by four, X and D by eight.
    pub fn ldr_x_scaled(&mut self, rt: u32, rn: u32, rm: u32) {
        self.ins(0xF860_7800 | (rm << 16) | (rn << 5) | rt);
    }

    pub fn ldp_x(&mut self, rt: u32, rt2: u32, rn: u32) {
        self.ins(0xA940_0000 | (rt2 << 10) | (rn << 5) | rt);
    }

    pub fn ldr_w_scaled(&mut self, rt: u32, rn: u32, rm: u32) {
        self.ins(0xB860_7800 | (rm << 16) | (rn << 5) | rt);
    }

    pub fn str_w_scaled(&mut self, rt: u32, rn: u32, rm: u32) {
        self.ins(0xB820_7800 | (rm << 16) | (rn << 5) | rt);
    }

    pub fn ldr_d_scaled(&mut self, dt: u32, rn: u32, rm: u32) {
        self.ins(0xFC60_7800 | (rm << 16) | (rn << 5) | dt);
    }

    pub fn ldr_d_reg(&mut self, dt: u32, rn: u32, rm: u32) {
        self.ins(0xFC60_6800 | (rm << 16) | (rn << 5) | dt);
    }

    pub fn str_d(&mut self, dt: u32, rn: u32, byte_off: u32) {
        debug_assert!(byte_off < 32768 && (byte_off & 7) == 0);
        self.ins(0xFD00_0000 | ((byte_off >> 3) << 10) | (rn << 5) | dt);
    }

    pub fn stp_x_pre(&mut self, rt1: u32, rt2: u32, rn: u32, imm7_bytes: i32) {
        let imm7 = ((imm7_bytes >> 3) as u32) & 0x7F;
        self.ins(0xA980_0000 | (imm7 << 15) | (rt2 << 10) | (rn << 5) | rt1);
    }

    pub fn ldp_x_post(&mut self, rt1: u32, rt2: u32, rn: u32, imm7_bytes: i32) {
        let imm7 = ((imm7_bytes >> 3) as u32) & 0x7F;
        self.ins(0xA8C0_0000 | (imm7 << 15) | (rt2 << 10) | (rn << 5) | rt1);
    }

    pub(super) fn save_pair(&mut self, pair: RegPair, offset: u32) {
        self.ins(pair.stack_store(offset));
    }

    pub(super) fn restore_pair(&mut self, pair: RegPair, offset: u32) {
        self.ins(pair.stack_store(offset) | (1 << 22)); // LDP
    }

    pub fn b(&mut self, target: Label) {
        let off = self.buf.cur_buf().len();
        self.ins(0x1400_0000);
        self.buf.record_fixup(off, target, FixupKind::Arm64Branch26);
    }

    pub fn b_cond(&mut self, cond: ArmCond, target: Label) {
        let off = self.buf.cur_buf().len();
        self.ins(0x5400_0000 | (cond as u32));
        self.buf.record_fixup(off, target, FixupKind::Arm64Cond19);
    }

    pub fn cbz_x(&mut self, rt: u32, target: Label) {
        let off = self.buf.cur_buf().len();
        self.ins(0xB400_0000 | rt);
        self.buf.record_fixup(off, target, FixupKind::Arm64Cond19);
    }

    pub fn cbnz_x(&mut self, rt: u32, target: Label) {
        let off = self.buf.cur_buf().len();
        self.ins(0xB500_0000 | rt);
        self.buf.record_fixup(off, target, FixupKind::Arm64Cond19);
    }

    // STP without writeback, positive byte offset scaled by register width.
    pub fn stp_x(&mut self, r: u32, t: u32, n: u32, off: u32) {
        assert!(off < 512 && off & 7 == 0);
        self.ins(0xA900_0000 | ((off / 8) << 15) | (t << 10) | (n << 5) | r);
    }

    pub fn ldp_w(&mut self, r: u32, t: u32, n: u32, off: u32) {
        assert!(off < 256 && off & 3 == 0);
        self.ins(0x2940_0000 | ((off / 4) << 15) | (t << 10) | (n << 5) | r);
    }

    pub fn stp_w(&mut self, r: u32, t: u32, n: u32, off: u32) {
        assert!(off < 256 && off & 3 == 0);
        self.ins(0x2900_0000 | ((off / 4) << 15) | (t << 10) | (n << 5) | r);
    }

    pub fn cbz_w(&mut self, rt: u32, target: Label) {
        let off = self.buf.cur_buf().len();
        self.ins(0x3400_0000 | rt);
        self.buf.record_fixup(off, target, FixupKind::Arm64Cond19);
    }

    pub fn cbnz_w(&mut self, rt: u32, target: Label) {
        let off = self.buf.cur_buf().len();
        self.ins(0x3500_0000 | rt);
        self.buf.record_fixup(off, target, FixupKind::Arm64Cond19);
    }

    pub fn blr(&mut self, rn: u32) {
        self.ins(0xD63F_0000 | (rn << 5));
    }

    // --- ARMv8 Scalar Double FP Instructions (including `FJCVTZS` for ARMv8.3 Apple Silicon!) ---
    pub fn fmov_d_x(&mut self, dd: u32, xn: u32) {
        self.ins(0x9E67_0000 | (xn << 5) | dd);
    }

    pub fn fmov_x_d(&mut self, xd: u32, dn: u32) {
        self.ins(0x9E66_0000 | (dn << 5) | xd);
    }

    pub fn fmov_d(&mut self, dd: u32, dn: u32) {
        if dd == dn {
            return;
        }
        self.ins(0x1E60_4000 | (dn << 5) | dd);
    }

    pub fn fadd_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.ins(0x1E60_2800 | (dm << 16) | (dn << 5) | dd);
    }

    pub fn fsub_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.ins(0x1E60_3800 | (dm << 16) | (dn << 5) | dd);
    }

    pub fn fmul_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.ins(0x1E60_0800 | (dm << 16) | (dn << 5) | dd);
    }

    pub fn fdiv_d(&mut self, dd: u32, dn: u32, dm: u32) {
        self.ins(0x1E60_1800 | (dm << 16) | (dn << 5) | dd);
    }

    pub fn fneg_d(&mut self, dd: u32, dn: u32) {
        self.ins(0x1E61_4000 | (dn << 5) | dd);
    }

    pub fn fabs_d(&mut self, dd: u32, dn: u32) {
        self.ins(0x1E60_C000 | (dn << 5) | dd);
    }

    pub fn fsqrt_d(&mut self, dd: u32, dn: u32) {
        self.ins(0x1E61_C000 | (dn << 5) | dd);
    }

    pub fn frintm_d(&mut self, dd: u32, dn: u32) {
        // Exact IEEE-754 floor(d) in one instruction!
        self.ins(0x1E65_4000 | (dn << 5) | dd);
    }

    pub fn fmin_d(&mut self, dd: u32, dn: u32, dm: u32) {
        // IEEE-754 FMIN (propagates NaN, -0.0 < +0.0 — matches JS Math.min!)
        self.ins(0x1E60_5800 | (dm << 16) | (dn << 5) | dd);
    }

    pub fn fmax_d(&mut self, dd: u32, dn: u32, dm: u32) {
        // IEEE-754 FMAX (propagates NaN, +0.0 > -0.0 — matches JS Math.max!)
        self.ins(0x1E60_4800 | (dm << 16) | (dn << 5) | dd);
    }

    pub fn fcsel_d(&mut self, dd: u32, dn: u32, dm: u32, cond: ArmCond) {
        self.ins(0x1E60_0C00 | (dm << 16) | ((cond as u32) << 12) | (dn << 5) | dd);
    }

    pub fn fcmp_d(&mut self, dn: u32, dm: u32) {
        self.ins(0x1E60_2000 | (dm << 16) | (dn << 5));
    }

    pub fn scvtf_d_w(&mut self, dd: u32, wn: u32) {
        self.ins(0x1E62_0000 | (wn << 5) | dd);
    }

    pub fn ucvtf_d_w(&mut self, dd: u32, wn: u32) {
        self.ins(0x1E63_0000 | (wn << 5) | dd);
    }

    /// ARMv8.3 `FJCVTZS Wd, Dn` (exact ECMAScript `ToInt32` in a single cycle on Apple Silicon!).
    pub fn fjcvtzs_w_d(&mut self, wd: u32, dn: u32) {
        self.ins(0x1E7E_0000 | (dn << 5) | wd);
    }

    /// Baseline ARMv8.0 `FCVTZS Xd, Dn` (portable across all ARM64 CPUs including Linux Neoverse/Cortex).
    pub fn fcvtzs_x_d(&mut self, xd: u32, dn: u32) {
        self.ins(0x9E78_0000 | (dn << 5) | xd);
    }
}

#[test]
fn exact_header_skips_only_flags_and_rejects_impossible_capacities() {
    let emit = |exact| {
        let mut buf = CodeBuf::new();
        let miss = buf.new_label();
        Arm64Asm::new(&mut buf).guard_shape(0xabcd_1234, 2, exact, true, miss);
        buf.bind(miss);
        buf.hot.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes).collect::<Vec<_>>()
    };
    let code = emit(Some(2));
    // Load the header, materialize all four halfwords, XOR and mask.
    assert_eq!(code[1], 0xf940_016a);
    assert_eq!(code[2..6].iter().map(|w| (w >> 5) & 0xffff).collect::<Vec<_>>(),
               [u32::from(crate::abi::CELL_OBJECT), 2, 0x1234, 0xabcd]);
    assert_eq!(&code[6..8], &[0xca0c_014a, 0xf270_dd5f]);
    assert!(!emit(None).contains(&0xf270_dd5f));
    assert_eq!(emit(Some(1)).len(), 2);
    assert_eq!(emit(Some(65536)), emit(Some(1)));
}

#[test]
fn global_shape_guard_omits_only_the_tag_check() {
    let emit = |global| {
        let mut buf = CodeBuf::new();
        let miss = buf.new_label();
        Arm64Asm::new(&mut buf).guard_shape(0x1_0001, 2, Some(64), global, miss);
        buf.bind(miss);
        buf.hot
    };
    // ASR, CMN and the conditional branch.
    assert_eq!(&emit(false)[3 * 4..], emit(true));
}

#[test]
fn field_write_flags_and_prototype_lookup() {
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    a.tst_write_flags(10);
    a.ldp_w(2, 3, 4, 4);
    a.eor_w_lsl(0, 0, 1, 8);
    let words = buf.hot.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes);
    assert!(words.eq([0x7217_055f, 0x2940_8c82, 0x4a01_2000]));
}

#[test]
fn direct_call_offsets_and_pairs() {
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    a.ldr_x_scaled(11, 11, 3);
    a.ldp_x(0, 1, 12);
    a.stp_x(0, 1, 7, 0);
    a.add_x_offset(2, 0, 2, 4095);
    a.add_x_offset(0, 0, 2, 4096);
    let words = buf.hot.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes);
    assert!(words.eq([0xf863_796b, 0xa940_0580, 0xa900_04e0, 0x913f_fc02, 0xd282_0002, 0x8b02_0000]));
}

#[test]
fn scaled_register_offsets_use_the_element_width() {
    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    a.ldr_w_scaled(9, 0, 7);
    a.ldr_w_scaled(10, 1, 7);
    a.str_w_scaled(10, 1, 7);
    a.ldr_d_scaled(0, 0, 7);
    let words = buf.hot.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes);
    assert!(words.eq([0xb867_7809, 0xb867_782a, 0xb827_782a, 0xfc67_7800]));
}

#[test]
fn pointer_tags_use_signed_halfword_comparisons() {
    use crate::abi::{VAL_PTAG_OBJECT, VAL_PTAG_STRING};

    let mut buf = CodeBuf::new();
    let mut a = Arm64Asm::new(&mut buf);
    a.cmp_pointer_tag(7, 12, VAL_PTAG_OBJECT);
    a.cmp_pointer_tag(5, 13, VAL_PTAG_STRING);
    let words = buf.hot.as_chunks::<4>().0.iter().copied().map(u32::from_le_bytes);
    assert!(words.eq([0x9370_fcec, 0x3100_099f, 0x9370_fcad, 0x3100_11bf]));
}

#[test]
fn materialize_sparse_constants() {
    for mask in 0..16 {
        let mut value = 0u64;
        for i in 0..4 {
            if mask & (1 << i) != 0 {
                value |= (0xabcd + i as u64) << (16 * i);
            }
        }
        let mut buf = CodeBuf::new();
        Arm64Asm::new(&mut buf).mov_imm64(9, value);
        let mut decoded = 0u64;
        for (i, bytes) in buf.hot.as_chunks::<4>().0.iter().enumerate() {
            let ins = u32::from_le_bytes(*bytes);
            assert_eq!(ins & 0xff80_001f, if i == 0 { 0xd280_0009 } else { 0xf280_0009 });
            decoded |= u64::from((ins >> 5) & 0xffff) << (16 * ((ins >> 21) & 3));
        }
        assert_eq!(decoded, value);
        assert_eq!(buf.hot.len(), (mask as usize).count_ones().max(1) as usize * 4);
    }
}

#[test]
fn single_bit_difference_masks_match_the_expected_shift() {
    for bit in 0..32 {
        let mut buf = CodeBuf::new();
        Arm64Asm::new(&mut buf).tst_except_bit(11, bit);
        let word = u32::from_le_bytes(buf.hot[..].try_into().unwrap());
        assert_eq!(word & !0x1f_0000, 0x7200_797f);
        assert_eq!(0x7fff_ffff_u32.rotate_right((word >> 16) & 31), !(1u32 << bit));
    }
}
