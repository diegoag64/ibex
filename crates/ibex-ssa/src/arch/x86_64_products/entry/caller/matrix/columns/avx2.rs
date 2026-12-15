//! @ref LLP 0032.003#2.2 — bounded AVX2 columns in private matrix storage.
#[cfg(test)]
mod tests;
use super::*;
use std::arch::x86_64::*;

// The matrix prologue saved all live GPRs. The SysV leaf
// preserves RBX and the VM registers. Save every low XMM half, including
// the scalar fallback's limit. No VM, roots or guest slots enter the leaf.
pub(super) fn emit(
    a: &mut X64Asm<'_>,
    p: ProductCall,
    scale: Option<u32>,
    scalar: Label,
    done: Label,
) {
    use crate::arch::x86_64_enc::Xmm::*;
    let regs = [
        Xmm0, Xmm1, Xmm2, Xmm3, Xmm4, Xmm5, Xmm6, Xmm7, Xmm8, Xmm9, Xmm10, Xmm11, Xmm12, Xmm13,
        Xmm14, Xmm15,
    ];
    a.cmp32_ri(Rdi, 17);
    a.jcc(Cc::B, scalar);
    a.cmp32_ri(Rdi, 37);
    a.jcc(Cc::A, scalar);
    a.mov_ri32(Rax, MAX);
    a.cvtsi2sd_r32(F_SCR0, Rax);
    a.ucomisd(F_SCR1, F_SCR0);
    a.jcc(Cc::Be, scalar);
    a.mov_rr(Rbx, Rsp);
    a.mov32_rr(Rdx, Rdi);
    a.mov_rr(Rdi, Rsp);
    a.lea(Rsi, Rsp, LIMIT * 4);
    if let Some(scale) = scale {
        a.mov_ri32(Rcx, scale as i32);
    } else {
        a.mov32_rr(Rcx, R11);
    }
    a.mov_ri32(R9, p.bound);
    a.mov_ri32(R8, p.carry_max);
    a.mov_ri64(Rax, !15u64);
    a.and_rr(Rsp, Rax);
    a.sub_ri32(Rsp, 256);
    for (i, r) in regs.iter().enumerate() {
        a.movdqu_mr(Rsp, i as i32 * 16, *r);
    }
    let target = match (scale, p.masked) {
        (None, _) => leaf::<false, true> as *const (),
        (Some(_), true) => leaf::<true, true> as *const (),
        (Some(_), false) => leaf::<true, false> as *const (),
    };
    a.mov_ri64(Rax, target as u64);
    a.call_leaf(Rax, true);
    for (i, r) in regs.iter().enumerate() {
        a.movdqu_rm(*r, Rsp, i as i32 * 16);
    }
    a.mov_rr(Rsp, Rbx);
    a.mov_rm32(Rdi, Rsp, COUNT);
    a.cmp32_ri(Rax, -1);
    a.jcc(Cc::E, scalar);
    a.mov32_rr(Rdx, Rax);
    if scale.is_some() {
        a.sar_imm(Rax, 32);
        a.mov_mr32(Rsp, FIRST, Rax);
        a.mov_rm32_sib(Rax, Rsp, Rdi, 8, LIMIT * 4 - 8);
        a.cvtsi2sd_r32(F_SCR0, Rax);
    }
    a.jmp(done);
}

// x and d are disjoint buffers of 64 and 128 u32s. The emitter has
// validated 17..=37 words and 2*n-DIAGONAL destination words, the
// factor, limit, fuel and ordinary entry guards. Reject before *any*
// write so a failed preflight can retry the original ordered rows.
#[target_feature(enable = "avx2")]
unsafe extern "C" fn leaf<const DIAGONAL: bool, const MASKED: bool>(
    x: *const u32,
    d: *mut u32,
    n: u32,
    mult: u32,
    carry_max: u32,
    bound: u32,
) -> u64 {
    unsafe {
        let n = n as usize;
        let end = n * 2 - usize::from(DIAGONAL);
        let factor = if MASKED { MASK } else { bound };
        let carry =
            (u64::from(*x.add(n - 1)) * u64::from(factor) + u64::from(MASK) + u64::from(carry_max))
                >> 28;
        if carry > u64::from(MASK) {
            return u64::MAX;
        }
        let limit = _mm256_set1_epi32(MAX - carry as i32);
        // The last full group overlaps. All input lanes are nonnegative.
        let mut i = end;
        loop {
            i = (i - 8).max(n);
            let words = _mm256_loadu_si256(d.add(i).cast());
            let high = _mm256_cmpgt_epi32(words, limit);
            if _mm256_movemask_epi8(high) != 0 {
                return u64::MAX;
            }
            if i == n {
                break;
            }
        }
        let old = *d.add(end - 1);
        let first = if DIAGONAL {
            diagonal(x, d, n, mult, MASKED)
        } else {
            if n <= 21 {
                sliding::<6>(x, d, n, mult);
            } else {
                sliding::<10>(x, d, n, mult);
            }
            0
        };
        (u64::from(first) << 32) | u64::from(old)
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn sliding<const K: usize>(x: *const u32, d: *mut u32, n: usize, mult: u32) {
    unsafe {
        // Source offsets range from -3 to 4*K-1. Retiring a full
        // group reads at most 4*K padded destination words.
        std::ptr::write_bytes(d.add(2 * n), 0, 4 * K);
        let mut expanded = std::mem::MaybeUninit::<[u64; 44]>::uninit();
        let base = expanded.as_mut_ptr().cast::<u64>();
        std::ptr::write_bytes(base, 0, 4);
        let a = base.add(4);
        std::ptr::write_bytes(a.add(n), 0, 4 * K - n);
        for k in 0..n {
            *a.add(k) = *x.add(k) as u64;
        }
        let mut acc = [_mm256_setzero_si256(); K];
        for (k, v) in acc.iter_mut().enumerate() {
            *v = _mm256_cvtepu32_epi64(_mm_loadu_si128(d.add(k * 4).cast()));
        }
        let mut i = 0;
        let mut carry = 0_u64;
        // A four-row group shifts the padded source, then retires a
        // whole register. Earlier lanes within the group are dead.
        macro_rules! step {
            ($s:literal) => {{
                let mut digit = carry + _mm256_extract_epi64::<$s>(acc[0]) as u64;
                let f = (digit as u32).wrapping_mul(mult) & MASK;
                let fac = _mm256_set1_epi32(f as i32);
                let src = a.sub($s);
                add(&mut acc, src, fac);
                digit += f as u64 * (*x as u64);
                *d.add(i + $s) = digit as u32 & MASK;
                carry = digit >> 28;
                if i + $s + 1 == n {
                    break;
                }
            }};
        }
        loop {
            step!(0);
            step!(1);
            step!(2);
            step!(3);
            rotate(&mut acc, d.add(i + 4 * K));
            i += 4;
        }
        // K*4 >= n+3. If n is divisible by four the last
        // untouched word may sit just beyond the final window.
        for (k, v) in acc.iter().enumerate() {
            _mm256_storeu_si256(a.add(4 * k).cast(), *v);
        }
        for k in n..2 * n {
            carry += if k - i < 4 * K {
                *a.add(k - i)
            } else {
                *d.add(k) as u64
            };
            *d.add(k) = carry as u32 & MASK;
            carry >>= 28;
        }
    }
}

// The caller checked n in 17..=37, x[..n] and d[..2*n-1] in disjoint
// private buffers, the factor bound, limit and carry headroom. It saves
// the old last destination. Return the final single-product carry.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn diagonal(x: *const u32, d: *mut u32, n: usize, scale: u32, masked: bool) -> u32 {
    unsafe {
        let factor_mask = if masked { MASK } else { u32::MAX };
        if n <= 21 {
            rows::<6>(x, d, n, scale, factor_mask)
        } else {
            rows::<10>(x, d, n, scale, factor_mask)
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn rows<const K: usize>(
    x: *const u32,
    d: *mut u32,
    n: usize,
    scale: u32,
    factor_mask: u32,
) -> u32 {
    unsafe {
        // For each pair starting at i the window covers 2*i..2*i+4*K.
        // 4*K >= n+1 and i <= n-2. Pad the dead lanes within the
        // 128-word private destination and widen x with zeros on both sides.
        std::ptr::write_bytes(d.add(2 * n - 1), 0, 4 * K);
        let mut expanded = std::mem::MaybeUninit::<[u64; 80]>::uninit();
        let base = expanded.as_mut_ptr().cast::<u64>();
        *base = 0;
        let a = base.add(1);
        std::ptr::write_bytes(a.add(n), 0, 4 * K);
        for k in 0..n {
            *a.add(k) = u64::from(*x.add(k));
        }
        let mut acc = [_mm256_setzero_si256(); K];
        for (k, v) in acc.iter_mut().enumerate() {
            *v = _mm256_cvtepu32_epi64(_mm_loadu_si128(d.add(4 * k).cast()));
        }
        let mut carry = 0_u64;
        let mut i = 0;
        // A lane at offset j in row i+s multiplies x[i+j-s].
        // Retire the unscaled diagonal before the scaled suffix adds
        // into its dead lane. Each live column sums at most 37 products
        // below 2^57 plus a small integer and a carry below 2^35.
        macro_rules! step {
            ($s:literal) => {{
                let word = *x.add(i + $s);
                let square = u64::from(word) * u64::from(word);
                let before = carry + _mm256_extract_epi64::<{ 2 * $s }>(acc[0]) as u64;
                let even = before + square;
                *d.add(2 * (i + $s)) = even as u32 & MASK;
                let fac = _mm256_set1_epi32((word * scale & factor_mask) as i32);
                let src = a.add(i).sub($s);
                add(&mut acc, src, fac);
                let odd = (even >> 28) + _mm256_extract_epi64::<{ 2 * $s + 1 }>(acc[0]) as u64;
                *d.add(2 * (i + $s) + 1) = odd as u32 & MASK;
                carry = odd >> 28;
                if i + $s + 2 == n {
                    // High bits of 'before' belong to earlier rows.
                    break (((before & u64::from(MASK)) + square) >> 28) as u32;
                }
            }};
        }
        let first = loop {
            step!(0);
            step!(1);
            rotate(&mut acc, d.add(2 * i + 4 * K));
            i += 2;
        };
        // The last adjacent destination has no product of its own.
        *d.add(2 * n - 2) += carry as u32;
        first
    }
}

// AVX2 has 16 vector registers. Keep these widening multiplies folded
// with their loads so the compiler never needs all the operands at once.
#[inline]
#[target_feature(enable = "avx2")]
unsafe fn add<const K: usize>(acc: &mut [__m256i; K], src: *const u64, fac: __m256i) {
    unsafe {
        macro_rules! lane {
            ($k:literal) => {{
                std::arch::asm!(
                    "vpmuludq {tmp}, {f}, ymmword ptr [{p} + {disp}]",
                    "vpaddq {sum}, {sum}, {tmp}",
                    p = in(reg) src, disp = const ($k * 32), f = in(ymm_reg) fac,
                    tmp = out(ymm_reg) _, sum = inout(ymm_reg) acc[$k],
                    options(pure, readonly, nostack, preserves_flags)
                );
            }}
        }
        lane!(0);
        lane!(1);
        lane!(2);
        lane!(3);
        lane!(4);
        lane!(5);
        if K == 10 {
            lane!(6);
            lane!(7);
            lane!(8);
            lane!(9);
        }
    }
}

#[inline]
#[target_feature(enable = "avx2")]
unsafe fn rotate<const K: usize>(acc: &mut [__m256i; K], tail: *const u32) {
    unsafe {
        // Spelling out the shift keeps the columns in registers.
        acc[0] = acc[1];
        acc[1] = acc[2];
        acc[2] = acc[3];
        acc[3] = acc[4];
        acc[4] = acc[5];
        if K == 10 {
            acc[5] = acc[6];
            acc[6] = acc[7];
            acc[7] = acc[8];
            acc[8] = acc[9];
        }
        acc[K - 1] = _mm256_cvtepu32_epi64(_mm_loadu_si128(tail.cast()));
    }
}

// Validate or publish a complete vector at a time. Repeat the first
// lanes for a partial group, so even the last access stays in bounds.
// The scalar checks handle tagged sources with a tighter factor bound.
pub(super) fn transfer(a: &mut X64Asm<'_>, kind: Transfer, done: Label) {
    use crate::arch::x86_64_enc::Xmm::{Xmm12, Xmm13};
    use Transfer::*;
    let (source, doubles, miss) = match kind {
        Source {
            bound,
            doubles: false,
            ..
        } if bound < MAX => return,
        Source { doubles, miss, .. } => (true, doubles, Some(miss)),
        Destination(miss) => (false, false, Some(miss)),
        Publish => (false, false, None),
    };
    let width = if doubles { 4 } else { 8 };
    let scalar = a.buf.new_label();
    let fail = a.buf.new_label();
    a.cmp32_ri(Rcx, width);
    a.jcc(Cc::B, scalar);
    a.lea(R9, Rsp, if source { 0 } else { LIMIT * 4 });
    a.lea(
        R10,
        Rsi,
        if doubles {
            DA_OFF_DATA as i32
        } else {
            SVA_OFF_DATA as i32
        },
    );
    if miss.is_some() {
        a.sub_ri32(Rsp, 32);
        a.movdqu_mr(Rsp, 0, Xmm13);
        if doubles {
            a.movdqu_mr(Rsp, 16, Xmm12);
        }
    }
    let finish = |a: &mut X64Asm<'_>| {
        a.buf.emit_bytes(&[0xc5, 0xf8, 0x77]); // vzeroupper
        if miss.is_some() {
            a.movdqu_rm(Xmm13, Rsp, 0);
            if doubles {
                a.movdqu_rm(Xmm12, Rsp, 16);
            }
            a.add_ri32(Rsp, 32);
        }
    };
    if let Source {
        bound,
        doubles: true,
        ..
    } = kind
    {
        a.mov_ri32(Rdx, bound);
        a.buf.emit_bytes(&[0xc5, 0x79, 0x6e, 0xe2]); // vmovd xmm12,edx
        a.buf.emit_bytes(&[0xc4, 0x42, 0x79, 0x58, 0xe4]); // vpbroadcastd xmm12,xmm12
    } else {
        a.mov_ri32(Rdx, SV_TAG_SMI as i32);
        a.buf.emit_bytes(&[0xc5, 0x79, 0x6e, 0xfa]); // vmovd xmm15,edx
        a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x58, 0xff]); // vpbroadcastd ymm15,xmm15
        if miss.is_some() {
            a.mov_ri32(Rdx, i32::MIN | SV_TAG_MASK as i32);
            a.buf.emit_bytes(&[0xc5, 0x79, 0x6e, 0xea]); // vmovd xmm13,edx
            a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x58, 0xed]); // vpbroadcastd ymm13,xmm13
        }
    }
    let next = a.buf.new_label();
    a.xor32_rr(Rax, Rax);
    a.buf.bind(next);
    a.sub_ri32(Rcx, width);
    a.cmov64(Cc::B, Rcx, Rax);
    match kind {
        Publish => {
            a.buf.emit_bytes(&[0xc4, 0x41, 0x7e, 0x6f, 0x34, 0x89]); // vmovdqu ymm14,[r9+rcx*4]
            a.buf.emit_bytes(&[0xc4, 0xc1, 0x0d, 0x72, 0xf6, 0x03]); // vpslld ymm14,ymm14,0x3
            a.buf.emit_bytes(&[0xc4, 0x41, 0x0d, 0xeb, 0xf7]); // vpor ymm14,ymm14,ymm15
            a.buf.emit_bytes(&[0xc4, 0x41, 0x7e, 0x7f, 0x34, 0x8a]); // vmovdqu [r10+rcx*4],ymm14
        }
        Source { doubles: true, .. } => {
            // Require a bitwise round trip, including the sign of zero,
            // then compare the four resulting words as unsigned integers.
            a.buf.emit_bytes(&[0xc4, 0x41, 0x7d, 0x10, 0x34, 0xca]); // vmovupd ymm14,[r10+rcx*8]
            a.buf.emit_bytes(&[0xc4, 0x41, 0x7d, 0xe6, 0xfe]); // vcvttpd2dq xmm15,ymm14
            a.buf.emit_bytes(&[0xc4, 0x41, 0x7e, 0xe6, 0xef]); // vcvtdq2pd ymm13,xmm15
            a.buf.emit_bytes(&[0xc4, 0x41, 0x0d, 0xef, 0xed]); // vpxor ymm13,ymm14,ymm13
            a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x17, 0xed]); // vptest ymm13,ymm13
            a.jcc(Cc::Ne, fail);
            a.buf.emit_bytes(&[0xc4, 0x42, 0x01, 0x3b, 0xec]); // vpminud xmm13,xmm15,xmm12
            a.buf.emit_bytes(&[0xc4, 0x41, 0x01, 0xef, 0xed]); // vpxor xmm13,xmm15,xmm13
            a.buf.emit_bytes(&[0xc4, 0x42, 0x79, 0x17, 0xed]); // vptest xmm13,xmm13
            a.jcc(Cc::Ne, fail);
            a.buf.emit_bytes(&[0xc4, 0x41, 0x7a, 0x7f, 0x3c, 0x89]); // vmovdqu [r9+rcx*4],xmm15
        }
        _ => {
            a.buf.emit_bytes(&[0xc4, 0x41, 0x05, 0xef, 0x34, 0x8a]); // vpxor ymm14,ymm15,[r10+rcx*4]
            a.buf.emit_bytes(&[0xc4, 0x42, 0x7d, 0x17, 0xf5]); // vptest ymm14,ymm13
            a.jcc(Cc::Ne, fail);
            a.buf.emit_bytes(&[0xc4, 0xc1, 0x0d, 0x72, 0xd6, 0x03]); // vpsrld ymm14,ymm14,0x3
            a.buf.emit_bytes(&[0xc4, 0x41, 0x7e, 0x7f, 0x34, 0x89]); // vmovdqu [r9+rcx*4],ymm14
        }
    }
    a.test32_rr(Rcx, Rcx);
    a.jcc(Cc::Ne, next);
    finish(a);
    a.jmp(done);
    a.buf.bind(fail);
    if let Some(miss) = miss {
        finish(a);
        a.jmp(miss);
    }
    a.buf.bind(scalar);
}
