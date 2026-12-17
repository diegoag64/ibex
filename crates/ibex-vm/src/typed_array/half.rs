//! IEEE 754 binary16 conversions shared by Float16Array, DataView and Math.f16round.
//! @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — the view stores two native-endian bytes.

/// Round directly from binary64. An intermediate f32 can turn a near tie
/// into an exact tie and select the wrong half on the second rounding.
pub(crate) fn pack(n: f64) -> u16 {
    let bits = n.to_bits();
    let sign = ((bits >> 48) as u16) & 0x8000;
    let exponent = ((bits >> 52) & 0x7ff) as i32 - 1023;
    let fraction = bits & ((1_u64 << 52) - 1);
    let magnitude = match exponent {
        1024 if fraction != 0 => 0x7e00,
        16.. => 0x7c00,
        ..=-26 => 0,
        _ => {
            // Normal numbers keep eleven significant bits. Below 2^-14
            // the unit is fixed at 2^-24. At most 53 bits are discarded.
            let shift = 42 + (-14 - exponent).max(0);
            let significand = (1_u64 << 52) | fraction;
            let retained = significand >> shift;
            let discarded = significand & ((1_u64 << shift) - 1);
            let halfway = 1_u64 << (shift - 1);
            let round_up = discarded > halfway || (discarded == halfway && retained & 1 != 0);
            // Include the leading bit in the sum so a carry into the
            // next exponent also handles underflow and overflow boundaries.
            let base = ((exponent + 14).max(0) as u16) << 10;
            base + retained as u16 + u16::from(round_up)
        }
    };
    sign | magnitude
}

pub(crate) fn unpack(bits: u16) -> f64 {
    let exponent = (bits >> 10) & 31;
    let fraction = bits & 0x03ff;
    let magnitude = match exponent {
        0 => f64::from(fraction) * (1.0 / 16_777_216.0),
        31 if fraction == 0 => f64::INFINITY,
        31 => f64::NAN,
        _ => f64::from_bits((u64::from(exponent + 1008) << 52) | (u64::from(fraction) << 42)),
    };
    if bits & 0x8000 == 0 {
        magnitude
    } else {
        -magnitude
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_every_encoding() {
        for bits in 0..=u16::MAX {
            let n = unpack(bits);
            if bits & 0x7fff > 0x7c00 {
                assert!(n.is_nan());
            } else {
                assert_eq!(pack(n), bits);
            }
        }
    }

    #[test]
    fn round_both_sides_of_every_positive_midpoint() {
        for lo in 0..0x7c00 {
            let hi = lo + 1;
            let upper = if hi == 0x7c00 { 65536.0 } else { unpack(hi) };
            let mid = (unpack(lo) + upper) / 2.0;
            for (value, want) in [
                (mid.next_down(), lo),
                (mid, lo + (lo & 1)),
                (mid.next_up(), hi),
            ] {
                assert_eq!(pack(value), want);
                assert_eq!(pack(-value), want | 0x8000);
            }
        }
    }
}
