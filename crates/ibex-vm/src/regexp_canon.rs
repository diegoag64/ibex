//! Exact ECMA-262 §22.2.2.8.2 RegExp `Canonicalize` tables (`/i` non-Unicode and `/iu` Simple Case Folding).
//!
//! Zero external dependencies; compact delta-run tables (< 5 KiB total `.rodata`) matching
//! Unicode Simple Case Folding (`CaseFolding.txt` C + S) for `/iu` and full single-unit
//! `toUppercase` (blocking `>= 0x80 -> < 0x80`) for non-Unicode `/i`.
//!
//! @ref LLP 0035#23-exact-ecma-262-222282-canonicalize-sound-charclass-wb-p-and-backref-regexp_unicoders-regexprs-regexp_execrs — exact Canonicalize tables

#[derive(Copy, Clone)]
struct FoldRun {
    /// Packed `start: u21 | (count_m1: u8 << 21) | (step2: u1 << 29)` -> 4 bytes.
    meta: u32,
    /// Signed offset `target - source` -> 4 bytes. Total: 8 bytes/run.
    delta: i32,
}

impl FoldRun {
    const fn new(start: u32, count: u16, step: u8, delta: i32) -> Self {
        debug_assert!(start < (1 << 21));
        debug_assert!(count >= 1 && count <= 255);
        debug_assert!(step == 1 || step == 2);
        let step_bit = if step == 2 { 1u32 << 29 } else { 0 };
        Self {
            meta: start | (((count as u32) - 1) << 21) | step_bit,
            delta,
        }
    }

    #[inline(always)]
    const fn start(self) -> u32 {
        self.meta & 0x001F_FFFF
    }

    #[inline(always)]
    const fn count(self) -> u32 {
        ((self.meta >> 21) & 0xFF) + 1
    }

    #[inline(always)]
    const fn step(self) -> u32 {
        if (self.meta & (1 << 29)) != 0 { 2 } else { 1 }
    }

    #[inline(always)]
    const fn last(self) -> u32 {
        self.start() + (self.count() - 1) * self.step()
    }
}

const IU_FOLD_RUNS: &[FoldRun] = &[
    FoldRun::new(0x00C0, 23, 1, 32), FoldRun::new(0x00D8, 7, 1, 32), FoldRun::new(0x0100, 24, 2, 1),
    FoldRun::new(0x0132, 3, 2, 1), FoldRun::new(0x0139, 8, 2, 1), FoldRun::new(0x014A, 23, 2, 1),
    FoldRun::new(0x0178, 1, 1, -121), FoldRun::new(0x0179, 3, 2, 1), FoldRun::new(0x017F, 1, 1, -268),
    FoldRun::new(0x0181, 1, 1, 210), FoldRun::new(0x0182, 2, 2, 1), FoldRun::new(0x0186, 1, 1, 206),
    FoldRun::new(0x0187, 1, 1, 1), FoldRun::new(0x0189, 2, 1, 205), FoldRun::new(0x018B, 1, 1, 1),
    FoldRun::new(0x018E, 1, 1, 79), FoldRun::new(0x018F, 1, 1, 202), FoldRun::new(0x0190, 1, 1, 203),
    FoldRun::new(0x0191, 1, 1, 1), FoldRun::new(0x0193, 1, 1, 205), FoldRun::new(0x0194, 1, 1, 207),
    FoldRun::new(0x0196, 1, 1, 211), FoldRun::new(0x0197, 1, 1, 209), FoldRun::new(0x0198, 1, 1, 1),
    FoldRun::new(0x019C, 1, 1, 211), FoldRun::new(0x019D, 1, 1, 213), FoldRun::new(0x019F, 1, 1, 214),
    FoldRun::new(0x01A0, 3, 2, 1), FoldRun::new(0x01A6, 1, 1, 218), FoldRun::new(0x01A7, 1, 1, 1),
    FoldRun::new(0x01A9, 1, 1, 218), FoldRun::new(0x01AC, 1, 1, 1), FoldRun::new(0x01AE, 1, 1, 218),
    FoldRun::new(0x01AF, 1, 1, 1), FoldRun::new(0x01B1, 2, 1, 217), FoldRun::new(0x01B3, 2, 2, 1),
    FoldRun::new(0x01B7, 1, 1, 219), FoldRun::new(0x01B8, 1, 1, 1), FoldRun::new(0x01BC, 1, 1, 1),
    FoldRun::new(0x01C4, 1, 1, 2), FoldRun::new(0x01C5, 1, 1, 1), FoldRun::new(0x01C7, 1, 1, 2),
    FoldRun::new(0x01C8, 1, 1, 1), FoldRun::new(0x01CA, 1, 1, 2), FoldRun::new(0x01CB, 9, 2, 1),
    FoldRun::new(0x01DE, 9, 2, 1), FoldRun::new(0x01F1, 1, 1, 2), FoldRun::new(0x01F2, 2, 2, 1),
    FoldRun::new(0x01F6, 1, 1, -97), FoldRun::new(0x01F7, 1, 1, -56), FoldRun::new(0x01F8, 20, 2, 1),
    FoldRun::new(0x0220, 1, 1, -130), FoldRun::new(0x0222, 9, 2, 1), FoldRun::new(0x023A, 1, 1, 10795),
    FoldRun::new(0x023B, 1, 1, 1), FoldRun::new(0x023D, 1, 1, -163), FoldRun::new(0x023E, 1, 1, 10792),
    FoldRun::new(0x0241, 1, 1, 1), FoldRun::new(0x0243, 1, 1, -195), FoldRun::new(0x0244, 1, 1, 69),
    FoldRun::new(0x0245, 1, 1, 71), FoldRun::new(0x0246, 5, 2, 1), FoldRun::new(0x0370, 2, 2, 1),
    FoldRun::new(0x0376, 1, 1, 1), FoldRun::new(0x037F, 1, 1, 116), FoldRun::new(0x0386, 1, 1, 38),
    FoldRun::new(0x0388, 3, 1, 37), FoldRun::new(0x038C, 1, 1, 64), FoldRun::new(0x038E, 2, 1, 63),
    FoldRun::new(0x0391, 8, 1, 32), FoldRun::new(0x0399, 1, 1, -84), FoldRun::new(0x039A, 2, 1, 32),
    FoldRun::new(0x039C, 1, 1, -743), FoldRun::new(0x039D, 5, 1, 32), FoldRun::new(0x03A3, 1, 1, 31),
    FoldRun::new(0x03A4, 8, 1, 32), FoldRun::new(0x03B9, 1, 1, -116), FoldRun::new(0x03BC, 1, 1, -775),
    FoldRun::new(0x03C3, 1, 1, -1), FoldRun::new(0x03CF, 1, 1, 8), FoldRun::new(0x03D0, 1, 1, -30),
    FoldRun::new(0x03D1, 1, 1, -25), FoldRun::new(0x03D5, 1, 1, -15), FoldRun::new(0x03D6, 1, 1, -22),
    FoldRun::new(0x03D8, 12, 2, 1), FoldRun::new(0x03F0, 1, 1, -54), FoldRun::new(0x03F1, 1, 1, -48),
    FoldRun::new(0x03F4, 1, 1, -60), FoldRun::new(0x03F5, 1, 1, -64), FoldRun::new(0x03F7, 1, 1, 1),
    FoldRun::new(0x03F9, 1, 1, -7), FoldRun::new(0x03FA, 1, 1, 1), FoldRun::new(0x03FD, 3, 1, -130),
    FoldRun::new(0x0400, 16, 1, 80), FoldRun::new(0x0410, 32, 1, 32), FoldRun::new(0x0460, 17, 2, 1),
    FoldRun::new(0x048A, 27, 2, 1), FoldRun::new(0x04C0, 1, 1, 15), FoldRun::new(0x04C1, 7, 2, 1),
    FoldRun::new(0x04D0, 48, 2, 1), FoldRun::new(0x0531, 38, 1, 48), FoldRun::new(0x10A0, 38, 1, 7264),
    FoldRun::new(0x10C7, 1, 1, 7264), FoldRun::new(0x10CD, 1, 1, 7264), FoldRun::new(0x13A0, 80, 1, 38864),
    FoldRun::new(0x13F0, 6, 1, 8), FoldRun::new(0x1C80, 1, 1, -6222), FoldRun::new(0x1C81, 1, 1, -6221),
    FoldRun::new(0x1C82, 1, 1, -6212), FoldRun::new(0x1C83, 2, 1, -6210), FoldRun::new(0x1C85, 1, 1, -6211),
    FoldRun::new(0x1C86, 1, 1, -6204), FoldRun::new(0x1C87, 1, 1, -6180), FoldRun::new(0x1C89, 1, 1, 1),
    FoldRun::new(0x1C90, 43, 1, -3008), FoldRun::new(0x1CBD, 3, 1, -3008), FoldRun::new(0x1E00, 75, 2, 1),
    FoldRun::new(0x1E9B, 1, 1, -58), FoldRun::new(0x1E9E, 1, 1, -7615), FoldRun::new(0x1EA0, 48, 2, 1),
    FoldRun::new(0x1F08, 8, 1, -8), FoldRun::new(0x1F18, 6, 1, -8), FoldRun::new(0x1F28, 8, 1, -8),
    FoldRun::new(0x1F38, 8, 1, -8), FoldRun::new(0x1F48, 6, 1, -8), FoldRun::new(0x1F59, 4, 2, -8),
    FoldRun::new(0x1F68, 8, 1, -8), FoldRun::new(0x1F88, 8, 1, -8), FoldRun::new(0x1F98, 8, 1, -8),
    FoldRun::new(0x1FA8, 8, 1, -8), FoldRun::new(0x1FB8, 2, 1, -8), FoldRun::new(0x1FBA, 2, 1, -74),
    FoldRun::new(0x1FBC, 1, 1, -9), FoldRun::new(0x1FBE, 1, 1, -7289), FoldRun::new(0x1FC8, 4, 1, -86),
    FoldRun::new(0x1FCC, 1, 1, -9), FoldRun::new(0x1FD3, 1, 1, -7235), FoldRun::new(0x1FD8, 2, 1, -8),
    FoldRun::new(0x1FDA, 2, 1, -100), FoldRun::new(0x1FE3, 1, 1, -7219), FoldRun::new(0x1FE8, 2, 1, -8),
    FoldRun::new(0x1FEA, 2, 1, -112), FoldRun::new(0x1FEC, 1, 1, -7), FoldRun::new(0x1FF8, 2, 1, -128),
    FoldRun::new(0x1FFA, 2, 1, -126), FoldRun::new(0x1FFC, 1, 1, -9), FoldRun::new(0x2126, 1, 1, -7517),
    FoldRun::new(0x212A, 1, 1, -8383), FoldRun::new(0x212B, 1, 1, -8262), FoldRun::new(0x2132, 1, 1, 28),
    FoldRun::new(0x2160, 16, 1, 16), FoldRun::new(0x2183, 1, 1, 1), FoldRun::new(0x24B6, 26, 1, 26),
    FoldRun::new(0x2C00, 48, 1, 48), FoldRun::new(0x2C60, 1, 1, 1), FoldRun::new(0x2C62, 1, 1, -10743),
    FoldRun::new(0x2C63, 1, 1, -3814), FoldRun::new(0x2C64, 1, 1, -10727), FoldRun::new(0x2C67, 3, 2, 1),
    FoldRun::new(0x2C6D, 1, 1, -10780), FoldRun::new(0x2C6E, 1, 1, -10749), FoldRun::new(0x2C6F, 1, 1, -10783),
    FoldRun::new(0x2C70, 1, 1, -10782), FoldRun::new(0x2C72, 1, 1, 1), FoldRun::new(0x2C75, 1, 1, 1),
    FoldRun::new(0x2C7E, 2, 1, -10815), FoldRun::new(0x2C80, 50, 2, 1), FoldRun::new(0x2CEB, 2, 2, 1),
    FoldRun::new(0x2CF2, 1, 1, 1), FoldRun::new(0xA640, 5, 2, 1), FoldRun::new(0xA64A, 1, 1, -35266),
    FoldRun::new(0xA64B, 1, 1, -35267), FoldRun::new(0xA64C, 17, 2, 1), FoldRun::new(0xA680, 14, 2, 1),
    FoldRun::new(0xA722, 7, 2, 1), FoldRun::new(0xA732, 31, 2, 1), FoldRun::new(0xA779, 2, 2, 1),
    FoldRun::new(0xA77D, 1, 1, -35332), FoldRun::new(0xA77E, 5, 2, 1), FoldRun::new(0xA78B, 1, 1, 1),
    FoldRun::new(0xA78D, 1, 1, -42280), FoldRun::new(0xA790, 2, 2, 1), FoldRun::new(0xA796, 10, 2, 1),
    FoldRun::new(0xA7AA, 1, 1, -42308), FoldRun::new(0xA7AB, 1, 1, -42319), FoldRun::new(0xA7AC, 1, 1, -42315),
    FoldRun::new(0xA7AD, 1, 1, -42305), FoldRun::new(0xA7AE, 1, 1, -42308), FoldRun::new(0xA7B0, 1, 1, -42258),
    FoldRun::new(0xA7B1, 1, 1, -42282), FoldRun::new(0xA7B2, 1, 1, -42261), FoldRun::new(0xA7B3, 1, 1, 928),
    FoldRun::new(0xA7B4, 8, 2, 1), FoldRun::new(0xA7C4, 1, 1, -48), FoldRun::new(0xA7C5, 1, 1, -42307),
    FoldRun::new(0xA7C6, 1, 1, -35384), FoldRun::new(0xA7C7, 2, 2, 1), FoldRun::new(0xA7CB, 1, 1, -42343),
    FoldRun::new(0xA7CC, 8, 2, 1), FoldRun::new(0xA7DC, 1, 1, -42561), FoldRun::new(0xA7F5, 1, 1, 1),
    FoldRun::new(0xFB06, 1, 1, -1), FoldRun::new(0xFF21, 26, 1, 32), FoldRun::new(0x10400, 40, 1, 40),
    FoldRun::new(0x104B0, 36, 1, 40), FoldRun::new(0x10570, 11, 1, 39), FoldRun::new(0x1057C, 15, 1, 39),
    FoldRun::new(0x1058C, 7, 1, 39), FoldRun::new(0x10594, 2, 1, 39), FoldRun::new(0x10C80, 51, 1, 64),
    FoldRun::new(0x10D50, 22, 1, 32), FoldRun::new(0x118A0, 32, 1, 32), FoldRun::new(0x16E40, 32, 1, 32),
    FoldRun::new(0x16EA0, 25, 1, 27), FoldRun::new(0x1E900, 34, 1, 34),
];

const NON_U_FOLD_RUNS: &[FoldRun] = &[
    FoldRun::new(0x00B5, 1, 1, 743), FoldRun::new(0x00E0, 23, 1, -32), FoldRun::new(0x00F8, 7, 1, -32),
    FoldRun::new(0x00FF, 1, 1, 121), FoldRun::new(0x0101, 24, 2, -1), FoldRun::new(0x0133, 3, 2, -1),
    FoldRun::new(0x013A, 8, 2, -1), FoldRun::new(0x014B, 23, 2, -1), FoldRun::new(0x017A, 3, 2, -1),
    FoldRun::new(0x0180, 1, 1, 195), FoldRun::new(0x0183, 2, 2, -1), FoldRun::new(0x0188, 1, 1, -1),
    FoldRun::new(0x018C, 1, 1, -1), FoldRun::new(0x0192, 1, 1, -1), FoldRun::new(0x0195, 1, 1, 97),
    FoldRun::new(0x0199, 1, 1, -1), FoldRun::new(0x019A, 1, 1, 163), FoldRun::new(0x019B, 1, 1, 42561),
    FoldRun::new(0x019E, 1, 1, 130), FoldRun::new(0x01A1, 3, 2, -1), FoldRun::new(0x01A8, 1, 1, -1),
    FoldRun::new(0x01AD, 1, 1, -1), FoldRun::new(0x01B0, 1, 1, -1), FoldRun::new(0x01B4, 2, 2, -1),
    FoldRun::new(0x01B9, 1, 1, -1), FoldRun::new(0x01BD, 1, 1, -1), FoldRun::new(0x01BF, 1, 1, 56),
    FoldRun::new(0x01C5, 1, 1, -1), FoldRun::new(0x01C6, 1, 1, -2), FoldRun::new(0x01C8, 1, 1, -1),
    FoldRun::new(0x01C9, 1, 1, -2), FoldRun::new(0x01CB, 1, 1, -1), FoldRun::new(0x01CC, 1, 1, -2),
    FoldRun::new(0x01CE, 8, 2, -1), FoldRun::new(0x01DD, 1, 1, -79), FoldRun::new(0x01DF, 9, 2, -1),
    FoldRun::new(0x01F2, 1, 1, -1), FoldRun::new(0x01F3, 1, 1, -2), FoldRun::new(0x01F5, 1, 1, -1),
    FoldRun::new(0x01F9, 20, 2, -1), FoldRun::new(0x0223, 9, 2, -1), FoldRun::new(0x023C, 1, 1, -1),
    FoldRun::new(0x023F, 2, 1, 10815), FoldRun::new(0x0242, 1, 1, -1), FoldRun::new(0x0247, 5, 2, -1),
    FoldRun::new(0x0250, 1, 1, 10783), FoldRun::new(0x0251, 1, 1, 10780), FoldRun::new(0x0252, 1, 1, 10782),
    FoldRun::new(0x0253, 1, 1, -210), FoldRun::new(0x0254, 1, 1, -206), FoldRun::new(0x0256, 2, 1, -205),
    FoldRun::new(0x0259, 1, 1, -202), FoldRun::new(0x025B, 1, 1, -203), FoldRun::new(0x025C, 1, 1, 42319),
    FoldRun::new(0x0260, 1, 1, -205), FoldRun::new(0x0261, 1, 1, 42315), FoldRun::new(0x0263, 1, 1, -207),
    FoldRun::new(0x0264, 1, 1, 42343), FoldRun::new(0x0265, 1, 1, 42280), FoldRun::new(0x0266, 1, 1, 42308),
    FoldRun::new(0x0268, 1, 1, -209), FoldRun::new(0x0269, 1, 1, -211), FoldRun::new(0x026A, 1, 1, 42308),
    FoldRun::new(0x026B, 1, 1, 10743), FoldRun::new(0x026C, 1, 1, 42305), FoldRun::new(0x026F, 1, 1, -211),
    FoldRun::new(0x0271, 1, 1, 10749), FoldRun::new(0x0272, 1, 1, -213), FoldRun::new(0x0275, 1, 1, -214),
    FoldRun::new(0x027D, 1, 1, 10727), FoldRun::new(0x0280, 1, 1, -218), FoldRun::new(0x0282, 1, 1, 42307),
    FoldRun::new(0x0283, 1, 1, -218), FoldRun::new(0x0287, 1, 1, 42282), FoldRun::new(0x0288, 1, 1, -218),
    FoldRun::new(0x0289, 1, 1, -69), FoldRun::new(0x028A, 2, 1, -217), FoldRun::new(0x028C, 1, 1, -71),
    FoldRun::new(0x0292, 1, 1, -219), FoldRun::new(0x029D, 1, 1, 42261), FoldRun::new(0x029E, 1, 1, 42258),
    FoldRun::new(0x0345, 1, 1, 84), FoldRun::new(0x0371, 2, 2, -1), FoldRun::new(0x0377, 1, 1, -1),
    FoldRun::new(0x037B, 3, 1, 130), FoldRun::new(0x03AC, 1, 1, -38), FoldRun::new(0x03AD, 3, 1, -37),
    FoldRun::new(0x03B1, 17, 1, -32), FoldRun::new(0x03C2, 1, 1, -31), FoldRun::new(0x03C3, 9, 1, -32),
    FoldRun::new(0x03CC, 1, 1, -64), FoldRun::new(0x03CD, 2, 1, -63), FoldRun::new(0x03D0, 1, 1, -62),
    FoldRun::new(0x03D1, 1, 1, -57), FoldRun::new(0x03D5, 1, 1, -47), FoldRun::new(0x03D6, 1, 1, -54),
    FoldRun::new(0x03D7, 1, 1, -8), FoldRun::new(0x03D9, 12, 2, -1), FoldRun::new(0x03F0, 1, 1, -86),
    FoldRun::new(0x03F1, 1, 1, -80), FoldRun::new(0x03F2, 1, 1, 7), FoldRun::new(0x03F3, 1, 1, -116),
    FoldRun::new(0x03F5, 1, 1, -96), FoldRun::new(0x03F8, 1, 1, -1), FoldRun::new(0x03FB, 1, 1, -1),
    FoldRun::new(0x0430, 32, 1, -32), FoldRun::new(0x0450, 16, 1, -80), FoldRun::new(0x0461, 17, 2, -1),
    FoldRun::new(0x048B, 27, 2, -1), FoldRun::new(0x04C2, 7, 2, -1), FoldRun::new(0x04CF, 1, 1, -15),
    FoldRun::new(0x04D1, 48, 2, -1), FoldRun::new(0x0561, 38, 1, -48), FoldRun::new(0x10D0, 43, 1, 3008),
    FoldRun::new(0x10FD, 3, 1, 3008), FoldRun::new(0x13F8, 6, 1, -8), FoldRun::new(0x1C80, 1, 1, -6254),
    FoldRun::new(0x1C81, 1, 1, -6253), FoldRun::new(0x1C82, 1, 1, -6244), FoldRun::new(0x1C83, 2, 1, -6242),
    FoldRun::new(0x1C85, 1, 1, -6243), FoldRun::new(0x1C86, 1, 1, -6236), FoldRun::new(0x1C87, 1, 1, -6181),
    FoldRun::new(0x1C88, 1, 1, 35266), FoldRun::new(0x1C8A, 1, 1, -1), FoldRun::new(0x1D79, 1, 1, 35332),
    FoldRun::new(0x1D7D, 1, 1, 3814), FoldRun::new(0x1D8E, 1, 1, 35384), FoldRun::new(0x1E01, 75, 2, -1),
    FoldRun::new(0x1E9B, 1, 1, -59), FoldRun::new(0x1EA1, 48, 2, -1), FoldRun::new(0x1F00, 8, 1, 8),
    FoldRun::new(0x1F10, 6, 1, 8), FoldRun::new(0x1F20, 8, 1, 8), FoldRun::new(0x1F30, 8, 1, 8),
    FoldRun::new(0x1F40, 6, 1, 8), FoldRun::new(0x1F51, 4, 2, 8), FoldRun::new(0x1F60, 8, 1, 8),
    FoldRun::new(0x1F70, 2, 1, 74), FoldRun::new(0x1F72, 4, 1, 86), FoldRun::new(0x1F76, 2, 1, 100),
    FoldRun::new(0x1F78, 2, 1, 128), FoldRun::new(0x1F7A, 2, 1, 112), FoldRun::new(0x1F7C, 2, 1, 126),
    FoldRun::new(0x1FB0, 2, 1, 8), FoldRun::new(0x1FBE, 1, 1, -7205), FoldRun::new(0x1FD0, 2, 1, 8),
    FoldRun::new(0x1FE0, 2, 1, 8), FoldRun::new(0x1FE5, 1, 1, 7), FoldRun::new(0x214E, 1, 1, -28),
    FoldRun::new(0x2170, 16, 1, -16), FoldRun::new(0x2184, 1, 1, -1), FoldRun::new(0x24D0, 26, 1, -26),
    FoldRun::new(0x2C30, 48, 1, -48), FoldRun::new(0x2C61, 1, 1, -1), FoldRun::new(0x2C65, 1, 1, -10795),
    FoldRun::new(0x2C66, 1, 1, -10792), FoldRun::new(0x2C68, 3, 2, -1), FoldRun::new(0x2C73, 1, 1, -1),
    FoldRun::new(0x2C76, 1, 1, -1), FoldRun::new(0x2C81, 50, 2, -1), FoldRun::new(0x2CEC, 2, 2, -1),
    FoldRun::new(0x2CF3, 1, 1, -1), FoldRun::new(0x2D00, 38, 1, -7264), FoldRun::new(0x2D27, 1, 1, -7264),
    FoldRun::new(0x2D2D, 1, 1, -7264), FoldRun::new(0xA641, 23, 2, -1), FoldRun::new(0xA681, 14, 2, -1),
    FoldRun::new(0xA723, 7, 2, -1), FoldRun::new(0xA733, 31, 2, -1), FoldRun::new(0xA77A, 2, 2, -1),
    FoldRun::new(0xA77F, 5, 2, -1), FoldRun::new(0xA78C, 1, 1, -1), FoldRun::new(0xA791, 2, 2, -1),
    FoldRun::new(0xA794, 1, 1, 48), FoldRun::new(0xA797, 10, 2, -1), FoldRun::new(0xA7B5, 8, 2, -1),
    FoldRun::new(0xA7C8, 2, 2, -1), FoldRun::new(0xA7CD, 8, 2, -1), FoldRun::new(0xA7F6, 1, 1, -1),
    FoldRun::new(0xAB53, 1, 1, -928), FoldRun::new(0xAB70, 80, 1, -38864), FoldRun::new(0xFF41, 26, 1, -32),
];

const IU_INV2_RUNS: &[FoldRun] = &[
    FoldRun::new(0x00DF, 1, 1, 7615), FoldRun::new(0x00E0, 5, 1, -32), FoldRun::new(0x00E6, 17, 1, -32),
    FoldRun::new(0x00F8, 7, 1, -32), FoldRun::new(0x00FF, 1, 1, 121), FoldRun::new(0x0101, 24, 2, -1),
    FoldRun::new(0x0133, 3, 2, -1), FoldRun::new(0x013A, 8, 2, -1), FoldRun::new(0x014B, 23, 2, -1),
    FoldRun::new(0x017A, 3, 2, -1), FoldRun::new(0x0180, 1, 1, 195), FoldRun::new(0x0183, 2, 2, -1),
    FoldRun::new(0x0188, 1, 1, -1), FoldRun::new(0x018C, 1, 1, -1), FoldRun::new(0x0192, 1, 1, -1),
    FoldRun::new(0x0195, 1, 1, 97), FoldRun::new(0x0199, 1, 1, -1), FoldRun::new(0x019A, 1, 1, 163),
    FoldRun::new(0x019B, 1, 1, 42561), FoldRun::new(0x019E, 1, 1, 130), FoldRun::new(0x01A1, 3, 2, -1),
    FoldRun::new(0x01A8, 1, 1, -1), FoldRun::new(0x01AD, 1, 1, -1), FoldRun::new(0x01B0, 1, 1, -1),
    FoldRun::new(0x01B4, 2, 2, -1), FoldRun::new(0x01B9, 1, 1, -1), FoldRun::new(0x01BD, 1, 1, -1),
    FoldRun::new(0x01BF, 1, 1, 56), FoldRun::new(0x01CE, 8, 2, -1), FoldRun::new(0x01DD, 1, 1, -79),
    FoldRun::new(0x01DF, 9, 2, -1), FoldRun::new(0x01F5, 1, 1, -1), FoldRun::new(0x01F9, 20, 2, -1),
    FoldRun::new(0x0223, 9, 2, -1), FoldRun::new(0x023C, 1, 1, -1), FoldRun::new(0x023F, 2, 1, 10815),
    FoldRun::new(0x0242, 1, 1, -1), FoldRun::new(0x0247, 5, 2, -1), FoldRun::new(0x0250, 1, 1, 10783),
    FoldRun::new(0x0251, 1, 1, 10780), FoldRun::new(0x0252, 1, 1, 10782), FoldRun::new(0x0253, 1, 1, -210),
    FoldRun::new(0x0254, 1, 1, -206), FoldRun::new(0x0256, 2, 1, -205), FoldRun::new(0x0259, 1, 1, -202),
    FoldRun::new(0x025B, 1, 1, -203), FoldRun::new(0x025C, 1, 1, 42319), FoldRun::new(0x0260, 1, 1, -205),
    FoldRun::new(0x0261, 1, 1, 42315), FoldRun::new(0x0263, 1, 1, -207), FoldRun::new(0x0264, 1, 1, 42343),
    FoldRun::new(0x0265, 1, 1, 42280), FoldRun::new(0x0266, 1, 1, 42308), FoldRun::new(0x0268, 1, 1, -209),
    FoldRun::new(0x0269, 1, 1, -211), FoldRun::new(0x026A, 1, 1, 42308), FoldRun::new(0x026B, 1, 1, 10743),
    FoldRun::new(0x026C, 1, 1, 42305), FoldRun::new(0x026F, 1, 1, -211), FoldRun::new(0x0271, 1, 1, 10749),
    FoldRun::new(0x0272, 1, 1, -213), FoldRun::new(0x0275, 1, 1, -214), FoldRun::new(0x027D, 1, 1, 10727),
    FoldRun::new(0x0280, 1, 1, -218), FoldRun::new(0x0282, 1, 1, 42307), FoldRun::new(0x0283, 1, 1, -218),
    FoldRun::new(0x0287, 1, 1, 42282), FoldRun::new(0x0288, 1, 1, -218), FoldRun::new(0x0289, 1, 1, -69),
    FoldRun::new(0x028A, 2, 1, -217), FoldRun::new(0x028C, 1, 1, -71), FoldRun::new(0x0292, 1, 1, -219),
    FoldRun::new(0x029D, 1, 1, 42261), FoldRun::new(0x029E, 1, 1, 42258), FoldRun::new(0x0371, 2, 2, -1),
    FoldRun::new(0x0377, 1, 1, -1), FoldRun::new(0x037B, 3, 1, 130), FoldRun::new(0x0390, 1, 1, 7235),
    FoldRun::new(0x03AC, 1, 1, -38), FoldRun::new(0x03AD, 3, 1, -37), FoldRun::new(0x03B0, 1, 1, 7219),
    FoldRun::new(0x03B1, 2, 2, -32), FoldRun::new(0x03B4, 2, 2, -32), FoldRun::new(0x03B7, 1, 1, -32),
    FoldRun::new(0x03BB, 2, 2, -32), FoldRun::new(0x03BE, 2, 1, -32), FoldRun::new(0x03C4, 2, 1, -32),
    FoldRun::new(0x03C7, 2, 1, -32), FoldRun::new(0x03CA, 2, 1, -32), FoldRun::new(0x03CC, 1, 1, -64),
    FoldRun::new(0x03CD, 2, 1, -63), FoldRun::new(0x03D7, 1, 1, -8), FoldRun::new(0x03D9, 12, 2, -1),
    FoldRun::new(0x03F2, 1, 1, 7), FoldRun::new(0x03F3, 1, 1, -116), FoldRun::new(0x03F8, 1, 1, -1),
    FoldRun::new(0x03FB, 1, 1, -1), FoldRun::new(0x0430, 2, 1, -32), FoldRun::new(0x0433, 2, 2, -32),
    FoldRun::new(0x0436, 8, 1, -32), FoldRun::new(0x043F, 2, 1, -32), FoldRun::new(0x0443, 7, 1, -32),
    FoldRun::new(0x044B, 5, 1, -32), FoldRun::new(0x0450, 16, 1, -80), FoldRun::new(0x0461, 1, 1, -1),
    FoldRun::new(0x0465, 15, 2, -1), FoldRun::new(0x048B, 27, 2, -1), FoldRun::new(0x04C2, 7, 2, -1),
    FoldRun::new(0x04CF, 1, 1, -15), FoldRun::new(0x04D1, 48, 2, -1), FoldRun::new(0x0561, 38, 1, -48),
    FoldRun::new(0x10D0, 43, 1, 3008), FoldRun::new(0x10FD, 3, 1, 3008), FoldRun::new(0x13F8, 6, 1, -8),
    FoldRun::new(0x1C8A, 1, 1, -1), FoldRun::new(0x1D79, 1, 1, 35332), FoldRun::new(0x1D7D, 1, 1, 3814),
    FoldRun::new(0x1D8E, 1, 1, 35384), FoldRun::new(0x1E01, 48, 2, -1), FoldRun::new(0x1E63, 26, 2, -1),
    FoldRun::new(0x1EA1, 48, 2, -1), FoldRun::new(0x1F00, 8, 1, 8), FoldRun::new(0x1F10, 6, 1, 8),
    FoldRun::new(0x1F20, 8, 1, 8), FoldRun::new(0x1F30, 8, 1, 8), FoldRun::new(0x1F40, 6, 1, 8),
    FoldRun::new(0x1F51, 4, 2, 8), FoldRun::new(0x1F60, 8, 1, 8), FoldRun::new(0x1F70, 2, 1, 74),
    FoldRun::new(0x1F72, 4, 1, 86), FoldRun::new(0x1F76, 2, 1, 100), FoldRun::new(0x1F78, 2, 1, 128),
    FoldRun::new(0x1F7A, 2, 1, 112), FoldRun::new(0x1F7C, 2, 1, 126), FoldRun::new(0x1F80, 8, 1, 8),
    FoldRun::new(0x1F90, 8, 1, 8), FoldRun::new(0x1FA0, 8, 1, 8), FoldRun::new(0x1FB0, 2, 1, 8),
    FoldRun::new(0x1FB3, 1, 1, 9), FoldRun::new(0x1FC3, 1, 1, 9), FoldRun::new(0x1FD0, 2, 1, 8),
    FoldRun::new(0x1FE0, 2, 1, 8), FoldRun::new(0x1FE5, 1, 1, 7), FoldRun::new(0x1FF3, 1, 1, 9),
    FoldRun::new(0x214E, 1, 1, -28), FoldRun::new(0x2170, 16, 1, -16), FoldRun::new(0x2184, 1, 1, -1),
    FoldRun::new(0x24D0, 26, 1, -26), FoldRun::new(0x2C30, 48, 1, -48), FoldRun::new(0x2C61, 1, 1, -1),
    FoldRun::new(0x2C65, 1, 1, -10795), FoldRun::new(0x2C66, 1, 1, -10792), FoldRun::new(0x2C68, 3, 2, -1),
    FoldRun::new(0x2C73, 1, 1, -1), FoldRun::new(0x2C76, 1, 1, -1), FoldRun::new(0x2C81, 50, 2, -1),
    FoldRun::new(0x2CEC, 2, 2, -1), FoldRun::new(0x2CF3, 1, 1, -1), FoldRun::new(0x2D00, 38, 1, -7264),
    FoldRun::new(0x2D27, 1, 1, -7264), FoldRun::new(0x2D2D, 1, 1, -7264), FoldRun::new(0xA641, 5, 2, -1),
    FoldRun::new(0xA64D, 17, 2, -1), FoldRun::new(0xA681, 14, 2, -1), FoldRun::new(0xA723, 7, 2, -1),
    FoldRun::new(0xA733, 31, 2, -1), FoldRun::new(0xA77A, 2, 2, -1), FoldRun::new(0xA77F, 5, 2, -1),
    FoldRun::new(0xA78C, 1, 1, -1), FoldRun::new(0xA791, 2, 2, -1), FoldRun::new(0xA794, 1, 1, 48),
    FoldRun::new(0xA797, 10, 2, -1), FoldRun::new(0xA7B5, 8, 2, -1), FoldRun::new(0xA7C8, 2, 2, -1),
    FoldRun::new(0xA7CD, 8, 2, -1), FoldRun::new(0xA7F6, 1, 1, -1), FoldRun::new(0xAB53, 1, 1, -928),
    FoldRun::new(0xAB70, 80, 1, -38864), FoldRun::new(0xFB05, 1, 1, 1), FoldRun::new(0xFF41, 26, 1, -32),
    FoldRun::new(0x10428, 40, 1, -40), FoldRun::new(0x104D8, 36, 1, -40), FoldRun::new(0x10597, 11, 1, -39),
    FoldRun::new(0x105A3, 15, 1, -39), FoldRun::new(0x105B3, 7, 1, -39), FoldRun::new(0x105BB, 2, 1, -39),
    FoldRun::new(0x10CC0, 51, 1, -64), FoldRun::new(0x10D70, 22, 1, -32), FoldRun::new(0x118C0, 32, 1, -32),
    FoldRun::new(0x16E60, 32, 1, -32), FoldRun::new(0x16EBB, 25, 1, -27), FoldRun::new(0x1E922, 34, 1, -34),
];

const IU_MULTI_CLASSES: &[(u32, &[u32])] = &[
    (0x006B, &[0x004B, 0x006B, 0x212A]),
    (0x0073, &[0x0053, 0x0073, 0x017F]),
    (0x00B5, &[0x00B5, 0x039C, 0x03BC]),
    (0x00E5, &[0x00C5, 0x00E5, 0x212B]),
    (0x01C6, &[0x01C4, 0x01C5, 0x01C6]),
    (0x01C9, &[0x01C7, 0x01C8, 0x01C9]),
    (0x01CC, &[0x01CA, 0x01CB, 0x01CC]),
    (0x01F3, &[0x01F1, 0x01F2, 0x01F3]),
    (0x0345, &[0x0345, 0x0399, 0x03B9, 0x1FBE]),
    (0x03B2, &[0x0392, 0x03B2, 0x03D0]),
    (0x03B5, &[0x0395, 0x03B5, 0x03F5]),
    (0x03B8, &[0x0398, 0x03B8, 0x03D1, 0x03F4]),
    (0x03BA, &[0x039A, 0x03BA, 0x03F0]),
    (0x03C0, &[0x03A0, 0x03C0, 0x03D6]),
    (0x03C1, &[0x03A1, 0x03C1, 0x03F1]),
    (0x03C2, &[0x03A3, 0x03C2, 0x03C3]),
    (0x03C6, &[0x03A6, 0x03C6, 0x03D5]),
    (0x03C9, &[0x03A9, 0x03C9, 0x2126]),
    (0x0432, &[0x0412, 0x0432, 0x1C80]),
    (0x0434, &[0x0414, 0x0434, 0x1C81]),
    (0x043E, &[0x041E, 0x043E, 0x1C82]),
    (0x0441, &[0x0421, 0x0441, 0x1C83]),
    (0x0442, &[0x0422, 0x0442, 0x1C84, 0x1C85]),
    (0x044A, &[0x042A, 0x044A, 0x1C86]),
    (0x0463, &[0x0462, 0x0463, 0x1C87]),
    (0x1C88, &[0x1C88, 0xA64A, 0xA64B]),
    (0x1E61, &[0x1E60, 0x1E61, 0x1E9B]),
];

#[inline]
fn lookup_run(runs: &[FoldRun], cp: u32) -> Option<u32> {
    let idx = runs.partition_point(|r| r.last() < cp);
    let r = *runs.get(idx)?;
    let start = r.start();
    if cp < start {
        return None;
    }
    let off = cp - start;
    if r.step() == 2 && (off & 1) != 0 {
        return None;
    }
    Some((cp as i64 + r.delta as i64) as u32)
}

/// Exact ECMA-262 §22.2.2.8.2 `Canonicalize(ch)` for both `/i` (`unicode == false`) and `/iu` (`unicode == true`).
#[inline]
pub(crate) fn canonicalize_cp(cp: u32, unicode: bool) -> u32 {
    if unicode {
        if (b'A' as u32..=b'Z' as u32).contains(&cp) {
            return cp + 32;
        }
        if cp < 128 {
            return cp;
        }
        lookup_run(IU_FOLD_RUNS, cp).unwrap_or(cp)
    } else {
        if (b'a' as u32..=b'z' as u32).contains(&cp) {
            return cp - 32;
        }
        if !(128..=0xFFFF).contains(&cp) {
            return cp;
        }
        lookup_run(NON_U_FOLD_RUNS, cp).unwrap_or(cp)
    }
}

/// Exact ECMA-262 `/i` or `/iu` canonicalization for a UTF-16 code unit.
#[inline(always)]
pub(crate) fn canonicalize_unit(u: u16, unicode: bool) -> u16 {
    canonicalize_cp(u as u32, unicode) as u16
}

/// Returns `true` if `cp` is a RegExp word character (`\w` / `\b`) under `(icase, unicode)`.
/// Under `/iu`, `U+017F` (Long S -> `s`) and `U+212A` (Kelvin -> `k`) are word characters.
#[inline(always)]
pub(crate) fn is_word_cp_mode(cp: u32, icase: bool, unicode: bool) -> bool {
    (cp < 128 && (cp as u8).is_ascii_alphanumeric() || cp == b'_' as u32)
        || (icase && unicode && (cp == 0x017F || cp == 0x212A))
}

/// Invoke `f` for every code point in `cp`'s exact `/iu` Simple Case Folding equivalence class
/// (always including `cp` itself), stopping early if `f` returns `true`.
#[inline]
pub(crate) fn any_iu_case_equiv(cp: u32, mut f: impl FnMut(u32) -> bool) -> bool {
    let target = canonicalize_cp(cp, true);
    if let Ok(i) = IU_MULTI_CLASSES.binary_search_by_key(&target, |&(t, _)| t) {
        return IU_MULTI_CLASSES[i].1.iter().any(|&m| f(m));
    }
    if (b'a' as u32..=b'z' as u32).contains(&target) {
        return f(target) || f(target - 32);
    }
    if f(target) {
        return true;
    }
    if let Some(other) = lookup_run(IU_INV2_RUNS, target) {
        return f(other);
    }
    false
}

#[inline]
fn push_canon_single(cp: u32, ascii_bits: &mut [u64; 2], out: &mut Vec<(u32, u32)>) {
    if cp < 128 {
        let b = cp as u8;
        ascii_bits[(b >> 6) as usize] |= 1u64 << (b & 63);
        if b.is_ascii_alphabetic() {
            let flip = b ^ 32;
            ascii_bits[(flip >> 6) as usize] |= 1u64 << (flip & 63);
        }
    } else {
        out.push((cp, cp));
    }
}

#[inline]
fn push_canon_span(a: u32, b: u32, ascii_bits: &mut [u64; 2], out: &mut Vec<(u32, u32)>) {
    if a > b {
        return;
    }
    if a < 128 {
        let end_ascii = b.min(127);
        for x in a..=end_ascii {
            push_canon_single(x, ascii_bits, out);
        }
        if b >= 128 {
            out.push((128, b));
        }
    } else {
        out.push((a, b));
    }
}

/// Expand source code-point range `[lo, hi]` into exact canonical image `{ canonicalize_cp(c, unicode) | c in lo..=hi }`,
/// preserving ALL identity code points in `O(number of non-identity runs overlapping [lo, hi])`!
/// Also populates `ascii_bits` for any canonical targets `< 128`.
pub(crate) fn push_canonicalized_range(
    lo: u32,
    hi: u32,
    unicode: bool,
    ascii_bits: &mut [u64; 2],
    out: &mut Vec<(u32, u32)>,
) {
    if lo > hi {
        return;
    }

    // Handle ASCII portion [lo..=min(hi, 127)] directly (only 128 code points max).
    let mut cur = lo;
    if cur < 128 {
        let a_hi = hi.min(127);
        for c in cur..=a_hi {
            push_canon_single(c, ascii_bits, out);
        }
        if hi < 128 {
            return;
        }
        cur = 128;
    }

    let runs = if unicode { IU_FOLD_RUNS } else { NON_U_FOLD_RUNS };
    let mut idx = runs.partition_point(|r| r.last() < cur);
    while cur <= hi && idx < runs.len() {
        let r = runs[idx];
        let r_start = r.start();
        if r_start > hi {
            break;
        }
        // Identity sub-interval strictly before this run.
        if cur < r_start {
            push_canon_span(cur, r_start - 1, ascii_bits, out);
            cur = r_start;
        }
        let r_last = r.last();
        let seg_end = hi.min(r_last);
        let step = r.step();
        let delta = r.delta;
        if step == 1 {
            // Every c in cur..=seg_end shifts uniformly by `delta`.
            let t_lo = (cur as i64 + delta as i64) as u32;
            let t_hi = (seg_end as i64 + delta as i64) as u32;
            if t_lo < 128 || t_hi < 128 {
                for t in t_lo..=t_hi {
                    push_canon_single(t, ascii_bits, out);
                }
            } else {
                out.push((t_lo, t_hi));
            }
        } else {
            // step == 2: alternating mapped (even offset from r_start) and identity (odd offset)!
            let mut x = cur;
            while x <= seg_end {
                if ((x - r_start) & 1) == 0 {
                    let t = (x as i64 + delta as i64) as u32;
                    push_canon_single(t, ascii_bits, out);
                } else {
                    push_canon_single(x, ascii_bits, out);
                }
                x += 1;
            }
        }
        cur = seg_end + 1;
        idx += 1;
    }
    // Trailing identity sub-interval after all overlapping runs.
    if cur <= hi {
        push_canon_span(cur, hi, ascii_bits, out);
    }
}

/// Sort and coalesce overlapping/adjacent canonical ranges in place.
pub(crate) fn normalize_ranges(ranges: &mut Vec<(u32, u32)>) {
    if ranges.len() <= 1 {
        return;
    }
    ranges.sort_unstable();
    let mut write = 0usize;
    for i in 1..ranges.len() {
        let (lo, hi) = ranges[i];
        if lo <= ranges[write].1.saturating_add(1) {
            if hi > ranges[write].1 {
                ranges[write].1 = hi;
            }
        } else {
            write += 1;
            ranges[write] = (lo, hi);
        }
    }
    ranges.truncate(write + 1);
}

/// Binary-search a sorted disjoint list of `(lo, hi)` ranges.
#[inline]
pub(crate) fn ranges_contains(ranges: &[(u32, u32)], cp: u32) -> bool {
    let idx = ranges.partition_point(|&(_, hi)| hi < cp);
    idx < ranges.len() && ranges[idx].0 <= cp
}
