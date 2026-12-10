//! `Double.toString(double)` and `Float.toString(float)` (JDK 19 and later).
//!
//! The Javadoc fixes the output completely. The decimal chosen for a finite
//! nonzero magnitude `m` is the shortest one that rounds to `m`, the closest
//! to `m` among those (ties to an even last digit); when the shortest has a
//! single digit, the decimals of *two* digits compete too. Rust's `{:e}`
//! formatting gives the shortest closest digits; `{:.1e}` gives the
//! correctly rounded two-digit decimal, which wins when it still rounds to
//! `m` (a nearer two-digit decimal than the one-digit one, which only the
//! smallest subnormals have). The layout is Java's: plain notation with at
//! least one fractional digit for decimal exponents −3…6, computerized
//! scientific notation `d.dddE<n>` otherwise.

/// The selected decimal: significant digits (ASCII, no trailing zero unless
/// it is the only digit) and the decimal exponent of the first digit.
struct Decimal {
    digits: Vec<u8>,
    exponent: i32,
}

impl Decimal {
    /// Reads Rust's `{:e}` output, `d[.ddd]e<exponent>`.
    fn from_scientific(text: &str) -> Self {
        let (mantissa, exponent) = text.split_once('e').expect("{:e} output has an exponent");
        let mut digits: Vec<u8> = mantissa.bytes().filter(u8::is_ascii_digit).collect();
        while digits.len() > 1 && digits.last() == Some(&b'0') {
            digits.pop();
        }
        Self {
            digits,
            exponent: exponent.parse().expect("{:e} exponent is an integer"),
        }
    }
}

/// `Double.toString(value)`.
#[must_use]
pub fn double_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    render(
        value.is_sign_negative(),
        value.is_infinite(),
        value == 0.0,
        || {
            let magnitude = value.abs();
            select(
                &format!("{magnitude:e}"),
                || format!("{magnitude:.1e}"),
                magnitude,
                |text| {
                    text.parse::<f64>()
                        .is_ok_and(|parsed| parsed.to_bits() == magnitude.to_bits())
                },
            )
        },
    )
}

/// `Float.toString(value)`.
#[must_use]
pub fn float_to_string(value: f32) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    render(
        value.is_sign_negative(),
        value.is_infinite(),
        value == 0.0,
        || {
            let magnitude = value.abs();
            select(
                &format!("{magnitude:e}"),
                || format!("{magnitude:.1e}"),
                f64::from(magnitude),
                |text| {
                    text.parse::<f32>()
                        .is_ok_and(|parsed| parsed.to_bits() == magnitude.to_bits())
                },
            )
        },
    )
}

/// The sign, the spellings of infinity and zero, and the layout of the
/// decimal `finite` selects for any other magnitude.
fn render(negative: bool, infinite: bool, zero: bool, finite: impl FnOnce() -> Decimal) -> String {
    let mut text = String::with_capacity(24);
    if negative {
        text.push('-');
    }
    if infinite {
        text.push_str("Infinity");
    } else if zero {
        text.push_str("0.0");
    } else {
        layout(&finite(), &mut text);
    }
    text
}

/// The shortest decimal, the closest of the shortest with ties to an even
/// last digit; or the two-digit one when the shortest has one digit and the
/// correctly rounded two-digit decimal still reads back as the same value
/// (it is then at least as close, being the nearest).
///
/// Rust's shortest form is the closest one, but settles a tie between two
/// equally close candidates upwards, where Java takes the even one. A tie
/// needs the exact value to have one digit more than the shortest form,
/// that digit being 5, so only values with a short exact expansion are
/// checked.
fn select(
    shortest: &str,
    two_digits: impl FnOnce() -> String,
    exact: f64,
    reads_back: impl Fn(&str) -> bool,
) -> Decimal {
    let mut decimal = Decimal::from_scientific(shortest);
    if let Some(even) = even_of_tie(&decimal, exact)
        && reads_back(&even.scientific())
    {
        decimal = even;
    }
    if decimal.digits.len() == 1 {
        let two_digits = two_digits();
        if reads_back(&two_digits) {
            return Decimal::from_scientific(&two_digits);
        }
    }
    decimal
}

impl Decimal {
    /// `d[.ddd]e<exponent>`, which Rust's float parsers read.
    fn scientific(&self) -> String {
        let mut text = String::with_capacity(self.digits.len() + 8);
        text.push(char::from(self.digits[0]));
        if self.digits.len() > 1 {
            text.push('.');
            text.extend(self.digits[1..].iter().map(|&digit| char::from(digit)));
        }
        text.push('e');
        text.push_str(&self.exponent.to_string());
        text
    }

    /// The decimal `significand × 10^exponent`.
    fn from_integer(significand: u128, exponent: i32) -> Self {
        let text = significand.to_string();
        let first = exponent + text.len() as i32 - 1;
        let mut digits = text.into_bytes();
        while digits.len() > 1 && digits.last() == Some(&b'0') {
            digits.pop();
        }
        Self {
            digits,
            exponent: first,
        }
    }
}

/// When the positive `magnitude` lies exactly halfway between two decimals
/// as long as `shortest`, the one of them with an even last digit.
fn even_of_tie(shortest: &Decimal, magnitude: f64) -> Option<Decimal> {
    let (exact, scale) = exact_decimal(magnitude)?;
    let length = shortest.digits.len();
    if exact % 10 != 5 || exact.checked_ilog10()? as usize != length {
        return None;
    }
    let lower = exact / 10;
    let even = if lower % 2 == 0 { lower } else { lower + 1 };
    Some(Decimal::from_integer(even, 1 - scale))
}

/// The exact value of the positive finite `magnitude` as
/// `significand × 10^-scale`, when the significand has at most 19 digits.
/// It never ends in a zero: a binary fraction's expansion ends in 5, and an
/// integer without a factor 5 ends in neither.
fn exact_decimal(magnitude: f64) -> Option<(u128, i32)> {
    const LIMIT: u128 = 10_000_000_000_000_000_000;
    let bits = magnitude.to_bits();
    let field = (bits >> 52) as i32;
    let fraction = bits & ((1 << 52) - 1);
    let (mut significand, mut exponent) = if field == 0 {
        (fraction, -1074)
    } else {
        (fraction | 1 << 52, field - 1075)
    };
    let zeros = significand.trailing_zeros();
    significand >>= zeros;
    exponent += zeros as i32;
    if exponent >= 0 {
        let value = u128::from(significand).checked_shl(exponent as u32)?;
        return (exponent < 64 && value < LIMIT).then_some((value, 0));
    }
    let mut value = u128::from(significand);
    for _ in 0..-exponent {
        value *= 5;
        if value >= LIMIT {
            return None;
        }
    }
    Some((value, -exponent))
}

/// Java's layout of `decimal` (§2.3 of the spec).
fn layout(decimal: &Decimal, text: &mut String) {
    let digits = &decimal.digits;
    let exponent = decimal.exponent;
    let push_digits = |text: &mut String, digits: &[u8]| {
        text.extend(digits.iter().map(|&digit| char::from(digit)));
    };
    if (-3..0).contains(&exponent) {
        text.push_str("0.");
        for _ in 1..-exponent {
            text.push('0');
        }
        push_digits(text, digits);
    } else if (0..7).contains(&exponent) {
        let whole = exponent as usize + 1;
        if digits.len() <= whole {
            push_digits(text, digits);
            for _ in digits.len()..whole {
                text.push('0');
            }
            text.push_str(".0");
        } else {
            push_digits(text, &digits[..whole]);
            text.push('.');
            push_digits(text, &digits[whole..]);
        }
    } else {
        text.push(char::from(digits[0]));
        text.push('.');
        if digits.len() == 1 {
            text.push('0');
        } else {
            push_digits(text, &digits[1..]);
        }
        text.push('E');
        text.push_str(&exponent.to_string());
    }
}
