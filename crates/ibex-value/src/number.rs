/// Format an `f64` following ECMAScript `Number::toString(x, 10)` rules (ECMA-262 §6.1.6.1.20).
pub fn js_f64_to_string(n: f64) -> String {
    format_number(n, false)
}

/// Format using the shortest exponential spelling, as for `toExponential()`
/// with the number of fractional digits omitted.
pub fn js_f64_to_exponential(n: f64) -> String {
    format_number(n, true)
}

fn format_number(n: f64, exponential: bool) -> String {
    if n.is_nan() {
        return "NaN".to_owned();
    }
    if n == 0.0 {
        return if exponential { "0e+0" } else { "0" }.to_owned();
    }
    if n.is_infinite() {
        return if n.is_sign_positive() {
            "Infinity".to_owned()
        } else {
            "-Infinity".to_owned()
        };
    }
    let i = n as i64;
    if !exponential && (i as f64) == n && i.unsigned_abs() < 1_000_000_000_000_000 {
        return i.to_string();
    }

    // Use the shortest scientific digits, then apply decimal tie handling
    // and the ECMAScript thresholds for fixed-point notation.
    let neg = n.is_sign_negative();
    let abs = n.abs();
    let sci = format!("{abs:e}");
    let (mantissa, exp_str) = sci.split_once('e').expect("scientific format contains 'e'");
    let exp: i32 = exp_str.parse().expect("valid exponent");
    let mut digits = String::with_capacity(24);
    for b in mantissa.bytes() {
        if b != b'.' {
            digits.push(b as char);
        }
    }
    let k = digits.len() as i32;
    let dec_exp = exp + 1;
    round_even(abs, k - dec_exp, &mut digits);

    let mut out = String::with_capacity(32);
    if neg {
        out.push('-');
    }
    if !exponential && k <= dec_exp && dec_exp <= 21 {
        out.push_str(&digits);
        for _ in 0..(dec_exp - k) {
            out.push('0');
        }
    } else if !exponential && dec_exp > 0 && dec_exp <= 21 {
        let split = dec_exp as usize;
        out.push_str(&digits[..split]);
        out.push('.');
        out.push_str(&digits[split..]);
    } else if !exponential && dec_exp > -6 && dec_exp <= 0 {
        out.push_str("0.");
        for _ in 0..(-dec_exp) {
            out.push('0');
        }
        out.push_str(&digits);
    } else {
        out.push_str(&digits[..1]);
        if k > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        if exp >= 0 {
            out.push('+');
        } else {
            out.push('-');
        }
        out.push_str(&exp.unsigned_abs().to_string());
    }
    out
}

// @ref LLP 0001#3.1 — shortest exponential digits and the independent decimal reference.
//
// A shortest decimal reported by LowerExp may round a tie upward even when
// the last digit becomes odd. At decimal scale p, a binary fraction v is
// exactly halfway iff v * 10^p has a single factor of two in its denominator.
// For a coarser-than-integer scale the binary spacing would be too small
// for both neighbors to round back.
fn round_even(abs: f64, places: i32, digits: &mut String) {
    let bits = abs.to_bits();
    let exponent = (bits >> 52) as i32;
    if places < 0 || exponent == 0 {
        return;
    }
    let significand = (bits & ((1 << 52) - 1)) | (1 << 52);
    if exponent - 1075 + significand.trailing_zeros() as i32 + places != -1 {
        return;
    }
    let last = digits.as_bytes()[digits.len() - 1];
    if last & 1 == 0 {
        return;
    }
    digits.pop();
    digits.push(char::from(last - 1));
    // At a power of two the lower midpoint lies closer than the upper
    // midpoint. The lower decimal may fall outside the rounding interval.
    if significand.is_power_of_two() && format!("{digits}e-{places}").parse::<f64>() != Ok(abs) {
        digits.pop();
        digits.push(char::from(last));
    }
}

#[cfg(test)]
mod tests {
    use super::js_f64_to_string;

    #[test]
    fn halfway_decimal_prefers_even_only_when_it_round_trips() {
        // The inputs must be exact. Miri can perturb powi by one ULP,
        // which at 2^50 is the entire distance to the first test value.
        let two_to_50 = (1_u64 << 50) as f64;
        for (n, expected) in [
            (two_to_50 + 0.25, "1125899906842624.2"),
            (two_to_50 + 0.75, "1125899906842624.8"),
            (1.0 / (1_u64 << 24) as f64, "5.960464477539063e-8"),
            (1.0 / (1_u64 << 25) as f64, "2.9802322387695312e-8"),
        ] {
            assert_eq!(js_f64_to_string(n), expected);
            assert_eq!(js_f64_to_string(-n), format!("-{expected}"));
            assert_eq!(expected.parse::<f64>(), Ok(n));
        }
    }
}
