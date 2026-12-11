//! The `java.math.BigDecimal` operations the query model needs beyond
//! `crate::java_number`'s parse, `toString`, `compareTo`, `equals`,
//! `longValue` and `valueOf(double)`: `negate()` for a signed DECIMAL
//! literal (QL §4.9: `-1.5`, and `+1.5`, which Oak's parser also negates),
//! `valueOf(long)`/`new BigDecimal(long)` and `doubleValue()` for the
//! LONG and DECIMAL conversions of `Conversions` (QL §11.2).
//!
//! `hashCode()` is not here: no Oak query path hashes a `BigDecimal`
//! (`PropertyStateValue.hashCode` hashes the value's *string*, QE §7.4).
//!
//! Every operation is exact. The facts it rests on were observed in the
//! pinned image's JDK (Temurin 21.0.10+7) by a black-box probe of public API
//! (task 1319; the cases are this module's tests): `negate()` keeps the
//! scale and never yields a negative zero, and `doubleValue()` equals
//! `Double.parseDouble(toString())` on every one of 200 000 random values
//! with up to 40 digits and exponents from −360 to 330.
//!
//! Written clean-room; no JDK or prior-port source consulted.

use super::JavaBigDecimal;
use crate::java_number::parse_double;

/// `BigDecimal.valueOf(value)` and `new BigDecimal(value)`: scale 0.
#[must_use]
pub(crate) fn from_long(value: i64) -> JavaBigDecimal {
    reparse(&value.to_string())
}

/// `negate()`: the same unscaled magnitude and scale, the sign flipped
/// (zero stays unsigned: `0.00` negates to `0.00`).
///
/// `toString()` and `new BigDecimal(String)` round-trip every value
/// exactly (the `BigDecimal` Javadoc's one-to-one mapping), so flipping
/// the sign of the text is exact.
#[must_use]
pub(crate) fn negate(value: &JavaBigDecimal) -> JavaBigDecimal {
    let text = value.to_string();
    match text.strip_prefix('-') {
        Some(positive) => reparse(positive),
        None => reparse(&format!("-{text}")),
    }
}

/// `doubleValue()`: the double nearest the value (ties to even), an
/// infinity past `Double.MAX_VALUE` — `Double.parseDouble(toString())`,
/// which the image agrees with (module docs).
#[must_use]
pub(crate) fn double_value(value: &JavaBigDecimal) -> f64 {
    // `toString()` is always a valid `Double.parseDouble` input.
    parse_double(&value.to_string()).unwrap_or(f64::NAN)
}

/// `new BigDecimal(text)` of a text this module produced, which always
/// parses.
fn reparse(text: &str) -> JavaBigDecimal {
    JavaBigDecimal::parse(text).unwrap_or_else(|_| unreachable!("canonical decimal text {text}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(text: &str) -> JavaBigDecimal {
        JavaBigDecimal::parse(text).expect("a decimal")
    }

    // The image's `negate().toString()` (task 1319 probe).
    #[test]
    fn negate_keeps_the_scale_and_never_signs_zero() {
        for (input, negated) in [
            ("0.00", "0.00"),
            ("-0.0", "0.0"),
            ("1E+3", "-1E+3"),
            ("1.50", "-1.50"),
            ("-1.5", "1.5"),
            ("1E-10", "-1E-10"),
        ] {
            assert_eq!(negate(&decimal(input)).to_string(), negated, "{input}");
        }
        let value = decimal("12.70");
        assert_eq!(negate(&negate(&value)), value);
    }

    // The image's `Double.toString(new BigDecimal(s).doubleValue())`.
    #[test]
    fn double_value_is_the_nearest_double() {
        for (input, expected) in [
            ("12.7", 12.7),
            ("-12.7", -12.7),
            ("1E+400", f64::INFINITY),
            ("1E-400", 0.0),
            ("0.1", 0.1),
            ("123456789012345678901234567890", 1.234_567_890_123_456_8E29),
            ("2.4703282292062327E-324", 0.0),
            ("2.4703282292062328E-324", 4.9E-324),
            ("9007199254740993", 9_007_199_254_740_992.0),
            ("1.7976931348623158E+308", f64::MAX),
        ] {
            assert_eq!(
                double_value(&decimal(input)).to_bits(),
                f64::to_bits(expected),
                "{input}"
            );
        }
    }

    #[test]
    fn long_values_have_scale_zero() {
        assert_eq!(from_long(-5).to_string(), "-5");
        assert_eq!(from_long(-5).scale(), 0);
        assert_eq!(from_long(i64::MIN).to_string(), i64::MIN.to_string());
        assert_eq!(from_long(0).to_string(), "0");
    }
}
