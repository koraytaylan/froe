//! `Double.parseDouble` / `Double.valueOf(String)` and `Float.parseFloat`.
//!
//! The grammar is the Javadoc's `FloatValue` (with JLS §3.10.2): leading
//! and trailing characters up to U+0020 trimmed, an optional sign, then
//! `NaN`, `Infinity`, a decimal literal or a hexadecimal one with its
//! mandatory binary exponent, then an optional `f`/`F`/`d`/`D` suffix that
//! never changes the value. Decimal values go through Rust's correctly
//! rounded parser for the target type (no double rounding for `float`);
//! hexadecimal values are rounded here, to nearest, ties to even. Refusals
//! say `empty String` when nothing is left after trimming, `multiple points`
//! for a second point in a decimal literal's opening run of digits and
//! points, and `For input string: "<trimmed text>"` otherwise.

use super::error::NumberFormatError;

/// `Double.parseDouble(text)`.
pub fn parse_double(text: &str) -> Result<f64, NumberFormatError> {
    let trimmed = trim(text)?;
    match literal(trimmed).ok_or_else(|| refused(trimmed))? {
        Literal::NotANumber => Ok(f64::NAN),
        Literal::Infinity { negative } => Ok(if negative {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }),
        Literal::Decimal(decimal) => decimal.parse().map_err(|_| refused(trimmed)),
        Literal::Hexadecimal(hexadecimal) => Ok(f64::from_bits(hexadecimal.round(&DOUBLE))),
    }
}

/// `Float.parseFloat(text)`.
pub fn parse_float(text: &str) -> Result<f32, NumberFormatError> {
    let trimmed = trim(text)?;
    match literal(trimmed).ok_or_else(|| refused(trimmed))? {
        Literal::NotANumber => Ok(f32::NAN),
        Literal::Infinity { negative } => Ok(if negative {
            f32::NEG_INFINITY
        } else {
            f32::INFINITY
        }),
        Literal::Decimal(decimal) => decimal.parse().map_err(|_| refused(trimmed)),
        Literal::Hexadecimal(hexadecimal) => Ok(f32::from_bits(hexadecimal.round(&FLOAT) as u32)),
    }
}

/// `String.trim()`, refusing what trims to nothing.
fn trim(text: &str) -> Result<&str, NumberFormatError> {
    let trimmed = text.trim_matches(|character| character <= ' ');
    if trimmed.is_empty() {
        Err(NumberFormatError::new("empty String"))
    } else {
        Ok(trimmed)
    }
}

/// The refusal of a trimmed text that breaks the grammar. A second `.` in
/// the run of ASCII digits and points that opens a decimal literal (after
/// the sign) is reported as `multiple points`, as the probe shows; every
/// other fault quotes the trimmed text.
fn refused(trimmed: &str) -> NumberFormatError {
    if multiple_points(trimmed) {
        return NumberFormatError::new("multiple points");
    }
    NumberFormatError::for_input(&trimmed.encode_utf16().collect::<Vec<_>>(), None)
}

/// Whether [`refused`] reports `multiple points` for `trimmed`.
fn multiple_points(trimmed: &str) -> bool {
    let body = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    let hexadecimal = body.starts_with("0x") || body.starts_with("0X");
    let points = body
        .bytes()
        .take_while(|byte| byte.is_ascii_digit() || *byte == b'.')
        .filter(|&byte| byte == b'.')
        .count();
    !hexadecimal && points > 1
}

/// `Double.parseDouble(text)` of a Java string, which may hold an unpaired
/// surrogate. Such a string never parses: trimming stops at the surrogate
/// (it is above U+0020) and no literal holds one, so it is refused as
/// [`parse_double`] refuses its text, the message quoting the trimmed
/// units exactly.
///
/// # Errors
///
/// As [`parse_double`].
pub fn parse_double_utf16(text: &[u16]) -> Result<f64, NumberFormatError> {
    if let Ok(text) = String::from_utf16(text) {
        return parse_double(&text);
    }
    let start = text.iter().position(|&unit| unit > 0x20).unwrap_or(0);
    let end = text
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |end| end + 1);
    let trimmed = &text[start..end];
    if multiple_points(&String::from_utf16_lossy(trimmed)) {
        return Err(NumberFormatError::new("multiple points"));
    }
    Err(NumberFormatError::for_input(trimmed, None))
}

/// What a trimmed text that follows the grammar denotes.
enum Literal<'a> {
    NotANumber,
    Infinity {
        negative: bool,
    },
    /// The text without its type suffix, which Rust's parser reads as is.
    Decimal(&'a str),
    Hexadecimal(Hexadecimal),
}

/// The literal `text` spells, or `None` if it breaks the grammar.
fn literal(text: &str) -> Option<Literal<'_>> {
    let bytes = text.as_bytes();
    let (negative, body) = match bytes.first() {
        Some(b'-') => (true, &bytes[1..]),
        Some(b'+') => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    match body {
        b"NaN" => return Some(Literal::NotANumber),
        b"Infinity" => return Some(Literal::Infinity { negative }),
        _ => {}
    }
    let suffixed = matches!(body.last(), Some(b'f' | b'F' | b'd' | b'D'));
    let body = &body[..body.len() - usize::from(suffixed)];
    if let Some(hexadecimal) = body
        .strip_prefix(b"0x")
        .or_else(|| body.strip_prefix(b"0X"))
    {
        return Hexadecimal::read(negative, hexadecimal).map(Literal::Hexadecimal);
    }
    decimal_is_well_formed(body)
        .then(|| Literal::Decimal(&text[..text.len() - usize::from(suffixed)]))
}

/// `digits [. digits] [(e|E) [sign] digits]` with at least one mantissa digit.
fn decimal_is_well_formed(body: &[u8]) -> bool {
    let mut position = 0;
    let mut mantissa_digits = 0;
    while body.get(position).is_some_and(u8::is_ascii_digit) {
        position += 1;
        mantissa_digits += 1;
    }
    if body.get(position) == Some(&b'.') {
        position += 1;
        while body.get(position).is_some_and(u8::is_ascii_digit) {
            position += 1;
            mantissa_digits += 1;
        }
    }
    if mantissa_digits == 0 {
        return false;
    }
    if matches!(body.get(position), Some(b'e' | b'E')) {
        position += 1;
        return signed_digits(&body[position..]).is_some();
    }
    position == body.len()
}

/// `[sign] digits` filling the whole of `text`: whether it is negative and
/// its digits.
fn signed_digits(text: &[u8]) -> Option<(bool, &[u8])> {
    let (negative, digits) = match text.first() {
        Some(b'-') => (true, &text[1..]),
        Some(b'+') => (false, &text[1..]),
        _ => (false, text),
    };
    (!digits.is_empty() && digits.iter().all(u8::is_ascii_digit)).then_some((negative, digits))
}

/// An IEEE 754 binary format: significand precision (hidden bit included),
/// the exponent of the least significant bit of the smallest subnormal,
/// and the largest unbiased exponent.
struct Format {
    precision: u32,
    minimum_lsb_exponent: i64,
    maximum_exponent: i64,
    sign_bit: u64,
}

const DOUBLE: Format = Format {
    precision: 53,
    minimum_lsb_exponent: -1074,
    maximum_exponent: 1023,
    sign_bit: 1 << 63,
};

const FLOAT: Format = Format {
    precision: 24,
    minimum_lsb_exponent: -149,
    maximum_exponent: 127,
    sign_bit: 1 << 31,
};

/// A hexadecimal literal's exact value: `significand × 2^exponent`, with
/// `sticky` set when nonzero digits beyond the kept ones were dropped.
struct Hexadecimal {
    negative: bool,
    significand: u128,
    exponent: i64,
    sticky: bool,
}

/// Hex digits kept exactly; 30 digits are 120 bits, far beyond any
/// format's precision plus its rounding bits.
const KEPT_HEX_DIGITS: u32 = 30;

/// Binary exponents beyond this magnitude overflow or underflow every
/// format anyway, so longer exponent texts saturate here.
const EXPONENT_CLAMP: i64 = 1 << 40;

impl Hexadecimal {
    /// Reads `hexdigits [. hexdigits] (p|P) [sign] digits`, at least one hex
    /// digit, after the `0x` prefix and before any suffix.
    fn read(negative: bool, text: &[u8]) -> Option<Self> {
        let marker = text.iter().position(|&byte| matches!(byte, b'p' | b'P'))?;
        let (mantissa, exponent) = (&text[..marker], &text[marker + 1..]);
        let (whole, fraction) = match mantissa.iter().position(|&byte| byte == b'.') {
            Some(point) => (&mantissa[..point], &mantissa[point + 1..]),
            None => (mantissa, &mantissa[..0]),
        };
        if whole.len() + fraction.len() == 0
            || !whole.iter().chain(fraction).all(u8::is_ascii_hexdigit)
        {
            return None;
        }
        let (exponent_negative, exponent_digits) = signed_digits(exponent)?;
        let mut binary_exponent: i64 = 0;
        for &digit in exponent_digits {
            binary_exponent = (binary_exponent * 10 + i64::from(digit - b'0')).min(EXPONENT_CLAMP);
        }
        if exponent_negative {
            binary_exponent = -binary_exponent;
        }
        let mut significand: u128 = 0;
        let mut kept = 0;
        let mut sticky = false;
        for (index, &digit) in whole.iter().chain(fraction).enumerate() {
            let value = u128::from(char::from(digit).to_digit(16).expect("checked hex digit"));
            let in_fraction = index >= whole.len();
            if kept < KEPT_HEX_DIGITS {
                if significand != 0 || value != 0 {
                    significand = significand * 16 + value;
                    kept += 1;
                }
                if in_fraction {
                    binary_exponent -= 4;
                }
            } else {
                sticky |= value != 0;
                if !in_fraction {
                    binary_exponent += 4;
                }
            }
        }
        Some(Self {
            negative,
            significand,
            exponent: binary_exponent,
            sticky,
        })
    }

    /// The bits of the value rounded to `format`, to nearest, ties to even.
    fn round(&self, format: &Format) -> u64 {
        let sign = if self.negative { format.sign_bit } else { 0 };
        if self.significand == 0 {
            return sign;
        }
        let precision = i64::from(format.precision);
        let length = i64::from(128 - self.significand.leading_zeros());
        let top = self.exponent + length - 1;
        let infinity =
            sign | (((format.maximum_exponent * 2 + 1) as u64) << (format.precision - 1));
        if top > format.maximum_exponent {
            return infinity;
        }
        let mut lsb = (top - (precision - 1)).max(format.minimum_lsb_exponent);
        let shift = lsb - self.exponent;
        let mut kept = if shift <= 0 {
            self.significand << (-shift)
        } else if shift > 128 {
            0
        } else {
            let kept = if shift == 128 {
                0
            } else {
                self.significand >> shift
            };
            let remainder = if shift == 128 {
                self.significand
            } else {
                self.significand & ((1u128 << shift) - 1)
            };
            let half = 1u128 << (shift - 1);
            let up = remainder > half || (remainder == half && (self.sticky || kept & 1 == 1));
            kept + u128::from(up)
        };
        if kept >> precision != 0 {
            kept >>= 1;
            lsb += 1;
        }
        let hidden = 1u128 << (precision - 1);
        if kept < hidden {
            return sign | kept as u64;
        }
        let exponent = lsb + precision - 1;
        if exponent > format.maximum_exponent {
            return infinity;
        }
        let biased = (exponent + format.maximum_exponent) as u64;
        sign | (biased << (precision - 1)) | (kept - hidden) as u64
    }
}
