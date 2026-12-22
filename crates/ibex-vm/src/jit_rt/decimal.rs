// @ref LLP 0032.002#2.1 — keep the mixed execution probe within its 24-byte buffer.
pub(super) fn fixed(n: f64, buf: &mut [u8; 24]) -> Option<usize> {
    debug_assert!((1e-6..1e21).contains(&n.abs()));
    let mut formatter = crate::string::F64FmtBuffer::new();
    let digits = formatter.format_finite(n).as_bytes();
    // A negative fraction just beyond 1e-6 can take 25 bytes.
    buf.get_mut(..digits.len())?.copy_from_slice(digits);
    Some(digits.len())
}

#[cfg(test)]
mod tests {
    use super::fixed;

    fn check(n: f64) {
        let expected = ibex_value::js_f64_to_string(n);
        let mut buf = [0xa5; 24];
        let count = fixed(n, &mut buf);
        if expected.len() > buf.len() {
            assert_eq!(count, None);
            assert_eq!(buf, [0xa5; 24]);
        } else {
            assert_eq!(&buf[..count.unwrap()], expected.as_bytes(), "{n}");
        }
    }

    #[test]
    fn fixed_matches_value_formatter_at_binary_and_decimal_boundaries() {
        for exp in -19..=69 {
            let x = 2_f64.powi(exp);
            for n in [x.next_down(), x, x.next_up()] {
                check(n);
                check(-n);
            }
        }
        check(2_f64.powi(50) + 0.25);
        check(-1e-6_f64.next_up());
        let mut seed = 59u64;
        for exp in 1003..=1092 {
            for _ in 0..96 {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                let n = f64::from_bits((exp << 52) | (seed & ((1 << 52) - 1)));
                if (1e-6..1e21).contains(&n) {
                    check(n);
                    check(-n);
                }
            }
        }
        for exp in -6..=21 {
            let x = 10_f64.powi(exp);
            for n in [x.next_down(), x, x.next_up()] {
                if (1e-6..1e21).contains(&n) {
                    check(n);
                    check(-n);
                }
            }
        }
    }
}
