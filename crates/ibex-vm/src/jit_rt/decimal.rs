// @ref LLP 0032.002#2.1 — exact decimal rounding for fixed-point doubles.
pub(super) fn fixed(n: f64, buf: &mut [u8; 24]) -> Option<usize> {
    const HIDDEN: u64 = 1 << 52;
    let bits = n.abs().to_bits();
    let fraction = bits & (HIDDEN - 1);
    // Exact powers of two have a narrower interval on the low side.
    debug_assert!((1e-6..1e21).contains(&n.abs()));
    if fraction == 0 || n.abs() >= HIDDEN as f64 {
        // At this magnitude a power of two cannot have two shortest
        // halfway spellings. Above 2^52 all doubles are integers.
        use std::io::Write;
        let mut dst = &mut buf[..];
        write!(dst, "{n}").ok()?;
        return Some(24 - dst.len());
    }
    let m = fraction | HIDDEN;
    let e = 1075 - (bits >> 52) as u32;
    // n = m / 2^e with 1 <= e <= 72. At k decimal places the interval
    // rounding to n is less than one unit wide. At k+1 it is wider than one.
    let k = (e * 1233) >> 12; // floor(log10(2^e)) over this range
    const POW5: [u64; 22] = {
        let mut a = [1; 22];
        let mut i = 1;
        while i < a.len() {
            a[i] = a[i - 1] * 5;
            i += 1;
        }
        a
    };
    let five = POW5[k as usize];
    let shift = e - k;
    let unit = 1_u64 << shift;
    let scaled = u128::from(m) * u128::from(five);
    // scaled fits in 103 bits, shift is 1..=51, and whole < 2^53.
    let whole = (scaled >> shift) as u64;
    let rem = scaled as u64 & (unit - 1);
    // Halfway boundaries cannot be integral here since 5^k is odd.
    let (mut value, mut places) = if rem <= five / 2 {
        (whole, k)
    } else if unit - rem <= five / 2 {
        (whole + 1, k)
    } else {
        let ten = rem * 10;
        let floor = whole * 10 + (ten >> shift);
        let half = unit / 2;
        let last = ten & (unit - 1);
        let up = last > half || (last == half && floor & 1 != 0);
        (floor + u64::from(up), k + 1)
    };

    // Every coarser scale is a subset of the first matching interval.
    while places != 0 && value.is_multiple_of(10) {
        places -= 1;
        value /= 10;
    }
    render(value, places as usize, n.is_sign_negative(), buf)
}

fn render(value: u64, places: usize, negative: bool, buf: &mut [u8; 24]) -> Option<usize> {
    use std::io::Write;
    let start = usize::from(negative);
    buf[0] = b'-';
    let digits = &mut buf[start..];
    let mut dst = &mut digits[..];
    write!(dst, "{value}").ok()?;
    let count = 24 - start - dst.len();
    let len = if places == 0 {
        count
    } else if count > places {
        let point = count - places;
        digits.copy_within(point..count, point + 1);
        digits[point] = b'.';
        count + 1
    } else {
        if places + 2 > digits.len() {
            return None;
        }
        let first = places + 2 - count;
        digits.copy_within(..count, first);
        digits[..first].fill(b'0');
        digits[1] = b'.';
        places + 2
    };
    Some(start + len)
}

#[cfg(test)]
mod tests {
    use super::fixed;

    fn check(n: f64) {
        let expected = crate::string::js_f64_to_string(n);
        assert_eq!(expected, ibex_value::js_f64_to_string(n));
        let mut buf = [0; 24];
        let count = fixed(n, &mut buf);
        if expected.len() > buf.len() {
            assert_eq!(count, None);
        } else {
            assert_eq!(&buf[..count.unwrap()], expected.as_bytes(), "{n}");
        }
    }

    #[test]
    fn both_decimal_scales_match_at_binary_and_decimal_boundaries() {
        for e in 1..=72 {
            let places = (e * 1233) >> 12;
            let unit = 1u128 << e;
            assert!(10_u128.pow(places) < unit && unit < 10_u128.pow(places + 1));
        }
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
