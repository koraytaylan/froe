//! `Integer.parseInt(String, int)` and `Long.parseLong(String, int)`.
//!
//! No trimming; an optional single `+` or `-`, then at least one digit as
//! `Character.digit` reads it (any BMP `Nd` digit, and letters above radix
//! 10); the value must fit the type exactly. Refusals carry the probed
//! messages: `For input string: "<text>"` (plus ` under radix <r>` when the
//! radix is not 10), and `radix <r> less than Character.MIN_RADIX` /
//! `greater than Character.MAX_RADIX` for a radix outside 2…36, which is
//! checked before the text.

use super::digits::digit;
use super::error::NumberFormatError;

/// `Integer.parseInt(text, radix)` over the UTF-16 units of a Java string.
pub fn parse_int(text: &[u16], radix: i32) -> Result<i32, NumberFormatError> {
    parse_bounded(text, radix, i128::from(i32::MIN), i128::from(i32::MAX)).map(|value| value as i32)
}

/// `Long.parseLong(text, radix)` over the UTF-16 units of a Java string.
pub fn parse_long(text: &[u16], radix: i32) -> Result<i64, NumberFormatError> {
    parse_bounded(text, radix, i128::from(i64::MIN), i128::from(i64::MAX)).map(|value| value as i64)
}

/// [`parse_int`] of Rust text.
pub fn parse_int_str(text: &str, radix: i32) -> Result<i32, NumberFormatError> {
    parse_int(&text.encode_utf16().collect::<Vec<_>>(), radix)
}

/// [`parse_long`] of Rust text.
pub fn parse_long_str(text: &str, radix: i32) -> Result<i64, NumberFormatError> {
    parse_long(&text.encode_utf16().collect::<Vec<_>>(), radix)
}

/// The shared parser: the value of `text` if it lies in `minimum..=maximum`.
fn parse_bounded(
    text: &[u16],
    radix: i32,
    minimum: i128,
    maximum: i128,
) -> Result<i128, NumberFormatError> {
    if radix < 2 {
        return Err(NumberFormatError::new(&format!(
            "radix {radix} less than Character.MIN_RADIX"
        )));
    }
    if radix > 36 {
        return Err(NumberFormatError::new(&format!(
            "radix {radix} greater than Character.MAX_RADIX"
        )));
    }
    let refused = || NumberFormatError::for_input(text, Some(radix));
    let (negative, digits) = match text.split_first() {
        Some((&sign, rest)) if sign == u16::from(b'-') => (true, rest),
        Some((&sign, rest)) if sign == u16::from(b'+') => (false, rest),
        _ => (false, text),
    };
    if digits.is_empty() {
        return Err(refused());
    }
    let limit = if negative { -minimum } else { maximum };
    let mut magnitude: i128 = 0;
    for &unit in digits {
        let value = digit(unit, radix as u32).ok_or_else(refused)?;
        magnitude = magnitude * i128::from(radix) + i128::from(value);
        if magnitude > limit {
            return Err(refused());
        }
    }
    Ok(if negative { -magnitude } else { magnitude })
}
