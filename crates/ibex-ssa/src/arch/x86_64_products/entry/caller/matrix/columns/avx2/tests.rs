//! @ref LLP 0032.003#2.2 — exercise the column proof at every accepted width.
use super::{MASK, leaf};

const BOUND: u32 = 2 * MASK + 1;
const CARRY: u32 = 4 * MASK + 3;

// Reproduce every original row, including the unscaled first product.
fn ordered<const TRI: bool, const MASKED: bool>(x: &[u32], d: &mut [u32], mult: u32) -> u64 {
    let n = x.len();
    let mut first = 0;
    let old = d[d.len() - 1];
    for i in 0..n - usize::from(TRI) {
        let factor = if TRI {
            x[i] * mult
        } else {
            d[i].wrapping_mul(mult)
        };
        let factor = if MASKED { factor & MASK } else { factor };
        let mut carry = 0;
        for j in (if TRI { i } else { 0 })..n {
            let f = if TRI && i == j { x[i] } else { factor };
            carry += u64::from(d[i + j]) + u64::from(f) * u64::from(x[j]);
            d[i + j] = carry as u32 & MASK;
            carry >>= 28;
            if TRI && i == j {
                first = carry;
            }
        }
        d[n + i] += carry as u32;
        assert!(d[n + i] <= MASK);
    }
    (first << 32) | u64::from(old)
}

fn check<const TRI: bool, const MASKED: bool>(n: usize, mult: u32, seed: &mut u32) {
    let mut next = || {
        *seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *seed >> 4
    };
    let end = 2 * n - usize::from(TRI);
    let hi = if TRI { MASK.min(BOUND / mult) } else { MASK };
    let mut x = [0; 64];
    let mut d = [0; 128];
    let run = |x: &[u32; 64], d: &mut [u32; 128]| {
        // SAFETY: host support, disjoint storage, widths and factor
        // bounds are checked here or in the caller.
        unsafe { leaf::<TRI, MASKED>(x.as_ptr(), d.as_mut_ptr(), n as u32, mult, CARRY, BOUND) }
    };
    for trial in 0..16 {
        for v in &mut x[..n] {
            *v = if trial == 0 { hi } else { next() % (hi + 1) };
        }
        x[n - 1] &= 0xffff;
        for v in &mut d[..n] {
            *v = if trial == 0 { MASK } else { next() };
        }
        let max_factor = if MASKED { MASK } else { BOUND };
        let limit = MASK
            - ((u64::from(x[n - 1]) * u64::from(max_factor) + u64::from(MASK + CARRY)) >> 28)
                as u32;
        d[n..end].fill(limit);
        let mut actual = d;
        let got = run(&x, &mut actual);
        let expected = ordered::<TRI, MASKED>(&x[..n], &mut d[..end], mult);
        assert_eq!(got, expected);
        assert_eq!(&actual[..end], &d[..end]);
    }
    for k in n..end {
        d[n..end].fill(0);
        d[k] = MASK;
        let mut actual = d;
        assert_eq!(run(&x, &mut actual), u64::MAX);
        assert_eq!(actual, d);
    }
    if hi == MASK {
        x[n - 1] = MASK;
        d.fill(0);
        let mut actual = d;
        assert_eq!(run(&x, &mut actual), u64::MAX);
        assert_eq!(actual, d);
    }
}

#[test]
fn avx2_columns_match_ordered_roots_and_reject_before_writes() {
    if !std::is_x86_feature_detected!("avx2") {
        return;
    }
    let mut seed = 0x75ee562b;
    for n in 17..=37 {
        for mult in [1, 2, 3, 16] {
            check::<true, false>(n, mult, &mut seed);
            check::<true, true>(n, mult, &mut seed);
        }
        for mult in [0, 1, 7, MASK, u32::MAX] {
            check::<false, true>(n, mult, &mut seed);
        }
    }
}
