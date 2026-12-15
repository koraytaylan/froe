//! Java's and `PDFBox`'s string conversions the Tika layer depends on:
//! `COSString.getString` (`PDFDocEncoding` or a UTF-16 byte order mark),
//! `COSBase.toString`, `String.trim` and `Float.toString`.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::rc::Rc;

use crate::tika::Undecidable;
use crate::tika::pdf::cos::{Object, ObjectKey, Objects, PdfError, PdfResult};

/// Maximum recursion depth for `dictionary_string`.
const MAX_DICT_STRING_DEPTH: usize = 256;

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

/// `new String(bytes, UTF_16BE / UTF_16LE)`: the JDK's `UnicodeDecoder`
/// over the whole array with `REPLACE` (`crate::java_charset`). Every
/// unpaired surrogate is replaced, so the text holds exactly its units.
pub(super) fn utf16(bytes: &[u8], big_endian: bool) -> String {
    let name = if big_endian { "UTF-16BE" } else { "UTF-16LE" };
    let units = crate::java_charset::Charset::for_name(name)
        .expect("the image's JDK has UTF-16BE and UTF-16LE")
        .decode_complete(bytes);
    String::from_utf16_lossy(&units)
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
    crate::tika::pdf::cos::java_float_string(value)
}

/// `COSBase.toString` of `object` as it is held (a reference unresolved).
/// `COSArray` prints its list's elements' own `toString`; `COSDictionary`
/// (and `COSStream`, which inherits it) prints through
/// `getDictionaryString`.
pub(super) fn cos_to_string(objects: &Objects, object: &Object) -> PdfResult<String> {
    Ok(match object {
        Object::Null => "COSNull{}".to_owned(),
        Object::Boolean(value) => value.to_string(),
        Object::Integer(value) => format!("COSInt{{{value}}}"),
        Object::Real(real) => format!("COSFloat{{{}}}", real.text),
        Object::Name(name) => format!("COSName{{{name}}}"),
        Object::String(bytes) => format!("COSString{{{}}}", text_string(bytes)),
        Object::Reference(key) => {
            let key = key.java_key();
            format!("COSObject{{{}, {}}}", key.number, key.generation)
        }
        Object::Array(elements) => {
            let mut parts = Vec::with_capacity(elements.len());
            for element in elements.iter() {
                parts.push(cos_to_string(objects, element)?);
            }
            format!("COSArray{{[{}]}}", parts.join(", "))
        }
        Object::Dictionary(_) | Object::Stream(_) => {
            dictionary_string(objects, Some(object), &mut HashSet::new(), 0)?
        }
    })
}

/// A container `getDictionaryString` has entered, by Java identity.
#[derive(PartialEq, Eq, Hash)]
enum Seen {
    /// A `COSObject`: one per key in the document's pool.
    Reference(ObjectKey),
    /// A dictionary, stream or array.
    Container(usize),
}

/// `COSDictionary.getDictionaryString(base, objs)`. A container met again
/// prints its identity hash code, which depends on what the JVM did
/// before.
fn dictionary_string(
    objects: &Objects,
    base: Option<&Object>,
    seen: &mut HashSet<Seen>,
    depth: usize,
) -> PdfResult<String> {
    if depth >= MAX_DICT_STRING_DEPTH {
        return Err(PdfError::Undecidable(
            Undecidable::StackDepth,
            "COSDictionary.toString nested deeper than limit".to_owned(),
        ));
    }
    let Some(base) = base else {
        return Ok("null".to_owned());
    };
    let identity = match base {
        Object::Reference(key) => Some(Seen::Reference(*key)),
        Object::Dictionary(dictionary) => Some(Seen::Container(Rc::as_ptr(dictionary) as usize)),
        Object::Stream(stream) => Some(Seen::Container(Rc::as_ptr(stream) as usize)),
        Object::Array(array) => Some(Seen::Container(Rc::as_ptr(array).cast::<u8>() as usize)),
        _ => None,
    };
    let Some(identity) = identity else {
        return cos_to_string(objects, base);
    };
    if !seen.insert(identity) {
        return Err(PdfError::Undecidable(
            Undecidable::JvmHistory,
            "COSDictionary.toString of an object met twice (its identity hash code)".to_owned(),
        ));
    }
    Ok(match base {
        Object::Reference(key) => {
            // A bare `R` the parser never set holds `null`.
            let target = if key.is_bare() && !objects.table.contains_key(key) {
                None
            } else {
                Some(objects.resolve(base)?)
            };
            format!(
                "COSObject{{{}}}",
                dictionary_string(objects, target.as_ref(), seen, depth + 1)?
            )
        }
        Object::Array(elements) => {
            let mut text = "COSArray{".to_owned();
            for element in elements.iter() {
                text.push_str(&dictionary_string(objects, Some(element), seen, depth + 1)?);
                text.push(';');
            }
            text.push('}');
            text
        }
        _ => {
            let dictionary = base.as_dictionary().expect("a dictionary or stream");
            let mut text = "COSDictionary{".to_owned();
            for (key, value) in dictionary.entries() {
                let _ = write!(text, "COSName{{{key}}}:");
                text.push_str(&dictionary_string(objects, Some(value), seen, depth + 1)?);
                text.push(';');
            }
            text.push('}');
            if let Object::Stream(stream) = base {
                // `Arrays.hashCode` of the raw (still filtered) bytes.
                let hash = stream.data.iter().fold(1_i32, |hash, &byte| {
                    hash.wrapping_mul(31).wrapping_add(i32::from(byte as i8))
                });
                let _ = write!(text, "COSStream{{{hash}}}");
            }
            text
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
    fn the_smallest_subnormals_keep_two_digits() {
        // `Float.toString(Float.intBitsToFloat(bits))` in the pinned image's
        // JDK 21.0.10: where the shortest decimal has one digit, Java prints
        // the closest two-digit one instead.
        let cases = [
            (1, "1.4E-45"),
            (5, "7.0E-45"),
            (21, "2.9E-44"),
            (29, "4.1E-44"),
            (71, "9.9E-44"),
            (72, "1.01E-43"),
        ];
        for (bits, expected) in cases {
            assert_eq!(java_float(f32::from_bits(bits)), expected, "bits {bits}");
            assert_eq!(
                java_float(-f32::from_bits(bits)),
                format!("-{expected}"),
                "bits -{bits}"
            );
        }
        assert_eq!(java_float(f32::MAX), "3.4028235E38");
        assert_eq!(java_float(f32::MIN_POSITIVE), "1.1754944E-38");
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

    #[test]
    fn deep_dictionary_string_hits_stack_depth() {
        use crate::tika::pdf::cos::Dictionary;

        let objects = Objects::default();
        let mut current = Object::Dictionary(Rc::new(Dictionary::new()));
        for _ in 0..270 {
            let mut outer = Dictionary::new();
            outer.set("Child", current);
            current = Object::Dictionary(Rc::new(outer));
        }
        let err = cos_to_string(&objects, &current).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::StackDepth, _)),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn dictionary_string_handles_many_distinct_containers() {
        use crate::tika::pdf::cos::Dictionary;

        let objects = Objects::default();
        let items: Vec<Object> = (0..50_000)
            .map(|_| Object::Dictionary(Rc::new(Dictionary::new())))
            .collect();
        let mut root = Dictionary::new();
        root.set("Items", Object::Array(Rc::new(items)));
        let rendered = cos_to_string(&objects, &Object::Dictionary(Rc::new(root))).unwrap();
        assert!(rendered.starts_with("COSDictionary{COSName{Items}:COSArray{"));
        assert_eq!(rendered.matches("COSDictionary{}").count(), 50_000);
    }

    #[test]
    fn repeated_container_or_reference_returns_jvm_history_undecidable() {
        use crate::tika::pdf::cos::Dictionary;

        let objects = Objects::default();
        let shared = Object::Dictionary(Rc::new(Dictionary::new()));
        let mut root = Dictionary::new();
        root.set("First", shared.clone());
        root.set("Second", shared);
        let err = cos_to_string(&objects, &Object::Dictionary(Rc::new(root))).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::JvmHistory, _)),
            "unexpected error for repeated container: {err:?}"
        );

        let key = ObjectKey::bare();
        let mut ref_root = Dictionary::new();
        ref_root.set("First", Object::Reference(key));
        ref_root.set("Second", Object::Reference(key));
        let err = cos_to_string(&objects, &Object::Dictionary(Rc::new(ref_root))).unwrap_err();
        assert!(
            matches!(err, PdfError::Undecidable(Undecidable::JvmHistory, _)),
            "unexpected error for repeated reference: {err:?}"
        );
    }
}
