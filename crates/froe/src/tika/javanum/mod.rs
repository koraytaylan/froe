//! The JDK 21 number conversions the small parsers' output depends on:
//! `Float.toString`, `Double.toString`, `Float.parseFloat` and
//! `Integer.parseInt`.
//!
//! `Float.toString` and `Double.toString` are [`crate::tika::jlang`]'s: the
//! shortest decimal that rounds to the value, the closer one of two, and two
//! digits where the shortest has one (which changes only the smallest
//! subnormals). The layout is the JDK's: plain for 10^-3 ≤ |v| < 10^7 with
//! at least one fraction digit, otherwise `d.dddE±n`.

/// `Double.toString(value)`.
#[must_use]
pub(crate) fn double_to_string(value: f64) -> String {
    crate::tika::jlang::double_to_string(value)
}

/// `Float.toString(value)`.
#[must_use]
pub(crate) fn float_to_string(value: f32) -> String {
    crate::tika::jlang::float_to_string(value)
}

/// `Integer.parseInt(text, radix)` for text of chars up to U+00FF (where
/// `Character.digit` knows only ASCII digits and letters): `None` for its
/// `NumberFormatException`.
#[must_use]
pub(crate) fn parse_int(text: &[u16], radix: u32) -> Option<i32> {
    let (negative, digits) = match text.first() {
        Some(&unit) if unit == u16::from(b'-') => (true, &text[1..]),
        Some(&unit) if unit == u16::from(b'+') => (false, &text[1..]),
        Some(_) => (false, text),
        None => return None,
    };
    if digits.is_empty() {
        return None;
    }
    let mut value: i64 = 0;
    for &unit in digits {
        let digit = char::from_u32(u32::from(unit))?.to_digit(radix)?;
        value = value * i64::from(radix) + i64::from(digit);
        if value > i64::from(i32::MAX) + 1 {
            return None;
        }
    }
    let value = if negative { -value } else { value };
    i32::try_from(value).ok()
}

/// `Float.parseFloat(text)` (`FloatingDecimal.readJavaFormatString`): the
/// value, or `None` for its `NumberFormatException`.
#[must_use]
pub(crate) fn parse_float(text: &[u16]) -> Option<f32> {
    // `String.trim`.
    let start = text.iter().position(|&unit| unit > 0x20)?;
    let end = text.iter().rposition(|&unit| unit > 0x20)? + 1;
    let text: Vec<u8> = text[start..end]
        .iter()
        .map(|&unit| u8::try_from(unit).unwrap_or(0xFF))
        .collect();
    let (negative, mut i) = match text[0] {
        b'-' => (true, 1),
        b'+' => (false, 1),
        _ => (false, 0),
    };
    let sign = if negative { -1.0 } else { 1.0 };
    let rest = text.get(i..).filter(|rest| !rest.is_empty())?;
    match rest[0] {
        b'N' => return (rest == b"NaN").then_some(f32::NAN),
        b'I' => return (rest == b"Infinity").then_some(sign * f32::INFINITY),
        b'0' if matches!(rest.get(1), Some(b'x' | b'X')) => return parse_hex(&text),
        _ => {}
    }
    let mut mantissa = String::new();
    let mut seen_digit = false;
    let mut seen_point = false;
    let mut point_digits: i64 = 0;
    while i < text.len() {
        match text[i] {
            digit @ b'0'..=b'9' => {
                seen_digit = true;
                mantissa.push(char::from(digit));
                if seen_point {
                    point_digits += 1;
                }
            }
            b'.' if !seen_point => seen_point = true,
            b'.' => return None,
            _ => break,
        }
        i += 1;
    }
    if !seen_digit {
        return None;
    }
    let mut exponent: i64 = 0;
    if i < text.len() && matches!(text[i], b'e' | b'E') {
        i += 1;
        let exponent_sign = match text.get(i) {
            Some(b'-') => {
                i += 1;
                -1
            }
            Some(b'+') => {
                i += 1;
                1
            }
            Some(_) => 1,
            None => return None,
        };
        let at = i;
        while i < text.len() && text[i].is_ascii_digit() {
            exponent = (exponent * 10 + i64::from(text[i] - b'0')).min(1_000_000_000);
            i += 1;
        }
        if i == at {
            return None;
        }
        exponent *= exponent_sign;
    }
    if i < text.len() && !(i == text.len() - 1 && matches!(text[i], b'f' | b'F' | b'd' | b'D')) {
        return None;
    }
    let exponent = (exponent - point_digits).clamp(-100_000, 100_000);
    let value: f32 = format!("{mantissa}e{exponent}").parse().ok()?;
    Some(sign * value)
}

/// `parseHexString`: `[-+]?0[xX](hex+\.?|hex*\.hex+)[pP][-+]?digit+[fFdD]?`,
/// rounded to the nearest `float`.
fn parse_hex(text: &[u8]) -> Option<f32> {
    let (negative, body) = match text[0] {
        b'-' => (true, &text[1..]),
        b'+' => (false, &text[1..]),
        _ => (false, text),
    };
    let body = body.get(2..)?;
    let p = body.iter().position(|&byte| byte == b'p' || byte == b'P')?;
    let (significand, exponent_text) = (&body[..p], &body[p + 1..]);
    let (integer, fraction) = match significand.iter().position(|&byte| byte == b'.') {
        Some(point) => (&significand[..point], &significand[point + 1..]),
        None => (significand, &[][..]),
    };
    if integer.is_empty() && fraction.is_empty()
        || !integer.iter().chain(fraction).all(u8::is_ascii_hexdigit)
    {
        return None;
    }
    let exponent_text = match exponent_text.last() {
        Some(b'f' | b'F' | b'd' | b'D') => &exponent_text[..exponent_text.len() - 1],
        _ => exponent_text,
    };
    let (exponent_negative, exponent_digits) = match exponent_text.first() {
        Some(b'-') => (true, &exponent_text[1..]),
        Some(b'+') => (false, &exponent_text[1..]),
        _ => (false, exponent_text),
    };
    if exponent_digits.is_empty() || !exponent_digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let mut exponent: i64 = 0;
    for &digit in exponent_digits {
        exponent = (exponent * 10 + i64::from(digit - b'0')).min(1_000_000_000);
    }
    if exponent_negative {
        exponent = -exponent;
    }
    // The significand's bits, the first 120 kept and the rest sticky.
    let mut bits: u128 = 0;
    let mut kept = 0;
    let mut sticky = false;
    let mut scale: i64 = 0;
    let mut leading = true;
    for (index, &digit) in integer.iter().chain(fraction).enumerate() {
        let value = u128::from(char::from(digit).to_digit(16).unwrap_or(0));
        let in_fraction = index >= integer.len();
        if leading && value == 0 {
            if in_fraction {
                scale -= 4;
            }
            continue;
        }
        leading = false;
        if kept < 30 {
            bits = bits << 4 | value;
            kept += 1;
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
    let magnitude = round_to_f32(bits, exponent + scale, sticky);
    Some(if negative { -magnitude } else { magnitude })
}

/// `bits × 2^exponent` (plus a sticky fraction below `bits`) rounded to
/// the nearest `float`, ties to even.
fn round_to_f32(bits: u128, exponent: i64, sticky: bool) -> f32 {
    if bits == 0 {
        return 0.0;
    }
    let width = 128 - i64::from(bits.leading_zeros());
    // The value is in [2^(width-1+exponent), 2^(width+exponent)).
    let top = width - 1 + exponent;
    if top > 127 {
        return f32::INFINITY;
    }
    // The float's least significant bit: 2^(top-23), at least 2^-149.
    let lsb = (top - 23).max(-149);
    let shift = lsb - exponent;
    let (mut significand, round_up) = if shift <= 0 {
        (bits << u32::try_from(-shift).unwrap_or(0).min(100), false)
    } else if shift > 127 {
        (0, false)
    } else {
        let shift = u32::try_from(shift).unwrap_or(0);
        let kept = bits >> shift;
        let remainder = bits & ((1u128 << shift) - 1);
        let half = 1u128 << (shift - 1);
        let above = remainder > half || remainder == half && (sticky || kept & 1 == 1);
        (kept, above)
    };
    if round_up {
        significand += 1;
    }
    // `significand × 2^lsb`, exact in f64 before the final conversion.
    #[expect(
        clippy::cast_precision_loss,
        reason = "exact: at most 25 significant bits"
    )]
    let value = significand as f64 * 2f64.powi(i32::try_from(lsb).unwrap_or(0));
    #[expect(
        clippy::cast_possible_truncation,
        reason = "exact: at most 25 significant bits"
    )]
    let value = value as f32;
    value
}
