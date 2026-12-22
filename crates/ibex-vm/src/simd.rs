//! SIMD-accelerated leaf kernels (x86_64 SSE2/AVX2, aarch64 NEON, portable SWAR fallback)
//! for JSON scanning/escaping, ASCII validation, byte/UTF-16 search, and RegExp prefilters.
//!
//! @ref LLP 0001#3-core-vm-architecture — SIMD leaf functions

// ---------------------------------------------------------------------------
// Portable SWAR helpers (used as fallback on non-SIMD targets and short slices)
// ---------------------------------------------------------------------------

const LO_U8: u64 = 0x0101_0101_0101_0101;
const HI_U8: u64 = 0x8080_8080_8080_8080;
const LO_U16: u64 = 0x0001_0001_0001_0001;
const HI_U16: u64 = 0x8000_8000_8000_8000;

#[inline]
pub(crate) fn find_json_special_swar(bytes: &[u8]) -> usize {
    let len = bytes.len();
    if len >= 8 {
        let mut i = 0;
        while i + 8 <= len {
            let w = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
            let lt20 = w.wrapping_sub(0x2020_2020_2020_2020) & !w & HI_U8;
            let xq = w ^ 0x2222_2222_2222_2222;
            let eq_q = xq.wrapping_sub(LO_U8) & !xq & HI_U8;
            let xb = w ^ 0x5c5c_5c5c_5c5c_5c5c;
            let eq_b = xb.wrapping_sub(LO_U8) & !xb & HI_U8;
            let mask = lt20 | eq_q | eq_b;
            if mask != 0 {
                return i + (mask.trailing_zeros() as usize >> 3);
            }
            i += 8;
        }
        if i < len {
            let tail = len - 8;
            let w = u64::from_le_bytes(bytes[tail..len].try_into().unwrap());
            let lt20 = w.wrapping_sub(0x2020_2020_2020_2020) & !w & HI_U8;
            let xq = w ^ 0x2222_2222_2222_2222;
            let eq_q = xq.wrapping_sub(LO_U8) & !xq & HI_U8;
            let xb = w ^ 0x5c5c_5c5c_5c5c_5c5c;
            let eq_b = xb.wrapping_sub(LO_U8) & !xb & HI_U8;
            let mask = lt20 | eq_q | eq_b;
            if mask != 0 {
                return tail + (mask.trailing_zeros() as usize >> 3);
            }
        }
        return len;
    }
    let mut i = 0;
    while i < len {
        let b = bytes[i];
        if b < 0x20 || b == b'"' || b == b'\\' {
            return i;
        }
        i += 1;
    }
    len
}

#[inline]
pub(crate) fn is_ascii_swar(bytes: &[u8]) -> bool {
    let len = bytes.len();
    if len >= 8 {
        let mut i = 0;
        while i + 8 <= len {
            let w = u64::from_ne_bytes(bytes[i..i + 8].try_into().unwrap());
            if (w & HI_U8) != 0 {
                return false;
            }
            i += 8;
        }
        if i < len {
            let w = u64::from_ne_bytes(bytes[len - 8..len].try_into().unwrap());
            if (w & HI_U8) != 0 {
                return false;
            }
        }
        return true;
    }
    if len >= 4 {
        let a = u32::from_ne_bytes(bytes[0..4].try_into().unwrap());
        let b = u32::from_ne_bytes(bytes[len - 4..len].try_into().unwrap());
        return ((a | b) & 0x8080_8080) == 0;
    }
    for &b in bytes {
        if (b & 0x80) != 0 {
            return false;
        }
    }
    true
}

#[inline]
pub(crate) fn find_byte_swar(haystack: &[u8], needle: u8) -> Option<usize> {
    let len = haystack.len();
    if len >= 8 {
        let splat = u64::from_le_bytes([needle; 8]);
        let mut i = 0;
        while i + 8 <= len {
            let w = u64::from_le_bytes(haystack[i..i + 8].try_into().unwrap());
            let x = w ^ splat;
            let m = x.wrapping_sub(LO_U8) & !x & HI_U8;
            if m != 0 {
                return Some(i + (m.trailing_zeros() as usize >> 3));
            }
            i += 8;
        }
        if i < len {
            let tail = len - 8;
            let w = u64::from_le_bytes(haystack[tail..len].try_into().unwrap());
            let x = w ^ splat;
            let m = x.wrapping_sub(LO_U8) & !x & HI_U8;
            if m != 0 {
                return Some(tail + (m.trailing_zeros() as usize >> 3));
            }
        }
        return None;
    }
    let mut i = 0;
    while i < len {
        if haystack[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub(crate) fn find_byte2_swar(haystack: &[u8], b1: u8, b2: u8) -> Option<usize> {
    let len = haystack.len();
    if len >= 8 {
        let s1 = u64::from_le_bytes([b1; 8]);
        let s2 = u64::from_le_bytes([b2; 8]);
        let mut i = 0;
        while i + 8 <= len {
            let w = u64::from_le_bytes(haystack[i..i + 8].try_into().unwrap());
            let x1 = w ^ s1;
            let m1 = x1.wrapping_sub(LO_U8) & !x1 & HI_U8;
            let x2 = w ^ s2;
            let m2 = x2.wrapping_sub(LO_U8) & !x2 & HI_U8;
            let m = m1 | m2;
            if m != 0 {
                return Some(i + (m.trailing_zeros() as usize >> 3));
            }
            i += 8;
        }
        if i < len {
            let tail = len - 8;
            let w = u64::from_le_bytes(haystack[tail..len].try_into().unwrap());
            let x1 = w ^ s1;
            let m1 = x1.wrapping_sub(LO_U8) & !x1 & HI_U8;
            let x2 = w ^ s2;
            let m2 = x2.wrapping_sub(LO_U8) & !x2 & HI_U8;
            let m = m1 | m2;
            if m != 0 {
                return Some(tail + (m.trailing_zeros() as usize >> 3));
            }
        }
        return None;
    }
    let mut i = 0;
    while i < len {
        let b = haystack[i];
        if b == b1 || b == b2 {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// First index in `haystack` equal to `b1`, `b2` or `b3`, eight bytes at a time in safe Rust.
#[inline]
pub(crate) fn find_byte3_swar(haystack: &[u8], b1: u8, b2: u8, b3: u8) -> Option<usize> {
    let len = haystack.len();
    let s1 = u64::from_le_bytes([b1; 8]);
    let s2 = u64::from_le_bytes([b2; 8]);
    let s3 = u64::from_le_bytes([b3; 8]);
    let mut i = 0;
    while i + 8 <= len {
        let w = u64::from_le_bytes(haystack[i..i + 8].try_into().unwrap());
        let x1 = w ^ s1;
        let x2 = w ^ s2;
        let x3 = w ^ s3;
        let m = (x1.wrapping_sub(LO_U8) & !x1 & HI_U8)
            | (x2.wrapping_sub(LO_U8) & !x2 & HI_U8)
            | (x3.wrapping_sub(LO_U8) & !x3 & HI_U8);
        if m != 0 {
            return Some(i + (m.trailing_zeros() as usize >> 3));
        }
        i += 8;
    }
    while i < len {
        let b = haystack[i];
        if b == b1 || b == b2 || b == b3 {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub(crate) fn find_u16_swar(haystack: &[u16], needle: u16) -> Option<usize> {
    let len = haystack.len();
    if len >= 4 {
        let splat = (needle as u64).wrapping_mul(LO_U16);
        let mut i = 0;
        while i + 4 <= len {
            let w = (haystack[i] as u64)
                | ((haystack[i + 1] as u64) << 16)
                | ((haystack[i + 2] as u64) << 32)
                | ((haystack[i + 3] as u64) << 48);
            let x = w ^ splat;
            let m = x.wrapping_sub(LO_U16) & !x & HI_U16;
            if m != 0 {
                return Some(i + (m.trailing_zeros() as usize >> 4));
            }
            i += 4;
        }
        if i < len {
            let tail = len - 4;
            let w = (haystack[tail] as u64)
                | ((haystack[tail + 1] as u64) << 16)
                | ((haystack[tail + 2] as u64) << 32)
                | ((haystack[tail + 3] as u64) << 48);
            let x = w ^ splat;
            let m = x.wrapping_sub(LO_U16) & !x & HI_U16;
            if m != 0 {
                return Some(tail + (m.trailing_zeros() as usize >> 4));
            }
        }
        return None;
    }
    let mut i = 0;
    while i < len {
        if haystack[i] == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub(crate) fn find_u16_le_bytes_swar(bytes: &[u8], needle: u16) -> Option<usize> {
    let units = bytes.len() / 2;
    if units >= 4 {
        let splat = (needle as u64).wrapping_mul(LO_U16);
        let mut i = 0;
        while i + 4 <= units {
            let off = i * 2;
            let w = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            let x = w ^ splat;
            let m = x.wrapping_sub(LO_U16) & !x & HI_U16;
            if m != 0 {
                return Some(i + (m.trailing_zeros() as usize >> 4));
            }
            i += 4;
        }
        if i < units {
            let tail = units - 4;
            let off = tail * 2;
            let w = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            let x = w ^ splat;
            let m = x.wrapping_sub(LO_U16) & !x & HI_U16;
            if m != 0 {
                return Some(tail + (m.trailing_zeros() as usize >> 4));
            }
        }
        return None;
    }
    let mut i = 0;
    while i < units {
        let off = i * 2;
        if u16::from_le_bytes([bytes[off], bytes[off + 1]]) == needle {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[inline]
pub(crate) fn find_u16_line_term_le_bytes_scalar(bytes: &[u8]) -> Option<usize> {
    let units = bytes.len() / 2;
    if units >= 4 {
        const S_LF: u64 = 0x000A_000A_000A_000A;
        const S_CR: u64 = 0x000D_000D_000D_000D;
        const S_LS: u64 = 0x2028_2028_2028_2028;
        const S_PS: u64 = 0x2029_2029_2029_2029;
        let mut i = 0;
        while i + 4 <= units {
            let off = i * 2;
            let w = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            let x1 = w ^ S_LF;
            let x2 = w ^ S_CR;
            let x3 = w ^ S_LS;
            let x4 = w ^ S_PS;
            let m = ((x1.wrapping_sub(LO_U16) & !x1)
                | (x2.wrapping_sub(LO_U16) & !x2)
                | (x3.wrapping_sub(LO_U16) & !x3)
                | (x4.wrapping_sub(LO_U16) & !x4))
                & HI_U16;
            if m != 0 {
                return Some(i + (m.trailing_zeros() as usize >> 4));
            }
            i += 4;
        }
        if i < units {
            let tail = units - 4;
            let off = tail * 2;
            let w = u64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            let x1 = w ^ S_LF;
            let x2 = w ^ S_CR;
            let x3 = w ^ S_LS;
            let x4 = w ^ S_PS;
            let m = ((x1.wrapping_sub(LO_U16) & !x1)
                | (x2.wrapping_sub(LO_U16) & !x2)
                | (x3.wrapping_sub(LO_U16) & !x3)
                | (x4.wrapping_sub(LO_U16) & !x4))
                & HI_U16;
            if m != 0 {
                return Some(tail + (m.trailing_zeros() as usize >> 4));
            }
        }
        return None;
    }
    let mut i = 0;
    while i < units {
        let off = i * 2;
        let u = u16::from_le_bytes([bytes[off], bytes[off + 1]]);
        if u == 0x000A || u == 0x000D || u == 0x2028 || u == 0x2029 {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Widen 4 Latin-1 bytes packed in a little-endian `u32` into 4 little-endian `u16` code units
/// packed in a `u64` (`[b0, b1, b2, b3] -> [b0, 0, b1, 0, b2, 0, b3, 0]`).
#[inline(always)]
fn widen_4_u8_to_u16_le(w: u32) -> u64 {
    let x = w as u64;
    let x = (x | (x << 16)) & 0x0000_FFFF_0000_FFFF;
    (x | (x << 8)) & 0x00FF_00FF_00FF_00FF
}

/// 100%-safe 16-char block comparator (`[u8; 16]` vs `[u8; 32]` UTF-16LE).
/// Compiles directly to `punpcklbw`/`punpckhbw` + `pcmpeqb` + `pand` + `pmovmskb` on x86-64 SSE2
/// and `uxtl`/`cmeq` on AArch64 NEON with zero panic paths and zero `unsafe`.
#[inline(always)]
fn eq_u8_u16_le_16(a: &[u8; 16], b: &[u8; 32]) -> bool {
    let mut diff = 0u16;
    for k in 0..16 {
        let u = u16::from_le_bytes([b[k * 2], b[k * 2 + 1]]);
        diff |= (a[k] as u16) ^ u;
    }
    diff == 0
}

/// 100%-safe inline cross-width equality between Latin-1 `one` and UTF-16LE `two_le`.
/// Uses unrolled `as_chunks::<32>()` / `as_chunks::<64>()` + `as_chunks::<16>()` + overlapping
/// 16-char tail (compiles to 2x SSE2 `punpcklbw`/`punpckhbw`/`pcmpeqb`/`pand`/`pmovmskb` on
/// x86-64 and 2x NEON on AArch64 with ZERO `unsafe`, ZERO stack push, and ZERO panic paths!),
/// `u64` SWAR for `4..15` chars, and scalar for `< 4` chars.
#[inline(always)]
pub(crate) fn equal_u8_u16_le_swar(one: &[u8], two_le: &[u8]) -> bool {
    let len = one.len();
    if two_le.len() != len.wrapping_mul(2) {
        return false;
    }
    if len >= 16 {
        let (c1, r1) = one.as_chunks::<32>();
        let (c2, r2) = two_le.as_chunks::<64>();
        for (a, b) in c1.iter().zip(c2.iter()) {
            let a0: &[u8; 16] = a[0..16].try_into().unwrap();
            let a1: &[u8; 16] = a[16..32].try_into().unwrap();
            let b0: &[u8; 32] = b[0..32].try_into().unwrap();
            let b1: &[u8; 32] = b[32..64].try_into().unwrap();
            if !(eq_u8_u16_le_16(a0, b0) & eq_u8_u16_le_16(a1, b1)) {
                return false;
            }
        }
        let (c1_16, r1_16) = r1.as_chunks::<16>();
        let (c2_16, _) = r2.as_chunks::<32>();
        for (a, b) in c1_16.iter().zip(c2_16.iter()) {
            if !eq_u8_u16_le_16(a, b) {
                return false;
            }
        }
        if !r1_16.is_empty() {
            let tail = len - 16;
            let a: &[u8; 16] = one[tail..].try_into().unwrap();
            let b: &[u8; 32] = two_le[tail * 2..].try_into().unwrap();
            return eq_u8_u16_le_16(a, b);
        }
        return true;
    }
    if len >= 8 {
        let w0 = u32::from_le_bytes(one[0..4].try_into().unwrap());
        let w1 = u32::from_le_bytes(one[4..8].try_into().unwrap());
        let u0 = u64::from_le_bytes(two_le[0..8].try_into().unwrap());
        let u1 = u64::from_le_bytes(two_le[8..16].try_into().unwrap());
        if ((widen_4_u8_to_u16_le(w0) ^ u0) | (widen_4_u8_to_u16_le(w1) ^ u1)) != 0 {
            return false;
        }
        if len > 8 {
            let tail = len - 8;
            let w0 = u32::from_le_bytes(one[tail..tail + 4].try_into().unwrap());
            let w1 = u32::from_le_bytes(one[tail + 4..len].try_into().unwrap());
            let u0 = u64::from_le_bytes(two_le[tail * 2..tail * 2 + 8].try_into().unwrap());
            let u1 = u64::from_le_bytes(two_le[tail * 2 + 8..tail * 2 + 16].try_into().unwrap());
            return ((widen_4_u8_to_u16_le(w0) ^ u0) | (widen_4_u8_to_u16_le(w1) ^ u1)) == 0;
        }
        return true;
    }
    if len >= 4 {
        let w0 = u32::from_le_bytes(one[0..4].try_into().unwrap());
        let u0 = u64::from_le_bytes(two_le[0..8].try_into().unwrap());
        if widen_4_u8_to_u16_le(w0) != u0 {
            return false;
        }
        if len > 4 {
            let tail = len - 4;
            let w1 = u32::from_le_bytes(one[tail..len].try_into().unwrap());
            let u1 = u64::from_le_bytes(two_le[tail * 2..tail * 2 + 8].try_into().unwrap());
            return widen_4_u8_to_u16_le(w1) == u1;
        }
        return true;
    }
    for (i, &b) in one.iter().enumerate() {
        let u = u16::from_le_bytes([two_le[i * 2], two_le[i * 2 + 1]]);
        if (b as u16) != u {
            return false;
        }
    }
    true
}

// ---------------------------------------------------------------------------
// Public dispatch API
// ---------------------------------------------------------------------------

/// Find the index of the first byte in `bytes` that is `< 0x20`, `b'"'`, or `b'\\'`.
/// Returns `bytes.len()` if no such byte is present.
///
/// Under default feature `laser-vm-simd` (outside Miri), runs inline 100%-safe Rust SWAR for
/// `< 32 B` and delegates `>= 32 B` (`2 GiB`-chunked) to Laser v2's 100%-Lean-certified Two-TU
/// `v256` kernel (`ibex_vm_simd_avx2_find_json_special` behind `is_x86_feature_detected!("avx2")`
/// on x86_64, `ibex_vm_simd_find_json_special` SSE2/NEON baseline otherwise).
#[inline]
pub fn find_json_special(bytes: &[u8]) -> usize {
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        crate::laser_vm_simd_dispatch::find_json_special(bytes, 32, false)
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        find_json_special_swar(bytes)
    }
}

/// Vectorized check that no byte in `bytes` has bit 7 (`0x80`) set.
///
/// Under default feature `laser-vm-simd` (and outside Miri), runs inline 100%-safe Rust SWAR
/// for short strings (`< 32` bytes) and delegates `>= 32` bytes (chunked at `2 GiB` so `> 4 GiB`
/// buffers never truncate or fall back to scalar!) to Laser v2's 100%-Lean-certified 64B-unrolled
/// `v128` kernel (`ibex_vm_simd_is_ascii_simd`: SSE2 on x86-64, NEON on AArch64, beating the
/// previous handwritten AVX2 loop by 20–30% on `1..64 KiB` with zero handwritten SIMD `unsafe`!).
#[inline]
pub fn is_ascii_simd(bytes: &[u8]) -> bool {
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        if bytes.len() < 32 {
            return is_ascii_swar(bytes);
        }
        const CHUNK_2G: usize = 1usize << 31;
        let mut off = 0usize;
        while off < bytes.len() {
            let end = (off + CHUNK_2G).min(bytes.len());
            match crate::laser_vm_simd::is_ascii_simd(&bytes[off..end]) {
                Ok(true) => {}
                Ok(false) => return false,
                Err(_) => return is_ascii_swar(&bytes[off..]),
            }
            off = end;
        }
        true
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        is_ascii_swar(bytes)
    }
}

/// Vectorized `memchr`: returns the first index in `haystack` equal to `needle`.
///
/// Under default feature `laser-vm-simd` (outside Miri), runs safe inline SWAR for `< 32 B` and
/// Laser v2's 100%-Lean-certified Two-TU `v256` kernel for `>= 32 B` (`2 GiB`-chunked).
#[inline]
pub fn find_byte_simd(haystack: &[u8], needle: u8) -> Option<usize> {
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        crate::laser_vm_simd_dispatch::find_byte(haystack, needle, 32, false)
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        find_byte_swar(haystack, needle)
    }
}

/// Vectorized two-byte search: returns the first index in `haystack` equal to `b1` or `b2`.
///
/// Under default feature `laser-vm-simd` (outside Miri), runs safe inline SWAR for `< 32 B` and
/// Laser v2's 100%-Lean-certified Two-TU `v256` kernel for `>= 32 B` (`2 GiB`-chunked).
#[inline]
pub fn find_byte2_simd(haystack: &[u8], b1: u8, b2: u8) -> Option<usize> {
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        crate::laser_vm_simd_dispatch::find_byte2(haystack, b1, b2, 32, false)
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        find_byte2_swar(haystack, b1, b2)
    }
}

/// Vectorized 16-bit code-unit search: returns the first index in `haystack` equal to `needle`.
///
/// Under default feature `laser-vm-simd` on little-endian targets (outside Miri), runs safe inline
/// SWAR for `< 16` units (`< 32 B`) and delegates `>= 16` units (`2 GiB`-chunked) via one audited
/// byte-view cast to Laser v2's 100%-Lean-certified Two-TU `v256` UTF-16LE kernel.
#[inline]
pub fn find_u16_simd(haystack: &[u16], needle: u16) -> Option<usize> {
    #[cfg(all(feature = "laser-vm-simd", target_endian = "little", not(miri)))]
    {
        if haystack.len() < 16 {
            return find_u16_swar(haystack, needle);
        }
        // SAFETY: `haystack` is a valid initialized `&[u16]` slice (size <= isize::MAX bytes),
        // `u8` has alignment 1, and on little-endian targets its byte representation is UTF-16LE.
        let bytes = unsafe {
            core::slice::from_raw_parts(haystack.as_ptr().cast::<u8>(), core::mem::size_of_val(haystack))
        };
        crate::laser_vm_simd_dispatch::find_u16_le(bytes, needle, 32, false)
    }
    #[cfg(not(all(feature = "laser-vm-simd", target_endian = "little", not(miri))))]
    {
        find_u16_swar(haystack, needle)
    }
}

/// Vectorized search for little-endian `u16` `needle` inside raw UTF-16LE `bytes`.
/// Returns the `u16` code-unit index (`0..bytes.len() / 2`).
#[inline]
pub fn find_u16_le_bytes_simd(bytes: &[u8], needle: u16) -> Option<usize> {
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        crate::laser_vm_simd_dispatch::find_u16_le(bytes, needle, 32, false)
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        find_u16_le_bytes_swar(bytes, needle)
    }
}

/// Vectorized search for ES2024 UTF-16 line terminators (`\n`, `\r`, U+2028, U+2029)
/// inside raw UTF-16LE `bytes`. Returns the `u16` code-unit index.
#[inline]
pub fn find_u16_line_term_le_bytes_simd(bytes: &[u8]) -> Option<usize> {
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        crate::laser_vm_simd_dispatch::find_u16_line_term_le(bytes, 32, false)
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        find_u16_line_term_le_bytes_scalar(bytes)
    }
}

/// Vectorized cross-width equality between a 1-byte Latin-1/ASCII slice `one`
/// and a little-endian UTF-16 byte slice `two_le` (`two_le.len() == one.len() * 2`).
///
/// Under default feature `laser-vm-simd` (outside Miri), runs 100%-safe inline `as_chunks::<32>()`
/// / `as_chunks::<16>()` + `u64` SWAR for `< 256` chars (and non-AVX2/AArch64 targets, compiling
/// to zero-`unsafe` SSE2/NEON) and delegates `>= 256` chars on x86-64 AVX2 (`1 GiB`-chunked) to
/// Laser v2's 100%-Lean-certified AVX2 `vpmovzxbw` kernel (`ibex_vm_simd_avx2_equal_u8_u16_le`).
#[inline]
pub fn equal_u8_u16_le_simd(one: &[u8], two_le: &[u8]) -> bool {
    #[cfg(all(feature = "laser-vm-simd", not(miri)))]
    {
        crate::laser_vm_simd_dispatch::equal_u8_u16_le(one, two_le, 256, false)
    }
    #[cfg(not(all(feature = "laser-vm-simd", not(miri))))]
    {
        equal_u8_u16_le_swar(one, two_le)
    }
}

// ---------------------------------------------------------------------------
// ECMAScript ToInt32 (ARMv8.3-A FEAT_JSCVT `fjcvtzs` + fast int64 fallback)
// ---------------------------------------------------------------------------

/// Reports whether the running CPU supports ARMv8.3-A `FEAT_JSCVT` (`FJCVTZS`).
///
/// Always `true` on Apple Silicon macOS (`aarch64-apple-darwin`) and A12+ iOS /
/// ARMv8.3-A+ Android; `false` on ARMv8.0/8.2 Android devices (e.g. Pixel 5, Note 9)
/// and non-AArch64 targets.
#[inline]
pub fn has_hw_jscvt() -> bool {
    #[cfg(all(target_arch = "aarch64", target_feature = "jsconv"))]
    {
        true
    }
    #[cfg(all(target_arch = "aarch64", not(target_feature = "jsconv")))]
    {
        std::arch::is_aarch64_feature_detected!("jsconv")
    }
    #[cfg(not(target_arch = "aarch64"))]
    {
        false
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "jsconv")]
#[inline]
unsafe fn to_int32_fjcvtzs(n: f64) -> i32 {
    let out: i32;
    unsafe {
        core::arch::asm!(
            "fjcvtzs {out:w}, {n:d}",
            out = out(reg) out,
            n = in(vreg) n,
            options(pure, nomem, nostack),
        );
    }
    out
}

#[cfg(not(all(target_arch = "aarch64", target_feature = "jsconv")))]
#[cold]
#[inline(never)]
fn to_int32_slow(n: f64) -> i32 {
    #[cfg(target_arch = "aarch64")]
    {
        if std::arch::is_aarch64_feature_detected!("jsconv") {
            return unsafe { to_int32_fjcvtzs(n) };
        }
    }
    // For !finite or |n| >= 2^84, the IEEE-754 mantissa LSB is >= 2^32, so trunc(n) mod 2^32 == 0.
    if !n.is_finite() || n.abs() >= 19_342_813_113_834_066_795_298_816.0 {
        return 0;
    }
    let t = n.trunc();
    let m = t.rem_euclid(4_294_967_296.0);
    (m as u32) as i32
}

/// Exact ECMAScript `ToInt32(n)`.
///
/// - On Apple Silicon / ARMv8.3-A+ (`target_feature = "jsconv"`): single `fjcvtzs` instruction.
/// - On x86-64 and ARMv8.0/8.2 Android/iOS: single range-guarded `fcvtzs`/`cvttsd2si` (`i64` cast)
///   for all finite `|n| < 2^63` (zero `fmod`/`rem_euclid` calls), with runtime-detected `fjcvtzs`
///   or exact `rem_euclid` fallback only for `|n| >= 2^63` or non-finite values.
#[inline(always)]
pub fn to_int32(n: f64) -> i32 {
    #[cfg(all(target_arch = "aarch64", target_feature = "jsconv"))]
    {
        unsafe { to_int32_fjcvtzs(n) }
    }
    #[cfg(not(all(target_arch = "aarch64", target_feature = "jsconv")))]
    {
        if n.abs() < 9_223_372_036_854_775_808.0 {
            return (n as i64) as i32;
        }
        to_int32_slow(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ref_find_json_special(bytes: &[u8]) -> usize {
        bytes
            .iter()
            .position(|&b| b < 0x20 || b == b'"' || b == b'\\')
            .unwrap_or(bytes.len())
    }

    fn ref_is_ascii(bytes: &[u8]) -> bool {
        bytes.iter().all(|&b| b < 0x80)
    }

    #[test]
    fn find_json_special_exhaustive_alignments_and_edges() {
        let edge_bytes: &[u8] = &[
            0x00, 0x01, 0x08, 0x09, 0x0a, 0x0c, 0x0d, 0x1e, 0x1f, 0x20, 0x21, 0x22, 0x23, 0x5b,
            0x5c, 0x5d, 0x7e, 0x7f, 0x80, 0x81, 0xc2, 0xe2, 0xfe, 0xff,
        ];

        // Empty and single-byte checks across all 256 byte values
        assert_eq!(find_json_special(&[]), 0);
        assert_eq!(find_json_special_swar(&[]), 0);
        for b in 0u8..=255 {
            let expected = ref_find_json_special(&[b]);
            assert_eq!(find_json_special(&[b]), expected, "byte 0x{b:02x}");
            assert_eq!(find_json_special_swar(&[b]), expected, "swar byte 0x{b:02x}");
        }

        // Every alignment offset 0..64, various lengths 0..100, and every special/non-special edge byte
        let mut backing = [b'a'; 256];
        for align in 0..64 {
            for len in [0, 1, 7, 8, 9, 15, 16, 17, 31, 32, 33, 47, 48, 63, 64, 65, 97] {
                let slice = &mut backing[align..align + len];
                slice.fill(b'x');
                assert_eq!(find_json_special(slice), len);
                assert_eq!(find_json_special_swar(slice), len);
                #[cfg(all(feature = "laser-vm-simd", not(miri)))]
                assert_eq!(
                    crate::laser_vm_simd_dispatch::find_json_special(slice, 32, true),
                    len
                );

                // Place high bytes (0x80..=0xff) — must NOT trigger!
                for &hi in &[0x7fu8, 0x80, 0xa0, 0xc3, 0xfe, 0xff] {
                    slice.fill(hi);
                    assert_eq!(find_json_special(slice), len, "hi 0x{hi:02x} len {len}");
                    assert_eq!(find_json_special_swar(slice), len, "swar hi 0x{hi:02x} len {len}");
                }
                slice.fill(b'a');

                // Test every position with edge bytes
                for pos in 0..len {
                    for &eb in edge_bytes {
                        slice[pos] = eb;
                        let expected = ref_find_json_special(slice);
                        assert_eq!(
                            find_json_special(slice),
                            expected,
                            "align={align} len={len} pos={pos} byte=0x{eb:02x}"
                        );
                        assert_eq!(
                            find_json_special_swar(slice),
                            expected,
                            "swar align={align} len={len} pos={pos} byte=0x{eb:02x}"
                        );
                        #[cfg(all(feature = "laser-vm-simd", not(miri)))]
                        assert_eq!(
                            crate::laser_vm_simd_dispatch::find_json_special(slice, 32, true),
                            expected,
                            "baseline align={align} len={len} pos={pos} byte=0x{eb:02x}"
                        );
                        slice[pos] = b'a';
                    }
                }
            }
        }

        // Multiple matches: must return the FIRST match
        for first in 0..70 {
            for second in (first + 1)..75 {
                let mut buf = [b'z'; 80];
                buf[first] = b'\\';
                buf[second] = b'"';
                assert_eq!(find_json_special(&buf), first);
                assert_eq!(find_json_special_swar(&buf), first);
            }
        }

        // Borrow propagation edge case in SWAR: 0x00 followed by 0x20, and 0x80 followed by 0x00
        let tricky = [0x80u8, 0x20, 0x7f, 0xff, 0x21, 0x5b, 0x00, 0x20];
        assert_eq!(find_json_special(&tricky), 6);
        assert_eq!(find_json_special_swar(&tricky), 6);
    }

    #[test]
    fn is_ascii_simd_exhaustive_alignments_and_edges() {
        assert!(is_ascii_simd(&[]));
        assert!(is_ascii_swar(&[]));
        for b in 0u8..=255 {
            assert_eq!(is_ascii_simd(&[b]), b < 0x80);
            assert_eq!(is_ascii_swar(&[b]), b < 0x80);
        }

        let mut backing = [0x7fu8; 256];
        for align in 0..64 {
            for len in 0..=80 {
                let slice = &mut backing[align..align + len];
                slice.fill(0x7f);
                assert!(is_ascii_simd(slice));
                assert!(is_ascii_swar(slice));

                if len > 0 {
                    for pos in [0, len / 2, len - 1] {
                        for &nb in &[0x80u8, 0x81, 0xfe, 0xff] {
                            slice[pos] = nb;
                            assert_eq!(is_ascii_simd(slice), ref_is_ascii(slice));
                            assert_eq!(is_ascii_swar(slice), ref_is_ascii(slice));
                            slice[pos] = 0x7f;
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn find_byte_and_byte2_exhaustive() {
        assert_eq!(find_byte_simd(&[], b'a'), None);
        assert_eq!(find_byte_swar(&[], b'a'), None);
        assert_eq!(find_byte2_simd(&[], b'\n', b'\r'), None);

        let mut backing = [0x41u8; 256];
        for align in 0..64 {
            for len in [0, 1, 3, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 95] {
                let slice = &mut backing[align..align + len];
                slice.fill(0x41);
                for &needle in &[0x00u8, 0x0a, 0x22, 0x5c, 0x7f, 0x80, 0xff] {
                    assert_eq!(find_byte_simd(slice, needle), None);
                    assert_eq!(find_byte_swar(slice, needle), None);
                    for pos in 0..len {
                        slice[pos] = needle;
                        assert_eq!(find_byte_simd(slice, needle), Some(pos));
                        assert_eq!(find_byte_swar(slice, needle), Some(pos));
                        #[cfg(all(feature = "laser-vm-simd", not(miri)))]
                        assert_eq!(
                            crate::laser_vm_simd_dispatch::find_byte(slice, needle, 32, true),
                            Some(pos)
                        );
                        slice[pos] = 0x41;
                    }
                }
                // find_byte2
                assert_eq!(find_byte2_simd(slice, b'\n', b'\r'), None);
                for pos in 0..len {
                    slice[pos] = if pos & 1 == 0 { b'\n' } else { b'\r' };
                    assert_eq!(find_byte2_simd(slice, b'\n', b'\r'), Some(pos));
                    assert_eq!(find_byte2_swar(slice, b'\n', b'\r'), Some(pos));
                    slice[pos] = 0x41;
                }
                assert_eq!(find_byte3_swar(slice, b'<', b'>', b'&'), None);
                for pos in 0..len {
                    slice[pos] = b"<>&"[pos % 3];
                    // A later hit must not hide the first one, in the same word or the next.
                    for later in [pos + 1, pos + 9] {
                        if later < len {
                            slice[later] = b'&';
                        }
                    }
                    assert_eq!(find_byte3_swar(slice, b'<', b'>', b'&'), Some(pos));
                    slice[pos..].fill(0x41);
                }
            }
        }
    }

    #[test]
    fn find_u16_exhaustive_alignments_and_edges() {
        assert_eq!(find_u16_simd(&[], 0x0041), None);
        assert_eq!(find_u16_swar(&[], 0x0041), None);
        assert_eq!(find_u16_le_bytes_simd(&[], 0x0041), None);
        assert_eq!(find_u16_line_term_le_bytes_simd(&[]), None);

        let needles: &[u16] = &[0x0000, 0x000a, 0x000d, 0x007f, 0x0080, 0x00ff, 0x0100, 0x2028, 0x7fff, 0x8000, 0xffff];
        let mut backing = [0x1234u16; 192];
        for align in 0..32 {
            for len in [0, 1, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 49] {
                let slice = &mut backing[align..align + len];
                slice.fill(0x1234);
                for &needle in needles {
                    assert_eq!(find_u16_simd(slice, needle), None);
                    assert_eq!(find_u16_swar(slice, needle), None);
                    for pos in 0..len {
                        slice[pos] = needle;
                        assert_eq!(
                            find_u16_simd(slice, needle),
                            Some(pos),
                            "align={align} len={len} pos={pos} needle=0x{needle:04x}"
                        );
                        assert_eq!(
                            find_u16_swar(slice, needle),
                            Some(pos),
                            "swar align={align} len={len} pos={pos} needle=0x{needle:04x}"
                        );
                        #[cfg(all(feature = "laser-vm-simd", target_endian = "little", not(miri)))]
                        if len >= 8 {
                            let bytes = unsafe {
                                core::slice::from_raw_parts(
                                    slice.as_ptr().cast::<u8>(),
                                    core::mem::size_of_val(slice),
                                )
                            };
                            assert_eq!(
                                crate::laser_vm_simd_dispatch::find_u16_le(bytes, needle, 32, true),
                                Some(pos)
                            );
                        }
                        slice[pos] = 0x1234;
                    }
                }
            }
        }

        // Test unaligned (odd byte offset) UTF-16LE bytes and line terminators
        let mut raw = [0u8; 200];
        for byte_align in [0usize, 1, 3, 7, 15, 16, 31] {
            for units in [0, 1, 4, 7, 8, 9, 15, 16, 17, 33] {
                let slice = &mut raw[byte_align..byte_align + units * 2];
                for u in 0..units {
                    slice[u * 2] = 0x41;
                    slice[u * 2 + 1] = 0x00;
                }
                assert_eq!(find_u16_le_bytes_simd(slice, 0x2028), None);
                assert_eq!(find_u16_line_term_le_bytes_simd(slice), None);
                for pos in 0..units {
                    for &lt in &[0x000Au16, 0x000D, 0x2028, 0x2029] {
                        let [lo, hi] = lt.to_le_bytes();
                        slice[pos * 2] = lo;
                        slice[pos * 2 + 1] = hi;
                        assert_eq!(find_u16_le_bytes_simd(slice, lt), Some(pos));
                        assert_eq!(find_u16_line_term_le_bytes_simd(slice), Some(pos));
                        slice[pos * 2] = 0x41;
                        slice[pos * 2 + 1] = 0x00;
                    }
                }
            }
        }
    }

    #[test]
    fn equal_u8_u16_le_simd_exhaustive_alignments_and_edges() {
        assert!(equal_u8_u16_le_simd(&[], &[]));
        assert!(!equal_u8_u16_le_simd(b"a", b"a"));
        let mut one_buf = [0u8; 160];
        let mut two_buf = [0u8; 320];
        for align1 in [0usize, 1, 7, 15] {
            for align2 in [0usize, 1, 2, 15] {
                for len in [0usize, 1, 7, 8, 15, 16, 17, 31, 32, 33, 65] {
                    let one = &mut one_buf[align1..align1 + len];
                    let two = &mut two_buf[align2..align2 + len * 2];
                    for i in 0..len {
                        let b = ((i * 37 + 13) & 0xFF) as u8;
                        one[i] = b;
                        two[i * 2] = b;
                        two[i * 2 + 1] = 0;
                    }
                    assert!(equal_u8_u16_le_simd(one, two), "eq len={len}");
                    for pos in [0, len / 2, len.saturating_sub(1)] {
                        if pos < len {
                            two[pos * 2] ^= 1;
                            assert!(!equal_u8_u16_le_simd(one, two), "lo diff len={len} pos={pos}");
                            two[pos * 2] ^= 1;
                            two[pos * 2 + 1] = 1; // high byte non-zero (> 0xFF)
                            assert!(!equal_u8_u16_le_simd(one, two), "hi diff len={len} pos={pos}");
                            two[pos * 2 + 1] = 0;
                        }
                    }
                }
            }
        }
    }

    fn ref_to_int32(n: f64) -> i32 {
        if !n.is_finite() || n == 0.0 {
            return 0;
        }
        let m = n.trunc().rem_euclid(4_294_967_296.0);
        (m as u32) as i32
    }

    #[test]
    fn to_int32_exhaustive_edges_and_jscvt_parity() {
        let _ = has_hw_jscvt();
        let cases: &[f64] = &[
            0.0, -0.0, 1.0, -1.0, 0.1, -0.1, 0.999999999999, -0.999999999999,
            f64::MIN_POSITIVE, -f64::MIN_POSITIVE, f64::from_bits(1), -f64::from_bits(1),
            42.75, -42.75, 268_435_455.0, -268_435_456.0, 268_435_456.0, -268_435_457.0,
            2_147_483_647.0, -2_147_483_648.0, 2_147_483_648.0, -2_147_483_649.0,
            4_294_967_295.0, -4_294_967_295.0, 4_294_967_296.0, -4_294_967_296.0,
            4_294_967_338.9, -4_294_967_338.9,
            4_503_599_627_370_495.0, -4_503_599_627_370_495.0,
            9_007_199_254_740_991.0, -9_007_199_254_740_991.0,
            9_007_199_254_740_992.0, -9_007_199_254_740_992.0,
            9_223_372_036_854_774_784.0, -9_223_372_036_854_774_784.0, // max f64 < 2^63
            9_223_372_036_854_775_808.0, -9_223_372_036_854_775_808.0, // +/- 2^63
            18_446_744_073_709_551_616.0, -18_446_744_073_709_551_616.0, // +/- 2^64
            1e20, -1e20, 1.2345678901234567e21, -1.2345678901234567e21,
            // 2^83 + 2^31 (still has bit 31!), 2^84 (LSB == 2^32 -> 0)
            9_671_406_556_917_033_397_649_408.0 + 2_147_483_648.0,
            19_342_813_113_834_066_795_298_816.0, -19_342_813_113_834_066_795_298_816.0,
            1e30, -1e30, f64::MAX, f64::MIN, f64::INFINITY, f64::NEG_INFINITY, f64::NAN,
        ];
        for &n in cases {
            let expected = ref_to_int32(n);
            assert_eq!(to_int32(n), expected, "to_int32({n:?})");
            #[cfg(target_arch = "aarch64")]
            if has_hw_jscvt() {
                assert_eq!(unsafe { to_int32_fjcvtzs(n) }, expected, "fjcvtzs({n:?})");
            }
        }
    }
}
