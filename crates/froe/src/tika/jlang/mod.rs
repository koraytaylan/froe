//! The few `java.lang` and `java.util` behaviours the media parsers' output
//! depends on, as the image's JDK 21.0.10 has them: `String.trim`,
//! `String.indexOf`, `String.hashCode`, and `Date.toString` in the image's
//! default time zone (`Etc/UTC`). `HashMap` iteration order comes from
//! [`crate::java_hash`].
//!
//! `Float.toString`, `Double.toString` and `Integer.parseInt` are not
//! implemented here: they come from the crate's one implementation,
//! [`crate::java_number`], for the parsers that reach them through this
//! module. The tests below pin them to vectors probed in the image.
//! `Date.toString` is [`crate::tika::javatime::date_to_string`].

pub(crate) use crate::java_number::{double_to_string, float_to_string};
pub(crate) use crate::tika::javatime::date_to_string;

/// `Integer.parseInt(text)` (radix 10) over UTF-16 units: `None` for its
/// `NumberFormatException`. The crate's one implementation is
/// [`crate::java_number::parse_int`].
pub(crate) fn parse_int(text: &[u16]) -> Option<i32> {
    crate::java_number::parse_int(text, 10).ok()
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
