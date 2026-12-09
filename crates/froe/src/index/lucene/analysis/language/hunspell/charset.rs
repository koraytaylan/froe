//! The charsets a Hunspell affix file's `SET` line can name, as the
//! image's JVM resolves and decodes them.
//!
//! `data/charsets.tsv` is `Charset.availableCharsets()` of the image's
//! Temurin 21.0.10 — each charset's canonical name and aliases — dumped by
//! `tests/fixtures/lucene-language/hunspell/CharsetTables.java`.
//! `Charset.forName` matches a name or an alias ignoring ASCII case.
//!
//! Decoding follows `new InputStreamReader(stream, charset.newDecoder())`
//! read to the end, which *reports* malformed and unmappable input: the
//! whole stream decodes, or the read fails.
//!
//! * UTF-8: Rust's validation, which rejects what Java's decoder rejects.
//! * UTF-16 and UTF-32 in all their variants: [`super::utf`], ported from
//!   the decoders' bytecode.
//! * Every other charset — the 108 single-byte ones, the
//!   stateless multi-byte ones and the stateful ones (the ISO-2022 family,
//!   the EBCDIC shift-out/shift-in code pages, ISCII): [`super::tries`],
//!   dumped from the decoders state by state.
//! * `x-JISAutoDetect`: [`super::jis`], which chooses among three of the
//!   tries as the decoder does, over the bytes `StreamDecoder` holds when
//!   it chooses.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use super::jis;
use super::tries::{self, Trie};
use super::utf::{self, Order};

/// How a known charset decodes.
#[derive(Debug)]
enum Decoding {
    Utf8,
    Utf16 {
        expected: Order,
        default: Order,
    },
    Utf32(Order),
    Trie,
    /// `x-JISAutoDetect`.
    Detecting,
}

/// One charset of the table.
#[derive(Debug)]
pub(super) struct Charset {
    name: String,
    decoding: Decoding,
    trie: OnceLock<Option<Arc<Trie>>>,
}

/// Why a charset could not be used.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CharsetError {
    /// `Charset.forName` throws: no charset has this name or alias.
    Unknown,
}

/// `Charset.forName(name)`.
pub(super) fn for_name(name: &str) -> Result<&'static Charset, CharsetError> {
    let table = table();
    table
        .1
        .get(&name.to_ascii_lowercase())
        .map(|&index| &table.0[index])
        .ok_or(CharsetError::Unknown)
}

impl Charset {
    /// Decodes a whole stream as an `InputStreamReader` over
    /// `newDecoder()` reads it: `None` where Java's reader throws a
    /// `CharacterCodingException`.
    pub(super) fn decode(&self, bytes: &[u8]) -> Option<Vec<u16>> {
        match self.decoding {
            Decoding::Utf8 => std::str::from_utf8(bytes)
                .ok()
                .map(|text| text.encode_utf16().collect()),
            Decoding::Utf16 { expected, default } => utf::decode_utf16(bytes, expected, default),
            Decoding::Utf32(expected) => utf::decode_utf32(bytes, expected),
            Decoding::Trie => self
                .trie
                .get_or_init(|| tries::for_charset(&self.name))
                .as_ref()?
                .decode(bytes),
            Decoding::Detecting => jis::decode(bytes),
        }
    }
}

/// How the charset of this canonical name decodes.
fn decoding(name: &str) -> Decoding {
    use Order::{Big, Little, None};
    match name {
        "UTF-8" => Decoding::Utf8,
        "UTF-16" => Decoding::Utf16 {
            expected: None,
            default: Big,
        },
        "UTF-16BE" => Decoding::Utf16 {
            expected: Big,
            default: Big,
        },
        "UTF-16LE" => Decoding::Utf16 {
            expected: Little,
            default: Big,
        },
        "x-UTF-16LE-BOM" => Decoding::Utf16 {
            expected: None,
            default: Little,
        },
        "UTF-32" => Decoding::Utf32(None),
        "UTF-32BE" | "X-UTF-32BE-BOM" => Decoding::Utf32(Big),
        "UTF-32LE" | "X-UTF-32LE-BOM" => Decoding::Utf32(Little),
        "x-JISAutoDetect" => Decoding::Detecting,
        _ => Decoding::Trie,
    }
}

/// The charsets, and an index from every lower-cased name and alias.
type Table = (Vec<Charset>, HashMap<String, usize>);

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut charsets = Vec::new();
        let mut index = HashMap::new();
        for line in include_str!("data/charsets.tsv").lines() {
            let (name, aliases) = line.split_once('\t').unwrap_or((line, ""));
            let position = charsets.len();
            index.insert(name.to_ascii_lowercase(), position);
            for alias in aliases.split(',').filter(|alias| !alias.is_empty()) {
                index.insert(alias.to_ascii_lowercase(), position);
            }
            charsets.push(Charset {
                name: name.to_owned(),
                decoding: decoding(name),
                trie: OnceLock::new(),
            });
        }
        (charsets, index)
    })
}

#[cfg(test)]
mod tests {
    use super::{CharsetError, for_name};

    #[test]
    fn resolves_aliases_ignoring_ascii_case() {
        let latin = for_name("iso8859-1").expect("an alias of ISO-8859-1");
        assert_eq!(latin.decode(&[0x41, 0xe9]), Some(vec![0x41, 0xe9]));
        assert!(for_name("UTF8").is_ok());
        assert!(for_name("utf-16le").is_ok());
    }

    #[test]
    fn reports_what_the_decoder_reports() {
        let windows = for_name("windows-1252").expect("windows-1252");
        assert_eq!(windows.decode(&[0x81]), None);
        assert_eq!(for_name("UTF-8").expect("utf-8").decode(&[0xff]), None);
        let big5 = for_name("Big5").expect("Big5");
        assert_eq!(big5.decode(&[0xa4, 0x40]), Some(vec![0x4e00]));
        assert_eq!(big5.decode(&[0xa4]), None);
        let gb = for_name("GB18030").expect("GB18030");
        assert_eq!(
            gb.decode(&[0x90, 0x30, 0x81, 0x30]),
            Some(vec![0xd800, 0xdc00])
        );
        let cesu = for_name("CESU-8").expect("CESU-8");
        assert_eq!(cesu.decode(&[0xc3, 0xa9]), Some(vec![0xe9]));
    }

    fn hex_bytes(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
            .collect()
    }

    /// The image's decoders over seeded random streams
    /// (`fixtures/lucene-language/hunspell/charset-vectors.tsv`, from
    /// `CharsetVectors.java`); `FROE_CHARSET_VECTORS` names another file
    /// of the same format, such as a larger local run.
    #[test]
    fn decodes_as_the_image_jvm_does() {
        let path = std::env::var("FROE_CHARSET_VECTORS")
            .unwrap_or_else(|_| "hunspell/charset-vectors.tsv".into());
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| {
            crate::index::lucene::analysis::language::fixtures::fixture_text(&path)
        });
        let mut differing = Vec::new();
        let mut count = 0;
        for line in text.lines() {
            let mut fields = line.split('\t');
            let (Some(name), Some(bytes), Some(expected)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            count += 1;
            let charset = for_name(name).expect("a decodable charset");
            let decoded = charset.decode(&hex_bytes(bytes)).map(|units| {
                units.iter().fold(String::new(), |mut text, unit| {
                    use std::fmt::Write as _;
                    write!(text, "{unit:04x}").expect("writing to a string");
                    text
                })
            });
            if decoded.as_deref() != Some(expected).filter(|&value| value != "-") {
                differing.push(format!("{name} {bytes}: java {expected}, froe {decoded:?}"));
            }
        }
        assert!(count > 0, "no vectors in {path}");
        assert!(
            differing.is_empty(),
            "{} of {count} differ; first: {:?}",
            differing.len(),
            &differing[..differing.len().min(5)]
        );
    }

    #[test]
    fn every_charset_but_the_detecting_one_has_a_trie() {
        for charset in &super::table().0 {
            if matches!(charset.decoding, super::Decoding::Trie) {
                assert!(super::tries::has_charset(&charset.name), "{}", charset.name);
            }
        }
    }

    #[test]
    fn refuses_unknown_names() {
        assert_eq!(for_name("klingon").err(), Some(CharsetError::Unknown));
        assert!(for_name("x-JISAutoDetect").is_ok());
    }
}
