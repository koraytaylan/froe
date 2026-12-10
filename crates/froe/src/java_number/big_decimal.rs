//! The part of `java.math.BigDecimal` froe uses: `new BigDecimal(String)`,
//! `toString()`, `longValue()`, `intValue()`, `compareTo` and
//! `valueOf(double)`.
//!
//! A value is an unscaled integer and a 32-bit scale, `unscaled × 10^-scale`.
//! The constructor reads an optional sign, decimal digits (any
//! `Character.digit(c, 10)` digit) with at most one `.`, and an optional
//! `e`/`E` exponent; the scale is the number of fraction digits minus the
//! exponent and must fit an `int`. Its refusals carry the messages the
//! probe recorded for each kind of fault.

use std::cmp::Ordering;
use std::fmt;

use super::digits::decimal_digit;
use super::error::NumberFormatError;
use super::to_string::double_to_string;

/// A `java.math.BigDecimal`.
///
/// `==` is Java's `equals` (value *and* scale: `1.0 != 1.00`); numeric
/// order, which ignores the scale, is [`BigDecimal::compare_to`].
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct BigDecimal {
    negative: bool,
    /// The unscaled magnitude's decimal digits (values 0–9), most
    /// significant first, without leading zeros; empty for zero.
    digits: Vec<u8>,
    scale: i32,
}

/// Texts longer than this (after the sign) name a stray character
/// differently: `Character array is missing "e" notation exponential mark.`
/// rather than `Character <c> is neither a decimal digit number, ...`.
const SHORT_TEXT: usize = 18;

/// The longest exponent, leading zeros aside, the constructor reads.
const EXPONENT_DIGITS: usize = 10;

const NOT_A_DIGIT_TAIL: &str =
    " is neither a decimal digit number, decimal point, nor \"e\" notation exponential mark.";

impl BigDecimal {
    /// `new BigDecimal(text)`.
    pub fn parse(text: &str) -> Result<Self, NumberFormatError> {
        Self::parse_utf16(&text.encode_utf16().collect::<Vec<_>>())
    }

    /// `new BigDecimal(text)` over the UTF-16 units of a Java string.
    pub fn parse_utf16(text: &[u16]) -> Result<Self, NumberFormatError> {
        let is = |unit: u16, ascii: u8| unit == u16::from(ascii);
        let (negative, rest) = match text.split_first() {
            None => return Err(NumberFormatError::without_message()),
            Some((&sign, rest)) if is(sign, b'-') => (true, rest),
            Some((&sign, rest)) if is(sign, b'+') => (false, rest),
            Some(_) => (false, text),
        };
        let mut digits = Vec::with_capacity(rest.len());
        let mut fraction_digits: i64 = 0;
        let mut seen_point = false;
        let mut exponent: Option<&[u16]> = None;
        for (index, &unit) in rest.iter().enumerate() {
            if let Some(value) = decimal_digit(unit) {
                digits.push(value as u8);
                if seen_point {
                    fraction_digits += 1;
                }
            } else if is(unit, b'.') {
                if seen_point {
                    return Err(NumberFormatError::new(
                        "Character array contains more than one decimal point.",
                    ));
                }
                seen_point = true;
            } else if is(unit, b'e') || is(unit, b'E') {
                exponent = Some(&rest[index + 1..]);
                break;
            } else if rest.len() > SHORT_TEXT {
                return Err(NumberFormatError::new(
                    "Character array is missing \"e\" notation exponential mark.",
                ));
            } else {
                let mut message: Vec<u16> = "Character ".encode_utf16().collect();
                message.push(unit);
                message.extend(NOT_A_DIGIT_TAIL.encode_utf16());
                return Err(NumberFormatError::from_units(message));
            }
        }
        let exponent = match exponent {
            Some(exponent) => read_exponent(exponent)?,
            None => 0,
        };
        if digits.is_empty() {
            return Err(NumberFormatError::new("No digits found."));
        }
        let scale = i32::try_from(fraction_digits - exponent)
            .map_err(|_| NumberFormatError::new("Exponent overflow."))?;
        let leading_zeros = digits.iter().take_while(|&&digit| digit == 0).count();
        digits.drain(..leading_zeros);
        Ok(Self {
            negative: negative && !digits.is_empty(),
            digits,
            scale,
        })
    }

    /// `BigDecimal.valueOf(value)`: the `BigDecimal` of
    /// `Double.toString(value)`, so NaN and the infinities are refused.
    pub fn value_of_double(value: f64) -> Result<Self, NumberFormatError> {
        Self::parse(&double_to_string(value))
    }

    /// `scale()`.
    #[must_use]
    pub fn scale(&self) -> i32 {
        self.scale
    }

    /// `signum()`: −1, 0 or 1.
    #[must_use]
    pub fn signum(&self) -> i32 {
        match (self.digits.is_empty(), self.negative) {
            (true, _) => 0,
            (false, true) => -1,
            (false, false) => 1,
        }
    }

    /// `longValue()`: the integer part (truncated toward zero), reduced to
    /// its low 64 bits in two's complement.
    #[must_use]
    pub fn long_value(&self) -> i64 {
        let scale = i64::from(self.scale);
        let kept = if scale >= 0 {
            let kept = (self.digits.len() as i64 - scale).max(0) as usize;
            &self.digits[..kept]
        } else {
            &self.digits[..]
        };
        let mut low: u64 = kept.iter().fold(0u64, |low, &digit| {
            low.wrapping_mul(10).wrapping_add(u64::from(digit))
        });
        if scale < 0 {
            // 10^64 is a multiple of 2^64, so a larger shift leaves nothing.
            if -scale >= 64 {
                low = 0;
            } else {
                for _ in 0..-scale {
                    low = low.wrapping_mul(10);
                }
            }
        }
        let low = low as i64;
        if self.negative {
            low.wrapping_neg()
        } else {
            low
        }
    }

    /// `intValue()`: the low 32 bits of the integer part.
    #[must_use]
    pub fn int_value(&self) -> i32 {
        self.long_value() as i32
    }

    /// `compareTo`: numeric order, ignoring the scale (`1.0` equals `1.00`).
    #[must_use]
    pub fn compare_to(&self, other: &Self) -> Ordering {
        let order = self.signum().cmp(&other.signum());
        if order != Ordering::Equal || self.signum() == 0 {
            return order;
        }
        let magnitude = self
            .adjusted_exponent()
            .cmp(&other.adjusted_exponent())
            .then_with(|| {
                let length = self.digits.len().max(other.digits.len());
                let digit =
                    |value: &Self, index: usize| value.digits.get(index).copied().unwrap_or(0);
                (0..length)
                    .map(|index| digit(self, index).cmp(&digit(other, index)))
                    .find(|order| *order != Ordering::Equal)
                    .unwrap_or(Ordering::Equal)
            });
        if self.negative {
            magnitude.reverse()
        } else {
            magnitude
        }
    }

    /// The exponent of the most significant digit: `-scale + (precision - 1)`.
    fn adjusted_exponent(&self) -> i64 {
        -i64::from(self.scale) + self.digits.len().max(1) as i64 - 1
    }
}

/// The exponent after `e`/`E`: an optional sign, then at least one digit
/// (a `null` message without one), at most ten of them after any leading
/// zeros.
fn read_exponent(text: &[u16]) -> Result<i64, NumberFormatError> {
    let (negative, digits) = match text.split_first() {
        Some((&sign, rest)) if sign == u16::from(b'-') => (true, rest),
        Some((&sign, rest)) if sign == u16::from(b'+') => (false, rest),
        _ => (false, text),
    };
    if digits.is_empty() {
        return Err(NumberFormatError::without_message());
    }
    let zeros = digits
        .iter()
        .take_while(|&&unit| decimal_digit(unit) == Some(0))
        .count();
    let digits = &digits[zeros..];
    if digits.len() > EXPONENT_DIGITS {
        return Err(NumberFormatError::new("Too many nonzero exponent digits."));
    }
    let mut magnitude: i64 = 0;
    for &unit in digits {
        let value = decimal_digit(unit).ok_or_else(|| NumberFormatError::new("Not a digit."))?;
        magnitude = magnitude * 10 + i64::from(value);
    }
    Ok(if negative { -magnitude } else { magnitude })
}

impl fmt::Display for BigDecimal {
    /// `toString()`: plain notation when the scale is not negative and the
    /// adjusted exponent is at least −6, scientific `d[.ddd]E±n` otherwise.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut text = String::with_capacity(self.digits.len() + 16);
        if self.negative {
            text.push('-');
        }
        let coefficient: String = if self.digits.is_empty() {
            "0".to_owned()
        } else {
            self.digits
                .iter()
                .map(|&digit| char::from(b'0' + digit))
                .collect()
        };
        let adjusted = self.adjusted_exponent();
        let scale = i64::from(self.scale);
        if scale >= 0 && adjusted >= -6 {
            let length = coefficient.len() as i64;
            if scale == 0 {
                text.push_str(&coefficient);
            } else if length > scale {
                let point = (length - scale) as usize;
                text.push_str(&coefficient[..point]);
                text.push('.');
                text.push_str(&coefficient[point..]);
            } else {
                text.push_str("0.");
                for _ in 0..scale - length {
                    text.push('0');
                }
                text.push_str(&coefficient);
            }
        } else {
            text.push_str(&coefficient[..1]);
            if coefficient.len() > 1 {
                text.push('.');
                text.push_str(&coefficient[1..]);
            }
            if adjusted != 0 {
                text.push('E');
                if adjusted > 0 {
                    text.push('+');
                }
                text.push_str(&adjusted.to_string());
            }
        }
        formatter.write_str(&text)
    }
}
