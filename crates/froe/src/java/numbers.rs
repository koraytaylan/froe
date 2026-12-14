//! Java's decimal integer parsing over UTF-16 text, wherever froe reads a
//! number the way Oak does: `Long.parseLong` and `Integer.parseInt`
//! accept every Unicode BMP decimal digit (`Character.digit(char, 10)`),
//! not just ASCII, and refuse a value outside the type.
//! [`parse_java_i32`] is the crate's one implementation,
//! [`crate::java_number`]; [`big_decimal_long_value`] is
//! `BigDecimal.longValue()` of a canonical decimal.

use super::split::JavaSplitFields;

/// Zero code units of the BMP `Nd` blocks recognized by
/// `Character.digit(char, 10)`. Letter digits never have a value below ten at
/// radix ten and therefore do not apply here.
pub(crate) const JAVA_BMP_DECIMAL_ZEROES: [u16; 37] = [
    0x0030, 0x0660, 0x06f0, 0x07c0, 0x0966, 0x09e6, 0x0a66, 0x0ae6, 0x0b66, 0x0be6, 0x0c66, 0x0ce6,
    0x0d66, 0x0de6, 0x0e50, 0x0ed0, 0x0f20, 0x1040, 0x1090, 0x17e0, 0x1810, 0x1946, 0x19d0, 0x1a80,
    0x1a90, 0x1b50, 0x1bb0, 0x1c40, 0x1c50, 0xa620, 0xa8d0, 0xa900, 0xa9d0, 0xa9f0, 0xaa50, 0xabf0,
    0xff10,
];

pub(crate) fn java_decimal_digit(unit: u16) -> Option<u16> {
    JAVA_BMP_DECIMAL_ZEROES.iter().find_map(|&zero| {
        let digit = unit.wrapping_sub(zero);
        (digit < 10).then_some(digit)
    })
}

/// Mirrors the decimal subset of Java's `Long.parseLong` and
/// `Integer.parseInt`. Those methods consume UTF-16 code units through
/// `Character.digit(char, 10)`, so all BMP decimal-digit blocks are accepted
/// while supplementary-code-point digits (seen as surrogate pairs) are not.
pub(crate) fn parse_java_signed_decimal(value: &str, minimum: i128, maximum: i128) -> Option<i128> {
    let mut units = value.encode_utf16();
    let first = units.next()?;
    let negative = first == u16::from(b'-');
    let has_sign = negative || first == u16::from(b'+');
    let mut magnitude = 0i128;
    let mut has_digit = false;
    if !has_sign {
        magnitude = i128::from(java_decimal_digit(first)?);
        has_digit = true;
    }
    for unit in units {
        let digit = i128::from(java_decimal_digit(unit)?);
        magnitude = magnitude.checked_mul(10)?.checked_add(digit)?;
        has_digit = true;
    }
    if !has_digit {
        return None;
    }
    let parsed = if negative { -magnitude } else { magnitude };
    (minimum..=maximum).contains(&parsed).then_some(parsed)
}

pub(crate) fn parse_i64_field(fields: &JavaSplitFields<'_>, index: usize) -> i64 {
    fields
        .get(index)
        .and_then(|field| parse_java_signed_decimal(field, i64::MIN.into(), i64::MAX.into()))
        .and_then(|value| i64::try_from(value).ok())
        .unwrap_or(-1)
}

pub(crate) fn parse_i32_field(fields: &JavaSplitFields<'_>, index: usize) -> i32 {
    fields
        .get(index)
        .and_then(|field| parse_java_signed_decimal(field, i32::MIN.into(), i32::MAX.into()))
        .and_then(|value| i32::try_from(value).ok())
        .unwrap_or(-1)
}

/// `Integer.parseInt(value)` (radix 10) over UTF-16 units: `None` for its
/// `NumberFormatException`. The crate's one implementation is
/// [`crate::java_number::parse_int`].
pub(crate) fn parse_java_i32(value: &[u16]) -> Option<i32> {
    crate::java_number::parse_int(value, 10).ok()
}

/// `BigDecimal.longValue()` of a canonical decimal: the integral part,
/// truncated toward zero, reduced to its low 64 bits as
/// `BigInteger.longValue()` does (two's complement of the magnitude when
/// negative), or `None` for text that is not a decimal. A scale of −64 or
/// less leaves no low bit set, because `10^64` is a multiple of `2^64`.
pub(crate) fn big_decimal_long_value(text: &str) -> Option<i64> {
    let (mantissa, exponent) = match text.find(['e', 'E']) {
        Some(at) => (&text[..at], text[at + 1..].parse::<i64>().ok()?),
        None => (text, 0),
    };
    let negative = mantissa.starts_with('-');
    let mantissa = mantissa.strip_prefix(['-', '+']).unwrap_or(mantissa);
    let (integral, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let unscaled: Vec<u8> = integral.bytes().chain(fraction.bytes()).collect();
    if unscaled.is_empty() || !unscaled.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let fraction_length = i64::try_from(fraction.len()).ok()?;
    let scale = i128::from(fraction_length) - i128::from(exponent);
    let kept = if scale > 0 {
        let digits_len = i128::try_from(unscaled.len()).ok()?;
        if scale >= digits_len {
            return Some(0);
        }
        let dropped = usize::try_from(scale).ok()?;
        &unscaled[..unscaled.len() - dropped]
    } else {
        &unscaled[..]
    };
    let mut low_bits = kept.iter().fold(0u64, |accumulated, digit| {
        accumulated
            .wrapping_mul(10)
            .wrapping_add(u64::from(digit - b'0'))
    });
    if scale < 0 {
        let shift = scale.unsigned_abs();
        low_bits = if shift >= 64 {
            0
        } else {
            (0..shift).fold(low_bits, |accumulated, _| accumulated.wrapping_mul(10))
        };
    }
    if negative {
        low_bits = low_bits.wrapping_neg();
    }
    Some(i64::from_ne_bytes(low_bits.to_ne_bytes()))
}

#[cfg(test)]
mod tests {
    use super::big_decimal_long_value;

    #[test]
    fn big_decimal_long_value_handles_extreme_exponents_without_overflow() {
        assert_eq!(big_decimal_long_value("1.5e-9223372036854775808"), Some(0));
        assert_eq!(big_decimal_long_value("-1.5e-9223372036854775808"), Some(0));
        assert_eq!(big_decimal_long_value("1e-9223372036854775808"), Some(0));
        assert_eq!(big_decimal_long_value("1e9223372036854775807"), Some(0));
        assert_eq!(big_decimal_long_value("1.23e9223372036854775807"), Some(0));
        assert_eq!(big_decimal_long_value("-1.23e9223372036854775807"), Some(0));
    }

    #[test]
    fn big_decimal_long_value_matches_java_truncation_and_wrapping() {
        assert_eq!(big_decimal_long_value("123.99"), Some(123));
        assert_eq!(big_decimal_long_value("-123.99"), Some(-123));
        assert_eq!(big_decimal_long_value("1.23e5"), Some(123_000));
        assert_eq!(big_decimal_long_value("-1.23e5"), Some(-123_000));
        assert_eq!(big_decimal_long_value("1.23e1"), Some(12));
        assert_eq!(big_decimal_long_value("-1.23e1"), Some(-12));
        assert_eq!(
            big_decimal_long_value("-9223372036854775808"),
            Some(i64::MIN)
        );
        assert_eq!(
            big_decimal_long_value("9223372036854775808"),
            Some(i64::MIN)
        );
        assert_eq!(big_decimal_long_value("18446744073709551617.99"), Some(1));
        assert_eq!(big_decimal_long_value("1e63"), Some(i64::MIN));
        assert_eq!(big_decimal_long_value("1e64"), Some(0));
    }

    #[test]
    fn big_decimal_long_value_rejects_repeated_leading_signs() {
        assert_eq!(big_decimal_long_value("-1"), Some(-1));
        assert_eq!(big_decimal_long_value("+1"), Some(1));
        assert_eq!(big_decimal_long_value("--1"), None);
        assert_eq!(big_decimal_long_value("+-1"), None);
        assert_eq!(big_decimal_long_value("-+1"), None);
        assert_eq!(big_decimal_long_value("++1"), None);
        assert_eq!(big_decimal_long_value("--0"), None);
    }
}
