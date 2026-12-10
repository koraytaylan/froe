//! The few `java.lang` and `java.util` behaviours the media parsers' output
//! depends on, as the image's JDK 21.0.10 has them: `Float.toString` and
//! `Double.toString` (the shortest-decimal algorithm of JDK 19 and later),
//! `Integer.parseInt`, `String.trim`, `String.hashCode` and the iteration
//! order of a `HashMap` with `String` keys, and `Date.toString` in the
//! image's default time zone (`Etc/UTC`).

mod date;
mod hash_map;

pub(crate) use date::date_to_string;
pub(crate) use hash_map::HashMapOrder;

/// `Float.toString(value)`.
pub(crate) fn float_to_string(value: f32) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    let shortest = format!("{:e}", value.abs());
    let two = format!("{:.1e}", value.abs());
    layout(
        value.is_sign_negative(),
        value.is_infinite(),
        &shortest,
        &two,
    )
}

/// `Double.toString(value)`.
pub(crate) fn double_to_string(value: f64) -> String {
    if value.is_nan() {
        return "NaN".to_owned();
    }
    let shortest = format!("{:e}", value.abs());
    let two = format!("{:.1e}", value.abs());
    layout(
        value.is_sign_negative(),
        value.is_infinite(),
        &shortest,
        &two,
    )
}

/// Lays out the decimal Java chooses — the shortest that rounds to the
/// value, or, when that has one digit, the closest with two — as
/// `Double.toString` does: plain between 10⁻³ and 10⁷, computerized
/// scientific notation outside.
fn layout(negative: bool, infinite: bool, shortest: &str, two: &str) -> String {
    let sign = if negative { "-" } else { "" };
    if infinite {
        return format!("{sign}Infinity");
    }
    let (mut digits, mut exponent) = split_exp(shortest);
    if digits == "0" {
        return format!("{sign}0.0");
    }
    if digits.len() == 1 {
        (digits, exponent) = split_exp(two);
    }
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let mut text = String::from(sign);
    if (-3..7).contains(&exponent) {
        let integer_digits = exponent + 1;
        if integer_digits <= 0 {
            text.push_str("0.");
            for _ in 0..-integer_digits {
                text.push('0');
            }
            text.push_str(digits);
        } else {
            let integer_digits = usize::try_from(integer_digits).unwrap_or(0);
            if digits.len() <= integer_digits {
                text.push_str(digits);
                for _ in digits.len()..integer_digits {
                    text.push('0');
                }
                text.push_str(".0");
            } else {
                text.push_str(&digits[..integer_digits]);
                text.push('.');
                text.push_str(&digits[integer_digits..]);
            }
        }
    } else {
        text.push_str(&digits[..1]);
        text.push('.');
        text.push_str(if digits.len() > 1 { &digits[1..] } else { "0" });
        text.push('E');
        text.push_str(&exponent.to_string());
    }
    text
}

/// Rust's `{:e}` form `d.ddde±x` as the digits and the exponent.
fn split_exp(text: &str) -> (String, i32) {
    let (mantissa, exponent) = text.split_once('e').unwrap_or((text, "0"));
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    (digits, exponent.parse().unwrap_or(0))
}

/// The zero of each run of decimal digits (`Character.getType` is
/// `DECIMAL_DIGIT_NUMBER`) in the Basic Multilingual Plane, Unicode 15.0 as
/// JDK 21 has it: what `Character.digit(char, 10)` accepts.
const DIGIT_ZEROS: [u16; 37] = [
    0x0030, 0x0660, 0x06F0, 0x07C0, 0x0966, 0x09E6, 0x0A66, 0x0AE6, 0x0B66, 0x0BE6, 0x0C66, 0x0CE6,
    0x0D66, 0x0DE6, 0x0E50, 0x0ED0, 0x0F20, 0x1040, 0x1090, 0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80,
    0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50, 0xABF0,
    0xFF10,
];

/// `Character.digit(unit, 10)`.
fn digit(unit: u16) -> Option<i32> {
    DIGIT_ZEROS
        .iter()
        .find(|&&zero| (zero..zero + 10).contains(&unit))
        .map(|&zero| i32::from(unit - zero))
}

/// `Integer.parseInt(text)`; `None` where Java throws
/// `NumberFormatException`.
pub(crate) fn parse_int(text: &[u16]) -> Option<i32> {
    let (&first, _) = text.split_first()?;
    let mut index = 0;
    let mut negative = false;
    let mut limit = -i32::MAX;
    if first < u16::from(b'0') {
        if first == u16::from(b'-') {
            negative = true;
            limit = i32::MIN;
        } else if first != u16::from(b'+') {
            return None;
        }
        if text.len() == 1 {
            return None;
        }
        index = 1;
    }
    let multiply_min = limit / 10;
    let mut result: i32 = 0;
    for &unit in &text[index..] {
        let digit = digit(unit)?;
        if result < multiply_min {
            return None;
        }
        result *= 10;
        if result < limit + digit {
            return None;
        }
        result -= digit;
    }
    Some(if negative { result } else { -result })
}

/// `String.trim`: drops leading and trailing units up to U+0020.
pub(crate) fn trim(text: &[u16]) -> &[u16] {
    let start = text
        .iter()
        .position(|&unit| unit > 0x20)
        .unwrap_or(text.len());
    let end = text
        .iter()
        .rposition(|&unit| unit > 0x20)
        .map_or(start, |end| end + 1);
    &text[start..end]
}

/// `String.indexOf(String)` for a one-unit needle.
pub(crate) fn index_of(text: &[u16], unit: u8) -> Option<usize> {
    text.iter().position(|&found| found == u16::from(unit))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn doubles_print_as_java_prints_them() {
        let cases: [(f64, &str); 14] = [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (0.002, "0.002"),
            (1e-5, "1.0E-5"),
            (1e7, "1.0E7"),
            (9_999_999.0, "9999999.0"),
            (123.456, "123.456"),
            (f64::MIN_POSITIVE * f64::EPSILON, "4.9E-324"),
            (1e23, "1.0E23"),
            (2e23, "2.0E23"),
            (29.97, "29.97"),
            (f64::INFINITY, "Infinity"),
            (100.0, "100.0"),
        ];
        for (value, java) in cases {
            assert_eq!(double_to_string(value), java, "{value:e}");
        }
        assert_eq!(float_to_string(1.0e-5), "1.0E-5");
        assert_eq!(float_to_string(44_100.0), "44100.0");
        assert_eq!(float_to_string(0.0), "0.0");
    }

    /// `Float.toString(Float.intBitsToFloat(n))` for n = 1 to 80, as the
    /// pinned image's JDK 21.0.10 prints them.
    const IMAGE_TINY_FLOATS: [&str; 80] = [
        "1.4E-45", "2.8E-45", "4.2E-45", "5.6E-45", "7.0E-45", "8.4E-45", "9.8E-45", "1.1E-44",
        "1.3E-44", "1.4E-44", "1.5E-44", "1.7E-44", "1.8E-44", "2.0E-44", "2.1E-44", "2.2E-44",
        "2.4E-44", "2.5E-44", "2.7E-44", "2.8E-44", "2.9E-44", "3.1E-44", "3.2E-44", "3.4E-44",
        "3.5E-44", "3.6E-44", "3.8E-44", "3.9E-44", "4.1E-44", "4.2E-44", "4.3E-44", "4.5E-44",
        "4.6E-44", "4.8E-44", "4.9E-44", "5.0E-44", "5.2E-44", "5.3E-44", "5.5E-44", "5.6E-44",
        "5.7E-44", "5.9E-44", "6.0E-44", "6.2E-44", "6.3E-44", "6.4E-44", "6.6E-44", "6.7E-44",
        "6.9E-44", "7.0E-44", "7.1E-44", "7.3E-44", "7.4E-44", "7.6E-44", "7.7E-44", "7.8E-44",
        "8.0E-44", "8.1E-44", "8.3E-44", "8.4E-44", "8.5E-44", "8.7E-44", "8.8E-44", "9.0E-44",
        "9.1E-44", "9.2E-44", "9.4E-44", "9.5E-44", "9.7E-44", "9.8E-44", "9.9E-44", "1.01E-43",
        "1.02E-43", "1.04E-43", "1.05E-43", "1.06E-43", "1.08E-43", "1.1E-43", "1.11E-43",
        "1.12E-43",
    ];

    /// `Double.toString(Double.longBitsToDouble(n))` for n = 1 to 30, as
    /// the pinned image's JDK 21.0.10 prints them.
    const IMAGE_TINY_DOUBLES: [&str; 30] = [
        "4.9E-324",
        "9.9E-324",
        "1.5E-323",
        "2.0E-323",
        "2.5E-323",
        "3.0E-323",
        "3.5E-323",
        "4.0E-323",
        "4.4E-323",
        "4.9E-323",
        "5.4E-323",
        "5.9E-323",
        "6.4E-323",
        "6.9E-323",
        "7.4E-323",
        "7.9E-323",
        "8.4E-323",
        "8.9E-323",
        "9.4E-323",
        "9.9E-323",
        "1.04E-322",
        "1.1E-322",
        "1.14E-322",
        "1.2E-322",
        "1.24E-322",
        "1.3E-322",
        "1.33E-322",
        "1.4E-322",
        "1.43E-322",
        "1.5E-322",
    ];

    #[test]
    fn the_smallest_subnormals_print_as_the_image_prints_them() {
        for (bits, java) in (1_u32..).zip(IMAGE_TINY_FLOATS) {
            let value = f32::from_bits(bits);
            assert_eq!(float_to_string(value), java, "float bits {bits}");
            assert_eq!(
                float_to_string(-value),
                format!("-{java}"),
                "float bits -{bits}"
            );
        }
        for (bits, java) in (1_u64..).zip(IMAGE_TINY_DOUBLES) {
            let value = f64::from_bits(bits);
            assert_eq!(double_to_string(value), java, "double bits {bits}");
            assert_eq!(
                double_to_string(-value),
                format!("-{java}"),
                "double bits -{bits}"
            );
        }
        assert_eq!(float_to_string(f32::MAX), "3.4028235E38");
        assert_eq!(float_to_string(f32::MIN_POSITIVE), "1.1754944E-38");
        assert_eq!(float_to_string(1.0e7), "1.0E7");
        assert_eq!(float_to_string(1.0e-3), "0.001");
    }

    #[test]
    fn parse_int_follows_java() {
        assert_eq!(parse_int(&units("00123")), Some(123));
        assert_eq!(parse_int(&units("+5")), Some(5));
        assert_eq!(parse_int(&units("-2147483648")), Some(i32::MIN));
        assert_eq!(parse_int(&units("2147483648")), None);
        assert_eq!(parse_int(&units("\u{0663}")), Some(3));
        assert_eq!(parse_int(&units("+")), None);
        assert_eq!(parse_int(&units("")), None);
        assert_eq!(parse_int(&units(" 5")), None);
    }

    #[test]
    fn trim_drops_controls_and_spaces() {
        assert_eq!(trim(&units("\u{1} a b\t")), units("a b").as_slice());
        assert!(trim(&units("  ")).is_empty());
    }
}
