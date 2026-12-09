//! `COSNumber.get(String)`, `COSFloat(String)` and the `Float.parseFloat`
//! the header version goes through.

use crate::tika::pdf::cos::{Object, PdfError, PdfResult, Real};

/// What `COSNumber.get` makes of a token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Number {
    /// A `COSInteger`; `valid` is false for `OUT_OF_RANGE_MAX/MIN`.
    Integer {
        /// The value (`Long.MAX_VALUE`/`MIN_VALUE` when out of range).
        value: i64,
        /// `COSInteger.isValid()`.
        valid: bool,
    },
    /// A `COSFloat`.
    Real(Real),
}

impl Number {
    /// The COS object.
    pub(crate) fn object(self) -> Object {
        match self {
            Self::Integer { value, .. } => Object::Integer(value),
            Self::Real(value) => Object::Real(value),
        }
    }
}

/// An `IOException` for a token that is not a number.
fn not_a_number(token: &str) -> PdfError {
    PdfError::Io(format!("Not a number: {token}"))
}

/// `COSNumber.get(String)`.
pub(crate) fn cos_number(token: &str) -> PdfResult<Number> {
    let bytes = token.as_bytes();
    if bytes.len() == 1 {
        let digit = bytes[0];
        return match digit {
            b'0'..=b'9' => Ok(Number::Integer {
                value: i64::from(digit - b'0'),
                valid: true,
            }),
            b'-' | b'.' => Ok(Number::Integer {
                value: 0,
                valid: true,
            }),
            _ => Err(not_a_number(token)),
        };
    }
    if bytes.iter().any(|&byte| byte == b'.' || byte == b'e') {
        return cos_float(token).map(Number::Real);
    }
    let unsigned = token.strip_prefix('+').unwrap_or(token);
    if let Some(value) = java_parse_long(unsigned) {
        return Ok(Number::Integer { value, valid: true });
    }
    let digits = token
        .strip_prefix('+')
        .or_else(|| token.strip_prefix('-'))
        .unwrap_or(token);
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(not_a_number(token));
    }
    let value = if token.starts_with('-') {
        i64::MIN
    } else {
        i64::MAX
    };
    Ok(Number::Integer {
        value,
        valid: false,
    })
}

/// `Long.parseLong(String)` (radix 10), `None` for a `NumberFormatException`.
pub(crate) fn java_parse_long(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    let (negative, digits) = match bytes.first()? {
        b'-' => (true, &bytes[1..]),
        b'+' => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    for &byte in digits {
        if !byte.is_ascii_digit() {
            return None;
        }
        let digit = i64::from(byte - b'0');
        value = value.checked_mul(10)?.checked_sub(digit)?;
    }
    if negative {
        Some(value)
    } else {
        value.checked_neg()
    }
}

/// `Integer.parseInt(String)` (radix 10).
pub(crate) fn java_parse_int(text: &str) -> Option<i32> {
    i32::try_from(java_parse_long(text)?).ok()
}

/// `new COSFloat(String)`: the `BigDecimal` of the token, else of its
/// repairs of `--1`, `0.-1` and `-1.-1`, else an `IOException`.
pub(crate) fn cos_float(token: &str) -> PdfResult<Real> {
    let error = || {
        PdfError::Io(format!(
            "Error expected floating point number actual='{token}'"
        ))
    };
    if let Some(real) = Real::parse(token) {
        return Ok(real);
    }
    let repaired = repair_float(token).ok_or_else(error)?;
    Real::parse(&repaired).ok_or_else(error)
}

/// `COSFloat`'s fallbacks after a `NumberFormatException`.
fn repair_float(token: &str) -> Option<String> {
    if let Some(rest) = token.strip_prefix("--") {
        return Some(format!("-{rest}"));
    }
    if matches_zero_dot_minus(token) {
        return Some(format!("-{}", token.replacen('-', "", 1)));
    }
    if matches_minus_dot_minus(token) {
        return Some(format!("-{}", token.replace('-', "")));
    }
    None
}

/// `^0\.0*\-\d+` (`String.matches`: the whole token).
fn matches_zero_dot_minus(token: &str) -> bool {
    let Some(rest) = token.strip_prefix("0.") else {
        return false;
    };
    let rest = rest.trim_start_matches('0');
    rest.strip_prefix('-')
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// `^-\d+\.-\d+` (the whole token).
fn matches_minus_dot_minus(token: &str) -> bool {
    let Some(rest) = token.strip_prefix('-') else {
        return false;
    };
    let Some((whole, fraction)) = rest.split_once(".-") else {
        return false;
    };
    let all_digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    all_digits(whole) && all_digits(fraction)
}

/// `Float.parseFloat` for the header's version text, `None` for a
/// `NumberFormatException`. Only decimal forms are accepted (the text is
/// at most three characters, too short for `NaN`, `Infinity` or a
/// hexadecimal float).
pub(crate) fn java_parse_float(text: &str) -> Option<f32> {
    let trimmed = text.trim_matches(|character: char| character <= ' ');
    let body = trimmed
        .strip_suffix(['f', 'F', 'd', 'D'])
        .unwrap_or(trimmed);
    let bytes = body.as_bytes();
    let mut index = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let mut digits = 0;
    let mut dot = false;
    while let Some(&byte) = bytes.get(index) {
        if byte.is_ascii_digit() {
            digits += 1;
        } else if byte == b'.' && !dot {
            dot = true;
        } else {
            break;
        }
        index += 1;
    }
    if digits == 0 {
        return None;
    }
    if index < bytes.len() {
        if !matches!(bytes[index], b'e' | b'E') {
            return None;
        }
        let exponent = &body[index + 1..];
        let exponent_digits = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        if exponent_digits.is_empty() || !exponent_digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    body.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A real with this float value (`COSFloat.equals` compares floats).
    fn real(value: f32) -> Number {
        Number::Real(Real::from_f32(value))
    }

    #[test]
    fn integers_and_reals() {
        assert_eq!(
            cos_number("12").unwrap(),
            Number::Integer {
                value: 12,
                valid: true
            }
        );
        assert_eq!(
            cos_number("+7").unwrap(),
            Number::Integer {
                value: 7,
                valid: true
            }
        );
        assert_eq!(
            cos_number("-").unwrap(),
            Number::Integer {
                value: 0,
                valid: true
            }
        );
        assert_eq!(
            cos_number("99999999999999999999").unwrap(),
            Number::Integer {
                value: i64::MAX,
                valid: false
            }
        );
        assert!(cos_number("1-2").is_err());
        assert!(cos_number("1E5").is_err());
        assert_eq!(cos_number("1.5").unwrap(), real(1.5));
        assert_eq!(cos_number("--1.5").unwrap(), real(-1.5));
        assert_eq!(cos_number("0.-5").unwrap(), real(-0.5));
        assert_eq!(cos_number("-5.-3").unwrap(), real(-5.3));
        assert_eq!(cos_number("1e400").unwrap(), real(f32::MAX));
        assert_eq!(cos_number("1e-50").unwrap(), real(0.0));
        assert_eq!(cos_number("5.").unwrap(), real(5.0));
        assert!(cos_number("1.2.3").is_err());
    }

    #[test]
    fn header_floats() {
        assert_eq!(java_parse_float("1.4"), Some(1.4));
        assert_eq!(java_parse_float("1e5"), Some(100_000.0));
        assert_eq!(java_parse_float("1.f"), Some(1.0));
        assert_eq!(java_parse_float("1x5"), None);
        assert_eq!(java_parse_float(" 1."), Some(1.0));
    }
}
