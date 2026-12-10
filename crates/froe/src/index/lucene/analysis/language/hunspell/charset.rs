//! The charsets a Hunspell affix file's `SET` line can name, as the
//! image's JVM resolves and decodes them: `crate::java_charset`, froe's
//! port of every charset of the image's Temurin 21.0.10.
//!
//! `Charset.forName` matches a name or an alias ignoring ASCII case.
//! Decoding follows `new InputStreamReader(stream, charset.newDecoder())`
//! read to the end, which *reports* malformed and unmappable input: the
//! whole stream decodes, or the read fails.
//!
//! The reader opens on the first byte after the affix file's `SET` line
//! (read byte by byte before), or on a dictionary's first byte, and every
//! stream Oak opens for a definition's resource reads in full — an inline
//! or block segment value (`SegmentStream.read` copies `min(len, left)`),
//! a data store record (`ByteArrayInputStream`, or a `BufferedInputStream`
//! over a file) — so the `InputStreamReader`'s reads fall at multiples of 8,192
//! bytes from there ([`Availability::Remaining`]). Only `x-JISAutoDetect`
//! answers differently for other cuts: it chooses its decoder from the
//! bytes of the read that brings the first non-ASCII byte.

use crate::index::lucene::analysis::custom::JavaException;
use crate::java_charset::{self, Availability, CoderResult};

/// A charset of the image's JVM.
#[derive(Clone, Copy, Debug)]
pub(super) struct Charset(java_charset::Charset);

/// Why a charset could not be used.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum CharsetError {
    /// `Charset.forName` throws: no charset has this name or alias.
    Unknown,
}

/// `Charset.forName(name)`.
pub(super) fn for_name(name: &str) -> Result<Charset, CharsetError> {
    java_charset::Charset::for_name(name)
        .map(Charset)
        .ok_or(CharsetError::Unknown)
}

/// What `Charset.forName` throws for a name no charset answers to:
/// the name is checked only then (the `Charset` Javadoc's legal names),
/// refusing an empty name or one with a
/// character outside `[A-Za-z0-9]` (`-+:_.` allowed past the first) as
/// `IllegalCharsetNameException`; a legal name is
/// `UnsupportedCharsetException`. Both carry the name as their message.
pub(super) fn unknown_charset(name: &str) -> JavaException {
    let legal = !name.is_empty()
        && name.chars().enumerate().all(|(at, character)| {
            character.is_ascii_alphanumeric() || (at > 0 && "-+:_.".contains(character))
        });
    let class = if legal {
        "java.nio.charset.UnsupportedCharsetException"
    } else {
        "java.nio.charset.IllegalCharsetNameException"
    };
    JavaException::new(class, name)
}

/// What a reporting reader hands out before it throws.
pub(super) struct Decoded {
    /// Every unit the reads returned before the one that threw.
    pub(super) text: Vec<u16>,
    /// `MalformedInputException` or `UnmappableCharacterException`, which
    /// the read after `text` throws.
    pub(super) failure: Option<JavaException>,
}

impl Charset {
    /// Decodes a whole stream as an `InputStreamReader` over
    /// `newDecoder()` reads it: `None` where Java's reader throws a
    /// `CharacterCodingException`.
    #[cfg(test)]
    pub(super) fn decode(self, bytes: &[u8]) -> Option<Vec<u16>> {
        self.0.decode_reporting(bytes, Availability::Remaining).ok()
    }

    /// Decodes a stream as a `BufferedReader` fills from it — reads of
    /// 8,192 units, a read that meets malformed or unmappable input
    /// throwing and returning none of what it decoded — so that the lines
    /// before the failure are read, and the failure is thrown, exactly
    /// where Java's `readLine` meets them.
    pub(super) fn decode_until_failure(self, bytes: &[u8]) -> Decoded {
        match self
            .0
            .decode_reporting_prefix(bytes, Availability::Remaining)
        {
            (text, None) => Decoded {
                text,
                failure: None,
            },
            (text, Some(result)) => {
                let (class, length) = match result {
                    CoderResult::Unmappable(length) => {
                        ("java.nio.charset.UnmappableCharacterException", length)
                    }
                    CoderResult::Malformed(length) => {
                        ("java.nio.charset.MalformedInputException", length)
                    }
                    CoderResult::Underflow | CoderResult::Overflow => {
                        ("java.nio.charset.MalformedInputException", 0)
                    }
                };
                Decoded {
                    text,
                    failure: Some(JavaException::new(
                        class,
                        format!("Input length = {length}"),
                    )),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{CharsetError, for_name};

    mod jis;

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
    fn refuses_unknown_names() {
        assert_eq!(for_name("klingon").err(), Some(CharsetError::Unknown));
        assert!(for_name("x-JISAutoDetect").is_ok());
    }
}
