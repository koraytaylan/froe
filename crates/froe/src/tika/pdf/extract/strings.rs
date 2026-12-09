//! Java's and `PDFBox`'s string conversions the Tika layer depends on:
//! `COSString.getString` (`PDFDocEncoding` or a UTF-16 byte order mark),
//! `COSBase.toString`, `String.trim` and `Float.toString`.

use crate::tika::pdf::cos::{Object, PdfError, PdfResult};

/// `PDFDocEncoding.CODE_TO_UNI` for the codes that differ from
/// ISO-8859-1: 0x18–0x1F and 0x7F–0xA0.
const DEVIATIONS: [(u8, char); 41] = [
    (0x18, '\u{02D8}'),
    (0x19, '\u{02C7}'),
    (0x1A, '\u{02C6}'),
    (0x1B, '\u{02D9}'),
    (0x1C, '\u{02DD}'),
    (0x1D, '\u{02DB}'),
    (0x1E, '\u{02DA}'),
    (0x1F, '\u{02DC}'),
    (0x7F, '\u{FFFD}'),
    (0x80, '\u{2022}'),
    (0x81, '\u{2020}'),
    (0x82, '\u{2021}'),
    (0x83, '\u{2026}'),
    (0x84, '\u{2014}'),
    (0x85, '\u{2013}'),
    (0x86, '\u{0192}'),
    (0x87, '\u{2044}'),
    (0x88, '\u{2039}'),
    (0x89, '\u{203A}'),
    (0x8A, '\u{2212}'),
    (0x8B, '\u{2030}'),
    (0x8C, '\u{201E}'),
    (0x8D, '\u{201C}'),
    (0x8E, '\u{201D}'),
    (0x8F, '\u{2018}'),
    (0x90, '\u{2019}'),
    (0x91, '\u{201A}'),
    (0x92, '\u{2122}'),
    (0x93, '\u{FB01}'),
    (0x94, '\u{FB02}'),
    (0x95, '\u{0141}'),
    (0x96, '\u{0152}'),
    (0x97, '\u{0160}'),
    (0x98, '\u{0178}'),
    (0x99, '\u{017D}'),
    (0x9A, '\u{0131}'),
    (0x9B, '\u{0142}'),
    (0x9C, '\u{0153}'),
    (0x9D, '\u{0161}'),
    (0x9E, '\u{017E}'),
    (0x9F, '\u{FFFD}'),
];

/// `PDFDocEncoding.toString` of one byte. 0xA0 is the euro sign; 0xAD,
/// left out of the table, decodes as U+0000.
fn pdf_doc_char(byte: u8) -> char {
    if byte == 0xA0 {
        return '\u{20AC}';
    }
    if byte == 0xAD {
        return '\0';
    }
    DEVIATIONS
        .iter()
        .find(|(code, _)| *code == byte)
        .map_or(char::from(byte), |(_, unicode)| *unicode)
}

/// `COSString.getString`: UTF-16BE or UTF-16LE after a byte order mark,
/// else `PDFDocEncoding`.
pub(super) fn text_string(bytes: &[u8]) -> String {
    match bytes {
        [0xFE, 0xFF, rest @ ..] => utf16(rest, true),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, false),
        _ => bytes.iter().copied().map(pdf_doc_char).collect(),
    }
}

/// `new String(bytes, UTF_16BE / UTF_16LE)` with the JDK decoder's
/// replacements: a high surrogate not followed by a low one is malformed
/// with its follower (one U+FFFD for both), a lone low surrogate is one
/// U+FFFD, and whatever cannot complete at the end is one U+FFFD.
pub(super) fn utf16(bytes: &[u8], big_endian: bool) -> String {
    let unit = |index: usize| {
        let pair = [bytes[index], bytes[index + 1]];
        if big_endian {
            u16::from_be_bytes(pair)
        } else {
            u16::from_le_bytes(pair)
        }
    };
    let mut text = String::with_capacity(bytes.len() / 2);
    let mut index = 0;
    while index < bytes.len() {
        let remaining = bytes.len() - index;
        if remaining < 2 {
            text.push('\u{FFFD}');
            break;
        }
        let first = unit(index);
        match first {
            0xD800..=0xDBFF => {
                if remaining < 4 {
                    text.push('\u{FFFD}');
                    break;
                }
                let second = unit(index + 2);
                if (0xDC00..=0xDFFF).contains(&second) {
                    let code_point = 0x10000
                        + ((u32::from(first) - 0xD800) << 10)
                        + (u32::from(second) - 0xDC00);
                    text.push(char::from_u32(code_point).unwrap_or('\u{FFFD}'));
                } else {
                    text.push('\u{FFFD}');
                }
                index += 4;
            }
            0xDC00..=0xDFFF => {
                text.push('\u{FFFD}');
                index += 2;
            }
            _ => {
                text.push(char::from_u32(u32::from(first)).unwrap_or('\u{FFFD}'));
                index += 2;
            }
        }
    }
    text
}

/// Java's `String.trim`: strips every leading and trailing character at or
/// below U+0020.
pub(super) fn java_trim(text: &str) -> &str {
    text.trim_matches(|character: char| character <= ' ')
}

/// Java's `Float.toString` (JDK 19 and later: the shortest decimal that
/// rounds to the float), plain between 10⁻³ and 10⁷, else computerized
/// scientific notation.
pub(super) fn java_float(value: f32) -> String {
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
    let magnitude = value.abs();
    if (1.0e-3..1.0e7).contains(&magnitude) {
        let plain = format!("{value}");
        return if plain.contains('.') {
            plain
        } else {
            format!("{plain}.0")
        };
    }
    let scientific = format!("{value:e}");
    let (mantissa, exponent) = scientific
        .split_once('e')
        .unwrap_or((scientific.as_str(), "0"));
    let mantissa = if mantissa.contains('.') {
        mantissa.to_owned()
    } else {
        format!("{mantissa}.0")
    };
    format!("{mantissa}E{exponent}")
}

/// `COSBase.toString` for the objects whose text the port can rebuild;
/// `COSFloat` keeps the text it was parsed from, and arrays and
/// dictionaries print their contents, so those answer Unsupported.
pub(super) fn cos_to_string(object: &Object) -> PdfResult<String> {
    Ok(match object {
        Object::Null => "COSNull{}".to_owned(),
        Object::Boolean(value) => value.to_string(),
        Object::Integer(value) => format!("COSInt{{{value}}}"),
        Object::Name(name) => format!("COSName{{{name}}}"),
        Object::String(bytes) => format!("COSString{{{}}}", text_string(bytes)),
        Object::Reference(key) => format!("COSObject{{{}, {}}}", key.number, key.generation),
        Object::Real(_) => {
            return Err(PdfError::Unsupported(
                "COSFloat.toString (the parsed text of a real)".to_owned(),
            ));
        }
        Object::Array(_) | Object::Dictionary(_) | Object::Stream(_) => {
            return Err(PdfError::Unsupported(
                "COSArray or COSDictionary toString".to_owned(),
            ));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_replaces_as_the_jdk_does() {
        // Vectors from the image's JDK 21 (`new String(bytes, "UTF-16BE")`).
        assert_eq!(utf16(&[0xD8, 0, 0, 0x41, 0, 0x42], true), "\u{FFFD}B");
        assert_eq!(utf16(&[0xD8, 0, 0x41], true), "\u{FFFD}");
        assert_eq!(utf16(&[0, 0x41, 0xD8, 0], true), "A\u{FFFD}");
        assert_eq!(utf16(&[0xDC, 0, 0, 0x41], true), "\u{FFFD}A");
        assert_eq!(utf16(&[0, 0x41, 0x42], true), "A\u{FFFD}");
        assert_eq!(utf16(&[0xD8, 0x3D, 0xDE, 0], true), "\u{1F600}");
        assert_eq!(
            utf16(&[0xD8, 0, 0xD8, 0x3D, 0xDE, 0], true),
            "\u{FFFD}\u{FFFD}"
        );
        assert_eq!(utf16(&[0, 0xD8, 0x41, 0], false), "\u{FFFD}");
    }

    #[test]
    fn float_to_string_matches_java() {
        // Vectors from the image's JDK 21 (`Float.toString`).
        let cases = [
            (1.4_f32, "1.4"),
            (1.0, "1.0"),
            (1.0e7, "1.0E7"),
            (0.001, "0.001"),
            (9.999_999e-4, "9.999999E-4"),
            (-1.0, "-1.0"),
            (1.234_567_9e8, "1.2345679E8"),
            (17.0, "17.0"),
        ];
        for (value, expected) in cases {
            assert_eq!(java_float(value), expected);
        }
    }

    #[test]
    fn text_strings_decode_pdf_doc_encoding() {
        assert_eq!(
            text_string(b"a\x80\xA0\xAD\x18"),
            "a\u{2022}\u{20AC}\0\u{02D8}"
        );
        assert_eq!(text_string(&[0xFE, 0xFF, 0, 0x41]), "A");
        assert_eq!(text_string(&[0xFF, 0xFE, 0x41, 0]), "A");
    }
}
