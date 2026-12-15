//! @ref LLP 0032.003#2.2 — postpone carries until their column is consumed.
mod avx2;
use super::*;

const ACC: i32 = LIMIT * 4 + PAD / 2;
const MAX: i32 = ibex_value::SMI_MAX;
const MASK: u32 = MAX as u32;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Backend {
    Scalar,
    Avx2,
    Avx512,
}

pub(super) fn backend(p: ProductCall) -> Backend {
    if p.bits != 28 || p.bound > 2 * MAX + 1 || std::env::var_os("IBEX_JIT_NO_COLUMNS").is_some() {
        return Backend::Scalar;
    }
    if std::is_x86_feature_detected!("avx512f")
        && std::is_x86_feature_detected!("avx512dq")
        && std::is_x86_feature_detected!("avx512vl")
        && std::env::var_os("IBEX_JIT_NO_AVX512_COLUMNS").is_none()
    {
        Backend::Avx512
    } else if std::is_x86_feature_detected!("avx2") {
        Backend::Avx2
    } else {
        Backend::Scalar
    }
}

// Each final carry lands in an unmodified input slot. The last source
// word bounds that carry even if all previous words generate the largest
// permitted carry. This also protects every *intermediate* limit check.
fn start(a: &mut X64Asm<'_>, p: ProductCall, diagonal: bool, scalar: Label) {
    a.cmp32_ri(Rdi, 17);
    a.jcc(Cc::B, scalar);
    a.cmp32_ri(Rdi, 48);
    a.jcc(Cc::A, scalar);
    a.mov_ri32(Rax, MAX);
    a.cvtsi2sd_r32(F_SCR0, Rax);
    a.ucomisd(F_SCR1, F_SCR0);
    a.jcc(Cc::Be, scalar);
    a.mov_rm32_sib(Rdx, Rsp, Rdi, 4, -4);
    a.mov_ri32(Rcx, if diagonal && !p.masked { p.bound } else { MAX });
    a.imul64_rr(Rdx, Rcx);
    a.mov_ri64(Rcx, MAX as u64 + p.carry_max as u64);
    a.add_rr(Rdx, Rcx);
    a.sar_imm(Rdx, p.bits);
    a.sub_rr(Rax, Rdx);
    a.jcc(Cc::B, scalar);
    a.lea_sib(Rsi, Rsp, Rdi, 4, ACC);
    a.lea(R10, Rdi, if diagonal { -1 } else { 0 });
    a.mov32_rr(Rcx, R10);
    a.buf.emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x7c, 0xe0]); // vpbroadcastd zmm28,eax
    a.xor32_rr(Rax, Rax);
    let check = a.buf.new_label();
    a.buf.bind(check);
    a.sub_ri32(Rcx, 16);
    a.cmov64(Cc::B, Rcx, Rax);
    a.buf
        .emit_bytes(&[0x62, 0xf3, 0x1d, 0x40, 0x1e, 0x0c, 0x8e, 0x01]); // vpcmpltud k1,zmm28,[rsi+rcx*4]
    reject(a, scalar);
    a.test32_rr(Rcx, Rcx);
    a.jcc(Cc::Ne, check);

    // The existing private source and destination arrays have 96 and
    // 160 words. Zero past the live windows, including all unused lanes.
    a.lea_sib(Rsi, Rsi, R10, 4, 0);
    a.buf.emit_bytes(&[0x62, 0x01, 0x05, 0x40, 0xef, 0xff]); // vpxord zmm31,zmm31,zmm31
    a.buf
        .emit_bytes(&[0x62, 0x61, 0x7e, 0x48, 0x7f, 0x3c, 0xbc]); // vmovdqu32 [rsp+4*rdi+0],zmm31
    a.buf
        .emit_bytes(&[0x62, 0x61, 0x7e, 0x48, 0x7f, 0x7c, 0xbc, 0x01]); // vmovdqu32 [rsp+4*rdi+64],zmm31
    a.buf
        .emit_bytes(&[0x62, 0x61, 0x7e, 0x48, 0x7f, 0x7c, 0xbc, 0x02]); // vmovdqu32 [rsp+4*rdi+128],zmm31
    a.buf.emit_bytes(&[0x62, 0x61, 0x7e, 0x48, 0x7f, 0x3e]); // vmovdqu32 [rsi+0],zmm31
    a.buf
        .emit_bytes(&[0x62, 0x61, 0x7e, 0x48, 0x7f, 0x7e, 0x01]); // vmovdqu32 [rsi+64],zmm31
    a.buf
        .emit_bytes(&[0x62, 0x61, 0x7e, 0x48, 0x7f, 0x7e, 0x02]); // vmovdqu32 [rsi+128],zmm31
    a.buf
        .emit_bytes(&[0x62, 0x61, 0x7e, 0x48, 0x7f, 0x7e, 0x03]); // vmovdqu32 [rsi+192],zmm31
    a.lea(Rsi, Rsp, ACC);
    a.buf
        .emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x04, 0x24]); // vpmovzxdq zmm16,[rsp+0]
    a.buf
        .emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x4c, 0x24, 0x01]); // vpmovzxdq zmm17,[rsp+32]
    a.buf
        .emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x54, 0x24, 0x02]); // vpmovzxdq zmm18,[rsp+64]
    a.buf
        .emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x5c, 0x24, 0x03]); // vpmovzxdq zmm19,[rsp+96]
    a.buf
        .emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x64, 0x24, 0x04]); // vpmovzxdq zmm20,[rsp+128]
    a.buf
        .emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x6c, 0x24, 0x05]); // vpmovzxdq zmm21,[rsp+160]
    a.buf.emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x36]); // vpmovzxdq zmm22,[rsi+0]
    a.buf
        .emit_bytes(&[0x62, 0xe2, 0x7d, 0x48, 0x35, 0x7e, 0x01]); // vpmovzxdq zmm23,[rsi+32]
    a.buf
        .emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x35, 0x46, 0x02]); // vpmovzxdq zmm24,[rsi+64]
    a.buf
        .emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x35, 0x4e, 0x03]); // vpmovzxdq zmm25,[rsi+96]
    a.buf
        .emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x35, 0x56, 0x04]); // vpmovzxdq zmm26,[rsi+128]
    a.buf
        .emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x35, 0x5e, 0x05]); // vpmovzxdq zmm27,[rsi+160]
    a.xor32_rr(R8, R8);
}

// No live scalar value uses ZMM16..31. Each column has at most 48
// products below 2^57 plus a small integer and the previous carry.
fn products(a: &mut X64Asm<'_>, vectors: u8) {
    a.buf.emit_bytes(&[0x62, 0x42, 0x7d, 0x48, 0x7c, 0xe1]); // vpbroadcastd zmm28,r9d
    for i in 0..vectors {
        // vpmuludq zmm29,zmm28,source[i] then vpaddq acc[i],acc[i],zmm29.
        vector(a, 1, 0xf4, 29, 28, 16 + i);
        vector(a, 1, 0xd4, 22 + i, 22 + i, 29);
    }
}

// Register-only EVEX.512.66.W1 instructions on zmm16..31. The map
// selects 0F or 0F3A. Register extension and vvvv bits are inverted.
fn vector(a: &mut X64Asm<'_>, map: u8, op: u8, dst: u8, left: u8, right: u8) {
    debug_assert!([dst, left, right].iter().all(|v| (16..32).contains(v)));
    let ext = (!dst & 8) << 4 | (!right & 8) << 2;
    let vvvv = (!left & 15) << 3;
    a.buf.emit_bytes(&[
        0x62,
        ext | map,
        0x85 | vvvv,
        0x40,
        op,
        0xc0 | (dst & 7) << 3 | (right & 7),
    ]);
}

fn advance(a: &mut X64Asm<'_>, base: u8, vectors: u8, tail: u8, words: u8) {
    for i in 0..vectors {
        let v = base + i;
        let next = if i + 1 == vectors { tail } else { v + 1 };
        vector(a, 3, 3, v, next, v); // valignq v,next,v,words
        a.buf.emit_u8(words);
    }
}

// Keep a shorter row in three vectors. Only the leading word(s) are
// consumed, and the unused high lanes never contribute to a low one.
fn rows(a: &mut X64Asm<'_>, emit: impl Fn(&mut X64Asm<'_>, u8)) {
    let wide = a.buf.new_label();
    let done = a.buf.new_label();
    a.cmp32_ri(Rdi, 24);
    a.jcc(Cc::A, wide);
    emit(a, 3);
    a.jmp(done);
    a.buf.bind(wide);
    emit(a, 6);
    a.buf.bind(done);
}

fn digit(a: &mut X64Asm<'_>, offset: i32) {
    a.mov32_rr(Rdx, R8);
    a.and32_ri(Rdx, MASK);
    a.mov_mr32(Rsi, offset, Rdx);
    a.sar_imm(R8, 28);
}

// ZMM16..21 hold zero-extended source words. ZMM22..27 accumulate
// columns ahead of the scalar carry in R8. Once a row contributes to
// its first two columns, no future row can change either digit.
pub(super) fn diagonal(
    a: &mut X64Asm<'_>,
    p: ProductCall,
    scale: u32,
    miss: Label,
    done: Label,
    scratch: Scratch,
) {
    let scalar = a.buf.new_label();
    if scratch.columns == Backend::Avx2
        && std::env::var_os("IBEX_JIT_NO_AVX2_DIAGONAL").is_some()
    {
        a.buf.bind(scalar);
        return;
    }
    #[cfg(test)]
    crate::arch::x86_64_products::EMITTED_DIAGONAL_COLUMNS.set(true);
    if scratch.columns == Backend::Avx2 {
        avx2::emit(a, p, Some(scale), scalar, done);
        a.buf.bind(scalar);
        return;
    }
    start(a, p, true, scalar);

    a.mov_rr(Rbx, Rsp);
    rows(a, |a, vectors| {
        let row = a.buf.new_label();
        a.buf.bind(row);
        a.mov_rm32(Rax, Rbx, 0);
        a.imul32_rri(R9, Rax, scale);
        if p.masked {
            a.and32_ri(R9, MASK);
        }
        a.imul64_rr(Rax, Rax);
        // The diagonal is unscaled. Its original single-step carry excludes
        // the part already owed to the next column by earlier rows.
        a.mov_rr(Rcx, Rax);
        a.buf.emit_bytes(&[0x62, 0xe1, 0xfd, 0x08, 0x7e, 0xf0]); // vmovq rax,xmm22
        a.add_rr(R8, Rax);
        a.mov32_rr(Rdx, R8);
        a.and32_ri(Rdx, MASK);
        a.add_rr(Rdx, Rcx);
        a.sar_imm(Rdx, 28);
        a.mov_mr32(Rsp, FIRST + PAD, Rdx);
        a.add_rr(R8, Rcx);
        digit(a, 0);
        products(a, vectors);
        a.buf
            .emit_bytes(&[0x62, 0xe3, 0xfd, 0x08, 0x16, 0xf2, 0x01]); // vpextrq rdx,xmm22,1
        a.add_rr(R8, Rdx);
        digit(a, 4);
        a.buf
            .emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x35, 0x76, vectors]); // vpmovzxdq zmm30,[rsi+32*vectors]
        advance(a, 22, vectors, 30, 2);
        advance(a, 16, vectors, 31, 1);
        a.add_ri32(Rsi, 8);
        a.add_ri32(Rbx, 4);
        a.sub_ri32(R10, 1);
        a.jcc(Cc::Ne, row);
    });
    a.mov_rm32(Rdx, Rsi, 0);
    a.add_rr(R8, Rdx);
    a.cmp64_ri(R8, MAX);
    a.jcc(Cc::A, miss);
    a.mov_mr32(Rsi, 0, R8);
    a.cvtsi2sd_r32(F_SCR0, R8);
    a.jmp(done);
    a.buf.bind(scalar);
}

pub(super) struct Split {
    pub low: i32,
    pub high: i32,
    pub again: i32,
    pub middle: i32,
    pub mask: i32,
    pub shift: u8,
}

pub(super) fn sliding(a: &mut X64Asm<'_>, p: ProductCall, s: Split, done: Label, scratch: Scratch) {
    let scalar = a.buf.new_label();
    // Modulo 2^28, products of two high halves vanish. Require both
    // live masks and the repeated low coefficient to match this identity.
    a.mov_rm32(R11, Rsp, s.low);
    a.mov_rm32(Rax, Rsp, s.again);
    a.cmp32_rr(R11, Rax);
    a.jcc(Cc::Ne, scalar);
    a.mov_rm32(Rax, Rsp, s.mask);
    a.cmp32_ri(Rax, MAX);
    a.jcc(Cc::Ne, scalar);
    a.mov_rm32(Rax, Rsp, s.middle);
    a.and32_ri(Rax, MASK >> s.shift);
    a.cmp32_ri(Rax, MAX >> s.shift);
    a.jcc(Cc::Ne, scalar);
    a.mov_rm32(Rax, Rsp, s.high);
    a.shl32_imm(Rax, s.shift);
    a.add32_rr(R11, Rax);
    if scratch.columns == Backend::Avx2
        && std::env::var_os("IBEX_JIT_NO_AVX2_SLIDING").is_some()
    {
        a.buf.bind(scalar);
        return;
    }
    #[cfg(test)]
    crate::arch::x86_64_products::EMITTED_SLIDING_COLUMNS.set(true);
    if scratch.columns == Backend::Avx2 {
        avx2::emit(a, p, None, scalar, done);
        a.buf.bind(scalar);
        return;
    }
    start(a, p, false, scalar);

    a.mov_rm32(Rbx, Rsp, 0);
    rows(a, |a, vectors| {
        let row = a.buf.new_label();
        a.buf.bind(row);
        a.buf.emit_bytes(&[0x62, 0xe1, 0xfd, 0x08, 0x7e, 0xf0]); // vmovq rax,xmm22
        a.add_rr(R8, Rax);
        // The mask after multiplication discards the delayed high bits
        // of this column. The product consumed here is therefore exactly
        // the one formed from the normalized leading word.
        a.mov32_rr(R9, R8);
        a.imul32_rr(R9, R11);
        a.and32_ri(R9, MASK);
        products(a, vectors);
        a.imul64_rr(R9, Rbx);
        a.add_rr(R8, R9);
        digit(a, 0);
        a.buf
            .emit_bytes(&[0x62, 0x61, 0x7d, 0x08, 0x6e, 0x76, vectors * 8]); // vmovd xmm30,[rsi+32*vectors]
        advance(a, 22, vectors, 30, 1);
        a.add_ri32(Rsi, 4);
        a.sub_ri32(R10, 1);
        a.jcc(Cc::Ne, row);
    });
    // Save the last untouched read and finish the high columns. Reuse
    // the source buffer now that all products have been formed.
    a.mov_rm32_sib(Rdx, Rsi, Rdi, 4, -4);
    a.buf
        .emit_bytes(&[0x62, 0xe1, 0xfe, 0x48, 0x7f, 0x34, 0x24]); // vmovdqu64 [rsp+0],zmm22
    a.buf
        .emit_bytes(&[0x62, 0xe1, 0xfe, 0x48, 0x7f, 0x7c, 0x24, 0x01]); // vmovdqu64 [rsp+64],zmm23
    a.buf
        .emit_bytes(&[0x62, 0x61, 0xfe, 0x48, 0x7f, 0x44, 0x24, 0x02]); // vmovdqu64 [rsp+128],zmm24
    a.buf
        .emit_bytes(&[0x62, 0x61, 0xfe, 0x48, 0x7f, 0x4c, 0x24, 0x03]); // vmovdqu64 [rsp+192],zmm25
    a.buf
        .emit_bytes(&[0x62, 0x61, 0xfe, 0x48, 0x7f, 0x54, 0x24, 0x04]); // vmovdqu64 [rsp+256],zmm26
    a.buf
        .emit_bytes(&[0x62, 0x61, 0xfe, 0x48, 0x7f, 0x5c, 0x24, 0x05]); // vmovdqu64 [rsp+320],zmm27
    a.xor32_rr(Rcx, Rcx);
    let finish = a.buf.new_label();
    a.buf.bind(finish);
    a.mov_rm64_sib(Rax, Rsp, Rcx, 8, 0);
    a.add_rr(R8, Rax);
    a.mov32_rr(Rax, R8);
    a.and32_ri(Rax, MASK);
    a.mov_mr32_sib(Rsi, Rcx, 4, 0, Rax);
    a.sar_imm(R8, 28);
    a.add_ri32(Rcx, 1);
    a.cmp32_rr(Rcx, Rdi);
    a.jcc(Cc::B, finish);
    a.jmp(done);
    a.buf.bind(scalar);
}
// Source and destination are disjoint here. For a short final chunk,
// repeat the first full vector instead of reading past a backing. All
// private stores and final published small integer stores are idempotent.
pub(super) enum Transfer {
    Source {
        bound: i32,
        doubles: bool,
        miss: Label,
    },
    Destination(Label),
    Publish,
}

pub(super) fn transfer(a: &mut X64Asm<'_>, scratch: Scratch, kind: Transfer, done: Label) {
    if scratch.columns == Backend::Avx2 {
        if std::env::var_os("IBEX_JIT_NO_AVX2_TRANSFER").is_none() {
            avx2::transfer(a, kind, done);
        }
        return;
    }
    use Transfer::*;
    let doubles = matches!(kind, Source { doubles: true, .. });
    let source = matches!(kind, Source { .. });
    let width = if doubles { 8 } else { 16 };
    let scalar = a.buf.new_label();
    a.cmp32_ri(Rcx, width);
    a.jcc(Cc::B, scalar);
    a.lea(R9, Rsp, if source { 0 } else { ACC });
    a.lea(
        R10,
        Rsi,
        if doubles {
            DA_OFF_DATA as i32
        } else {
            SVA_OFF_DATA as i32
        },
    );
    if !doubles {
        a.mov_ri32(Rdx, SV_TAG_SMI as i32);
        a.buf.emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x7c, 0xe2]); // vpbroadcastd zmm28,edx
        if !matches!(kind, Publish) {
            a.mov_ri32(Rdx, i32::MIN | SV_TAG_MASK as i32);
            a.buf.emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x7c, 0xea]); // vpbroadcastd zmm29,edx
        }
    }
    let check = matches!(kind,Source{bound,..} if bound<MAX || doubles);
    if let Source { bound, .. } = kind
        && check
    {
        a.mov_ri32(Rdx, bound);
        a.buf.emit_bytes(&[0x62, 0x62, 0x7d, 0x48, 0x7c, 0xf2]); // vpbroadcastd zmm30,edx
    }
    let next = a.buf.new_label();
    a.xor32_rr(Rax, Rax);
    a.buf.bind(next);
    a.sub_ri32(Rcx, width);
    a.cmov64(Cc::B, Rcx, Rax);
    match kind {
        Publish => {
            a.buf
                .emit_bytes(&[0x62, 0xc1, 0x7e, 0x48, 0x6f, 0x04, 0x89]); // vmovdqu32 zmm16,[r9+rcx*4]
            a.buf
                .emit_bytes(&[0x62, 0xb1, 0x7d, 0x40, 0x72, 0xf0, 0x03]); // vpslld zmm16,zmm16,3
            a.buf.emit_bytes(&[0x62, 0x81, 0x7d, 0x40, 0xeb, 0xc4]); // vpord zmm16,zmm16,zmm28
            a.buf
                .emit_bytes(&[0x62, 0xc1, 0x7e, 0x48, 0x7f, 0x04, 0x8a]); // vmovdqu32 [r10+rcx*4],zmm16
        }
        Source {
            miss,
            doubles: true,
            ..
        } => {
            a.buf
                .emit_bytes(&[0x62, 0xc1, 0xfd, 0x48, 0x10, 0x04, 0xca]); // vmovupd zmm16,[r10+rcx*8]
            a.buf.emit_bytes(&[0x62, 0xa1, 0xfd, 0x48, 0xe6, 0xc8]); // vcvttpd2dq ymm17,zmm16
            a.buf.emit_bytes(&[0x62, 0xa1, 0x7e, 0x48, 0xe6, 0xd1]); // vcvtdq2pd zmm18,ymm17
            a.buf
                .emit_bytes(&[0x62, 0xb3, 0x7d, 0x40, 0x1f, 0xca, 0x04]); // vpcmpneqd k1,zmm16,zmm18
            reject(a, miss);
            a.buf
                .emit_bytes(&[0x62, 0x93, 0x75, 0x20, 0x1e, 0xce, 0x06]); // vpcmpnleud k1,ymm17,ymm30
            reject(a, miss);
            a.buf
                .emit_bytes(&[0x62, 0xc1, 0x7e, 0x28, 0x7f, 0x0c, 0x89]); // vmovdqu32 [r9+rcx*4],ymm17
        }
        Source { miss, .. } | Destination(miss) => {
            a.buf
                .emit_bytes(&[0x62, 0xc1, 0x1d, 0x40, 0xef, 0x04, 0x8a]); // vpxord zmm16,zmm28,[r10+rcx*4]
            a.buf.emit_bytes(&[0x62, 0x92, 0x7d, 0x40, 0x27, 0xcd]); // vptestmd k1,zmm16,zmm29
            reject(a, miss);
            a.buf
                .emit_bytes(&[0x62, 0xb1, 0x7d, 0x40, 0x72, 0xd0, 0x03]); // vpsrld zmm16,zmm16,3
            if check {
                a.buf
                    .emit_bytes(&[0x62, 0x93, 0x7d, 0x40, 0x1e, 0xce, 0x06]); // vpcmpnleud k1,zmm16,zmm30
                reject(a, miss);
            }
            a.buf
                .emit_bytes(&[0x62, 0xc1, 0x7e, 0x48, 0x7f, 0x04, 0x89]); // vmovdqu32 [r9+rcx*4],zmm16
        }
    }
    a.test32_rr(Rcx, Rcx);
    a.jcc(Cc::Ne, next);
    a.jmp(done);
    a.buf.bind(scalar);
}
fn reject(a: &mut X64Asm<'_>, miss: Label) {
    a.buf.emit_bytes(&[0xc5, 0xf8, 0x98, 0xc9]); // kortestw k1,k1
    a.jcc(Cc::Ne, miss);
}
