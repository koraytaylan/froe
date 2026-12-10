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

pub(crate) use crate::java_number::{double_to_string, float_to_string};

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
