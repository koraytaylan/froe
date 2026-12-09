//! The `java.lang` behaviour the factories' argument parsing inherits:
//! `Integer.parseInt`, `Float.parseFloat`, `Boolean.parseBoolean` and
//! `String.trim`, with the exceptions and messages JDK 21 raises.

use super::error::JavaException;
use super::jdk_character;

/// `NumberFormatException.forInputString(text, 10)`.
fn for_input_string(text: &str) -> JavaException {
    JavaException::number_format(format!("For input string: \"{text}\""))
}

/// `Integer.parseInt(text)`, radix 10. Any `Nd` digit counts, as
/// `Character.digit` decides it per UTF-16 unit.
pub(crate) fn parse_int(text: &str) -> Result<i32, JavaException> {
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.is_empty() {
        return Err(for_input_string(""));
    }
    let mut negative = false;
    let mut at = 0;
    let mut limit: i64 = -i64::from(i32::MAX);
    if units[0] < u16::from(b'0') {
        if units[0] == u16::from(b'-') {
            negative = true;
            limit = i64::from(i32::MIN);
        } else if units[0] != u16::from(b'+') {
            return Err(for_input_string(text));
        }
        if units.len() == 1 {
            return Err(for_input_string(text));
        }
        at += 1;
    }
    let minimum_before_multiply = limit / 10;
    let mut result: i64 = 0;
    while at < units.len() {
        let digit = jdk_character::decimal_digit_value(u32::from(units[at]));
        at += 1;
        let Some(digit) = digit else {
            return Err(for_input_string(text));
        };
        if result < minimum_before_multiply {
            return Err(for_input_string(text));
        }
        result *= 10;
        if result < limit + i64::from(digit) {
            return Err(for_input_string(text));
        }
        result -= i64::from(digit);
    }
    let value = if negative { result } else { -result };
    Ok(value as i32)
}

/// `Boolean.parseBoolean`: `"true"` ignoring case, anything else `false`.
pub(crate) fn parse_boolean(text: &str) -> bool {
    text.eq_ignore_ascii_case("true")
}

/// `String.trim()`: strips every unit at or below U+0020 from both ends.
pub(crate) fn trim(units: &[u16]) -> &[u16] {
    let start = units.iter().position(|&unit| unit > 0x20);
    let Some(start) = start else {
        return &[];
    };
    let end = units
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |end| end + 1);
    &units[start..end]
}

/// `String.trim()` over a Rust string.
pub(crate) fn trim_str(text: &str) -> &str {
    text.trim_matches(|character: char| character <= '\u{20}')
}

/// `Float.parseFloat(text)`: Java's floating-point literal grammar after a
/// `trim()`, with `NaN`, `Infinity`, hexadecimal significands and an
/// optional `f`/`d` suffix, correctly rounded to `float`.
pub(crate) fn parse_float(text: &str) -> Result<f32, JavaException> {
    let trimmed = trim_str(text);
    if trimmed.is_empty() {
        return Err(JavaException::number_format("empty String"));
    }
    // `readJavaFormatString` quotes the string after `trim`.
    parse_float_literal(trimmed).ok_or_else(|| for_input_string(trimmed))
}

/// The grammar of `FloatingDecimal.readJavaFormatString`, over a trimmed
/// string.
fn parse_float_literal(text: &str) -> Option<f32> {
    let (negative, unsigned) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let magnitude = match unsigned {
        "NaN" => f32::NAN,
        "Infinity" => f32::INFINITY,
        _ if unsigned.starts_with("0x") || unsigned.starts_with("0X") => {
            parse_hexadecimal(&unsigned[2..])?
        }
        _ => parse_decimal(unsigned)?,
    };
    Some(if negative { -magnitude } else { magnitude })
}

/// A decimal literal: digits, an optional point, an optional exponent and
/// an optional type suffix. At least one digit is required.
fn parse_decimal(text: &str) -> Option<f32> {
    let body = text.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(text);
    let bytes = body.as_bytes();
    let mut at = 0;
    let mut digits = 0;
    while at < bytes.len() && bytes[at].is_ascii_digit() {
        at += 1;
        digits += 1;
    }
    if at < bytes.len() && bytes[at] == b'.' {
        at += 1;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return None;
    }
    if at < bytes.len() && (bytes[at] == b'e' || bytes[at] == b'E') {
        at += 1;
        if at < bytes.len() && (bytes[at] == b'+' || bytes[at] == b'-') {
            at += 1;
        }
        let exponent_start = at;
        while at < bytes.len() && bytes[at].is_ascii_digit() {
            at += 1;
        }
        if at == exponent_start {
            return None;
        }
    }
    if at != bytes.len() {
        return None;
    }
    body.parse::<f32>().ok()
}

/// A hexadecimal literal after its `0x`: hex digits with an optional point,
/// a mandatory binary exponent, and an optional type suffix.
fn parse_hexadecimal(text: &str) -> Option<f32> {
    let body = text.strip_suffix(['f', 'F', 'd', 'D']).unwrap_or(text);
    let (significand, exponent) = body.split_once(['p', 'P'])?;
    let (whole, fraction) = significand.split_once('.').unwrap_or((significand, ""));
    if whole.is_empty() && fraction.is_empty() {
        return None;
    }
    if !whole
        .bytes()
        .chain(fraction.bytes())
        .all(|byte| byte.is_ascii_hexdigit())
    {
        return None;
    }
    let exponent = parse_binary_exponent(exponent)?;
    Some(round_hexadecimal(whole, fraction, exponent))
}

/// The exponent after `p`: an optional sign and decimal digits, saturated
/// far beyond anything a `float` can represent.
fn parse_binary_exponent(text: &str) -> Option<i64> {
    let (negative, digits) = match text.as_bytes().first()? {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let mut value: i64 = 0;
    for byte in digits.bytes() {
        value = (value * 10 + i64::from(byte - b'0')).min(1 << 40);
    }
    Some(if negative { -value } else { value })
}

/// Rounds `0x{whole}.{fraction}p{exponent}` to the nearest `float`, ties to
/// even, through an exact `f64` when it fits and a sticky bit otherwise.
fn round_hexadecimal(whole: &str, fraction: &str, exponent: i64) -> f32 {
    // Keep the leading 60 significant bits and a sticky bit for the rest.
    let mut significand: u64 = 0;
    let mut scale: i64 = 0;
    let mut sticky = false;
    let mut seen_nonzero = false;
    for (index, nibble) in whole.chars().chain(fraction.chars()).enumerate() {
        let value = u64::from(nibble.to_digit(16).unwrap_or(0));
        let in_fraction = index >= whole.len();
        seen_nonzero |= value != 0;
        if !seen_nonzero {
            if in_fraction {
                scale -= 4;
            }
            continue;
        }
        if significand >> 56 == 0 {
            significand = (significand << 4) | value;
            if in_fraction {
                scale -= 4;
            }
        } else {
            sticky |= value != 0;
            if !in_fraction {
                scale += 4;
            }
        }
    }
    if significand == 0 {
        return 0.0;
    }
    round_binary(significand, sticky, scale.saturating_add(exponent))
}

/// `significand · 2^exponent` (plus a sticky fraction) to `float`.
fn round_binary(significand: u64, sticky: bool, exponent: i64) -> f32 {
    let width = 64 - i64::from(significand.leading_zeros());
    // The binary exponent of the leading bit.
    let leading = width - 1 + exponent;
    if leading > 127 {
        return f32::INFINITY;
    }
    // Bits to keep: 24 for a normal result, fewer below 2^-126.
    let keep = if leading >= -126 {
        24
    } else {
        24 - (-126 - leading)
    };
    if keep <= 0 {
        // At most half the smallest subnormal: zero, unless above half.
        let half = keep == 0 && (significand.count_ones() > 1 || sticky);
        return if half { f32::from_bits(1) } else { 0.0 };
    }
    let drop = width - keep;
    let (mut kept, round_bit, rest) = if drop > 0 {
        let kept = significand >> drop;
        let round_bit = (significand >> (drop - 1)) & 1 == 1;
        let rest = significand & ((1u64 << (drop - 1)) - 1) != 0 || sticky;
        (kept, round_bit, rest)
    } else {
        (significand << (-drop), false, sticky)
    };
    if round_bit && (rest || kept & 1 == 1) {
        kept += 1;
    }
    let lowest_exponent = leading - (keep - 1);
    // `kept` may have carried to 25 bits; `f64` holds it exactly either way.
    #[allow(clippy::cast_precision_loss)] // at most 25 significant bits
    let value = (kept as f64) * 2f64.powi(lowest_exponent as i32);
    value as f32
}
