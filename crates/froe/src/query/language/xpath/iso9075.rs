//! `org.apache.jackrabbit.util.ISO9075` of `jackrabbit-jcr-commons` 2.22.3
//! (the jar in the image; Apache-2.0): the `_xHHHH_` escaping of XML names
//! (QL §15).
//!
//! Both functions work on UTF-16 units, as Java's `String` does: `decode`
//! can produce an unpaired surrogate (`_xD800_`), and `encode` escapes each
//! unit of a supplementary character separately, because neither unit is an
//! XML name character.
//!
//! The name-character classes are `XMLChar.isNameStart` / `XMLChar.isName`.
//! Jackrabbit's `org.apache.jackrabbit.util.XMLChar` is a copy of Xerces'
//! `XMLChar`; froe reads the XML 1.0 table the image's JDK carries
//! (`index/lucene/analysis/custom/data/jdk/xml-chars.txt`, Xerces'
//! `XMLChar.CHARS` as JDK 21 holds it), on the premise that the two copies
//! of the table agree.

use std::sync::OnceLock;

/// `XMLChar.MASK_NAME_START`.
const MASK_NAME_START: u8 = 0x04;
/// `XMLChar.MASK_NAME`.
const MASK_NAME: u8 = 0x08;

/// Xerces' `XMLChar.CHARS` (XML 1.0) and `XML11Char.XML11CHARS` as runs.
const XML_CHARS: &str =
    include_str!("../../../index/lucene/analysis/custom/data/jdk/xml-chars.txt");

/// `XMLChar.CHARS`, one byte of flags per BMP unit.
fn chars() -> &'static [u8] {
    static CHARS: OnceLock<Vec<u8>> = OnceLock::new();
    CHARS.get_or_init(|| {
        let runs: Vec<(usize, u8)> = XML_CHARS
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let (Some("xml10"), Some(start), Some(value)) =
                    (fields.next(), fields.next(), fields.next())
                else {
                    return None;
                };
                Some((
                    usize::from_str_radix(start, 16).ok()?,
                    u8::from_str_radix(value, 16).ok()?,
                ))
            })
            .collect();
        let mut table = vec![0_u8; 0x1_0000];
        for (index, &(start, value)) in runs.iter().enumerate() {
            let end = runs.get(index + 1).map_or(0x1_0000, |&(next, _)| next);
            table[start..end].fill(value);
        }
        table
    })
}

/// `XMLChar.isNameStart(c)`.
fn is_name_start(unit: u16) -> bool {
    chars()[usize::from(unit)] & MASK_NAME_START != 0
}

/// `XMLChar.isName(c)`.
fn is_name(unit: u16) -> bool {
    chars()[usize::from(unit)] & MASK_NAME != 0
}

/// `XMLChar.isValidName(name)`: non-empty, a name start, then name
/// characters, unit by unit.
fn is_valid_name(name: &[u16]) -> bool {
    match name.split_first() {
        None => false,
        Some((&first, rest)) => is_name_start(first) && rest.iter().all(|&unit| is_name(unit)),
    }
}

/// Whether `units` holds `_x` anywhere (`name.indexOf("_x") >= 0`).
fn contains_escape_marker(units: &[u16]) -> bool {
    units
        .windows(2)
        .any(|pair| pair[0] == u16::from(b'_') && pair[1] == u16::from(b'x'))
}

/// An ASCII hex digit: `HEX_DIGITS = "0123456789abcdefABCDEF"` in
/// `encode`, `\p{XDigit}` in `decode`'s pattern (ASCII-only in Java).
fn is_hex_digit(unit: u16) -> bool {
    u8::try_from(unit).is_ok_and(|byte| byte.is_ascii_hexdigit())
}

/// `ISO9075.needsEscaping(name, location)`: a `_` that starts `_x` and four
/// hex digits (the closing `_` is not required).
fn needs_escaping(name: &[u16], location: usize) -> bool {
    name[location] == u16::from(b'_')
        && name.len() >= location + 6
        && name[location + 1] == u16::from(b'x')
        && name[location + 2..location + 6]
            .iter()
            .all(|&unit| is_hex_digit(unit))
}

/// `ISO9075.encode(char, StringBuffer)`: `_x`, the unit as at least four
/// lower-case hex digits (`Integer.toHexString`), `_`.
fn encode_unit(unit: u16, encoded: &mut Vec<u16>) {
    encoded.extend(format!("_x{unit:04x}_").encode_utf16());
}

/// `ISO9075.encode(name)`.
pub(crate) fn encode(name: &[u16]) -> Vec<u16> {
    if name.is_empty() || (is_valid_name(name) && !contains_escape_marker(name)) {
        return name.to_vec();
    }
    let mut encoded = Vec::with_capacity(name.len() + 8);
    for (index, &unit) in name.iter().enumerate() {
        let class_ok = if index == 0 {
            is_name_start(unit)
        } else {
            is_name(unit)
        };
        if !class_ok {
            encode_unit(unit, &mut encoded);
        } else if needs_escaping(name, index) {
            encode_unit(u16::from(b'_'), &mut encoded);
        } else {
            encoded.push(unit);
        }
    }
    encoded
}

/// `ISO9075.decode(name)`: every `_xHHHH_` (left to right, without
/// overlap, as `Matcher.find` visits them) becomes the unit `HHHH`.
pub(crate) fn decode(name: &[u16]) -> Vec<u16> {
    if !contains_escape_marker(name) {
        return name.to_vec();
    }
    let mut decoded = Vec::with_capacity(name.len());
    let mut index = 0;
    while index < name.len() {
        let rest = &name[index..];
        if rest.len() >= 7
            && rest[0] == u16::from(b'_')
            && rest[1] == u16::from(b'x')
            && rest[2..6].iter().all(|&unit| is_hex_digit(unit))
            && rest[6] == u16::from(b'_')
        {
            let hex = String::from_utf16_lossy(&rest[2..6]);
            // Four ASCII hex digits always fit a `char` (a UTF-16 unit).
            if let Ok(unit) = u16::from_str_radix(&hex, 16) {
                decoded.push(unit);
                index += 7;
                continue;
            }
        }
        decoded.push(name[index]);
        index += 1;
    }
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    fn enc(text: &str) -> String {
        String::from_utf16(&encode(&units(text))).unwrap()
    }

    fn dec(text: &str) -> String {
        String::from_utf16(&decode(&units(text))).unwrap()
    }

    #[test]
    fn valid_names_without_markers_are_unchanged() {
        assert_eq!(enc(""), "");
        assert_eq!(enc("jcr:content"), "jcr:content");
        assert_eq!(enc("a-b.c_d"), "a-b.c_d");
    }

    #[test]
    fn invalid_characters_are_escaped_in_lower_case_hex() {
        assert_eq!(enc("my name"), "my_x0020_name");
        assert_eq!(enc("1abc"), "_x0031_abc");
        assert_eq!(enc("a/b"), "a_x002f_b");
        assert_eq!(enc("-a"), "_x002d_a");
        // Each surrogate of a supplementary character is escaped.
        assert_eq!(enc("a\u{1F600}"), "a_xd83d__xde00_");
    }

    #[test]
    fn an_escape_lookalike_has_its_underscore_escaped() {
        assert_eq!(enc("_x0020_"), "_x005f_x0020_");
        // No closing underscore is needed for the escape.
        assert_eq!(enc("_x12ab"), "_x005f_x12ab");
        // Too short, or not hex: left as is.
        assert_eq!(enc("_x12a"), "_x12a");
        assert_eq!(enc("_x12g4 "), "_x12g4_x0020_");
    }

    #[test]
    fn decode_replaces_every_escape() {
        assert_eq!(dec("plain"), "plain");
        assert_eq!(dec("my_x0020_name"), "my name");
        assert_eq!(dec("_x0031_abc"), "1abc");
        assert_eq!(dec("_x005f_x0020_"), "_x0020_");
        assert_eq!(dec("a_X0020_b_x002G_"), "a_X0020_b_x002G_");
        assert_eq!(dec("_x0024__x005C_"), "$\\");
        assert_eq!(dec("_x0020"), "_x0020");
    }

    #[test]
    fn decode_can_leave_an_unpaired_surrogate() {
        assert_eq!(decode(&units("_xD800_")), vec![0xD800]);
    }

    #[test]
    fn encode_and_decode_round_trip() {
        for name in ["a b", "_x0020_", "1", "x:y z", "\u{e9}t\u{e9}"] {
            assert_eq!(dec(&enc(name)), name);
        }
    }

    #[test]
    fn an_escaped_surrogate_reaches_the_sql2_text() {
        let converted = super::super::convert(
            "//*[@_xD800_]",
            &crate::query::model::settings::Settings::IMAGE,
        )
        .unwrap();
        assert!(
            converted
                .windows(3)
                .any(|w| w == [u16::from(b'['), 0xD800, u16::from(b']')])
        );
    }
}
