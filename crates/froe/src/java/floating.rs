//! `Double.parseDouble`, which Oak's value conversions and `DOUBLE` value
//! constraints parse through (`write-session-semantics.md` §9.1, §10.1).
//!
//! Java trims every character up to U+0020 from both ends, takes an
//! optional sign, then `NaN`, `Infinity`, a hexadecimal significand with a
//! mandatory binary exponent, or a decimal one with an optional exponent —
//! either followed by an optional `f`, `F`, `d` or `D`, which does not
//! change the result: the text is always rounded to the nearest double.

/// `Double.parseDouble(text)`, or `None` where Java throws
/// `NumberFormatException`.
pub(crate) fn parse_java_double(text: &str) -> Option<f64> {
    let trimmed = text.trim_matches(|character: char| character <= ' ');
    let (negative, unsigned) = match trimmed.as_bytes().first()? {
        b'-' => (true, &trimmed[1..]),
        b'+' => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let magnitude = match unsigned {
        "NaN" => return Some(f64::NAN),
        "Infinity" => f64::INFINITY,
        _ => {
            let body = unsigned
                .strip_suffix(['f', 'F', 'd', 'D'])
                .unwrap_or(unsigned);
            if let Some(hexadecimal) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
                parse_hexadecimal(hexadecimal)?
            } else {
                parse_decimal(body)?
            }
        }
    };
    Some(if negative { -magnitude } else { magnitude })
}

/// A decimal significand with an optional exponent, ASCII digits only.
fn parse_decimal(body: &str) -> Option<f64> {
    let (significand, exponent) = match body.find(['e', 'E']) {
        Some(at) => (&body[..at], Some(&body[at + 1..])),
        None => (body, None),
    };
    let (integral, fraction) = significand.split_once('.').unwrap_or((significand, ""));
    if integral.is_empty() && fraction.is_empty()
        || !integral
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    if let Some(exponent) = exponent {
        let digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
    }
    // The grammar is checked; Rust's parser rounds correctly, as Java's
    // does, and takes an exponent of any length.
    body.parse::<f64>().ok()
}

/// A hexadecimal significand and a mandatory `p` exponent, rounded to the
/// nearest double, ties to even.
fn parse_hexadecimal(body: &str) -> Option<f64> {
    let at = body.find(['p', 'P'])?;
    let (significand, exponent) = (&body[..at], &body[at + 1..]);
    let exponent_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
    if exponent_digits.is_empty() || !exponent_digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let (integral, fraction) = significand.split_once('.').unwrap_or((significand, ""));
    if integral.is_empty() && fraction.is_empty()
        || !integral
            .bytes()
            .chain(fraction.bytes())
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    // A huge exponent saturates: the result is zero or infinite either way.
    let binary_exponent: i64 = exponent
        .parse::<i64>()
        .unwrap_or(if exponent.starts_with('-') {
            -1 << 40
        } else {
            1 << 40
        })
        .clamp(-(1 << 40), 1 << 40);
    let mut mantissa: u128 = 0;
    let mut sticky = false;
    let mut scale: i64 = 0;
    let fraction_digits = i64::try_from(fraction.len()).ok()?;
    for digit in integral.bytes().chain(fraction.bytes()) {
        let value = u128::from(char::from(digit).to_digit(16)?);
        if mantissa >> 120 == 0 {
            mantissa = mantissa << 4 | value;
        } else {
            sticky |= value != 0;
            scale += 4;
        }
    }
    if mantissa == 0 {
        return Some(0.0);
    }
    Some(compose(
        mantissa,
        sticky,
        binary_exponent + scale - 4 * fraction_digits,
    ))
}

/// The double nearest `mantissa × 2^exponent` (plus a sliver when
/// `sticky`), ties to even, with subnormals and overflow to infinity.
fn compose(mantissa: u128, sticky: bool, exponent: i64) -> f64 {
    let bits = i64::from(128 - mantissa.leading_zeros());
    let top = exponent + bits - 1;
    if top > 1023 {
        return f64::INFINITY;
    }
    let precision = if top >= -1022 { 53 } else { 53 - (-1022 - top) };
    if precision < 0 {
        return 0.0;
    }
    let shift = bits - precision;
    let rounded: u128 = if shift <= 0 {
        mantissa << (-shift)
    } else {
        let shift = u32::try_from(shift).unwrap_or(128);
        let kept = if shift >= 128 { 0 } else { mantissa >> shift };
        let dropped = if shift >= 128 {
            mantissa
        } else {
            mantissa & ((1u128 << shift) - 1)
        };
        let half = 1u128 << (shift - 1);
        let above_half = dropped > half || (dropped == half && sticky);
        let at_half = dropped == half && !sticky;
        if above_half || (at_half && kept & 1 == 1) {
            kept + 1
        } else {
            kept
        }
    };
    if top >= -1022 {
        // A carry out of the 53 bits moves the exponent up by one.
        let (rounded, top) = if rounded >> 53 == 0 {
            (rounded, top)
        } else {
            (rounded >> 1, top + 1)
        };
        if top > 1023 {
            return f64::INFINITY;
        }
        let biased = u64::try_from(top + 1023).unwrap_or(0);
        let fraction = u64::try_from(rounded).unwrap_or(0) & ((1 << 52) - 1);
        f64::from_bits(biased << 52 | fraction)
    } else {
        // A subnormal's significand is its bit pattern; a carry into bit
        // 52 is the smallest normal number, which the same pattern means.
        f64::from_bits(u64::try_from(rounded).unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::parse_java_double;

    #[test]
    fn parses_what_java_parses_and_refuses_the_rest() {
        let cases: [(&str, Option<f64>); 16] = [
            ("1.5", Some(1.5)),
            ("  -2e3 \t", Some(-2000.0)),
            ("+.5", Some(0.5)),
            ("5.", Some(5.0)),
            ("1.1f", Some(1.1)),
            ("7D", Some(7.0)),
            ("-Infinity", Some(f64::NEG_INFINITY)),
            ("0x1.8p1", Some(3.0)),
            ("0X10P-4d", Some(1.0)),
            ("0x1p-1074", Some(f64::from_bits(1))),
            ("0x1p-1075", Some(0.0)),
            ("0x1.8p-1075", Some(f64::from_bits(1))),
            ("0x1.fffffffffffff8p1023", Some(f64::INFINITY)),
            ("1e", None),
            ("infinity", None),
            ("0x1.0", None),
        ];
        for (text, expected) in cases {
            let parsed = parse_java_double(text);
            assert_eq!(
                parsed.map(f64::to_bits),
                expected.map(f64::to_bits),
                "{text}"
            );
        }
        assert!(parse_java_double("-NaN").unwrap().is_nan());
        for refused in ["", " ", "1 2", "١", "0x", "e5", "1e+"] {
            assert_eq!(parse_java_double(refused), None, "{refused}");
        }
    }
}
