//! The Java string conversions `CMapParser` relies on.

/// `new String(bytes, UTF_16BE)` under the JDK's `REPLACE` action: a pair
/// of surrogates decodes to one character; a low surrogate alone, or a high surrogate followed by anything but a low one (both units
/// then) is one U+FFFD; so is whatever is left at the end (an odd byte,
/// or a high surrogate with at most one byte after it).
pub(super) fn utf16_be(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while bytes.len() - index >= 2 {
        let unit = u16::from_be_bytes([bytes[index], bytes[index + 1]]);
        if (0xD800..0xDC00).contains(&unit) {
            if bytes.len() - index < 4 {
                break;
            }
            let low = u16::from_be_bytes([bytes[index + 2], bytes[index + 3]]);
            if (0xDC00..0xE000).contains(&low) {
                let code_point =
                    0x10000 + ((u32::from(unit) - 0xD800) << 10) + (u32::from(low) - 0xDC00);
                text.push(char::from_u32(code_point).unwrap_or(char::REPLACEMENT_CHARACTER));
            } else {
                text.push(char::REPLACEMENT_CHARACTER);
            }
            index += 4;
        } else {
            text.push(char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER));
            index += 2;
        }
    }
    if index < bytes.len() {
        text.push(char::REPLACEMENT_CHARACTER);
    }
    text
}

/// `(char) b` for each byte: ISO-8859-1.
pub(super) fn latin1(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| char::from(*byte)).collect()
}

/// `Double.toString(value)` (JDK 19+, shortest digits that round-trip):
/// plain notation for magnitudes in [10⁻³, 10⁷), else `d.dddE±n`, always
/// with a digit after the point.
pub(super) fn double_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity" } else { "-Infinity" }.to_owned();
    }
    if value == 0.0 {
        return if value.is_sign_negative() {
            "-0.0"
        } else {
            "0.0"
        }
        .to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // `{:e}` gives the shortest round-trip digits: `d[.ddd]e[-]n`.
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    if (-3..7).contains(&exponent) {
        let point = exponent + 1;
        let (integer, fraction) = if point <= 0 {
            let zeros = "0".repeat(point.unsigned_abs() as usize);
            ("0".to_owned(), format!("{zeros}{digits}"))
        } else if point as usize >= digits.len() {
            let zeros = "0".repeat(point as usize - digits.len());
            (format!("{digits}{zeros}"), "0".to_owned())
        } else {
            let (integer, fraction) = digits.split_at(point as usize);
            (integer.to_owned(), fraction.to_owned())
        };
        format!("{sign}{integer}.{fraction}")
    } else {
        let (first, rest) = digits.split_at(1);
        let rest = if rest.is_empty() { "0" } else { rest };
        format!("{sign}{first}.{rest}E{exponent}")
    }
}
