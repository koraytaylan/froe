//! A Java `String` that may hold an unpaired surrogate, and how a Java
//! caller prints one.
//!
//! Oak's query engine works on Java strings. Most of them are valid UTF-16
//! and convert to Rust text unchanged, but a few operations leave a lone
//! surrogate: a highlight or substring that splits a pair, an ISO 9075
//! escape such as `_xD800_`, a `LIKE` upper bound one above a high
//! surrogate, a parser error mark between the halves of a pair. froe
//! carries such a string exactly as [`JavaText`] until it is printed.
//!
//! **Printing.** A JCR caller prints a value through Java's UTF-8 encoder
//! (the image's `file.encoding`, `stdout.encoding` and `stderr.encoding`
//! are all UTF-8), which writes each unpaired surrogate as the replacement
//! byte `?` (0x3F) and a pair as its four-byte code point. A streaming
//! encoder (`PrintStream`, `OutputStreamWriter`) holds a trailing high
//! surrogate until the next unit, so a value printed and followed by an
//! ASCII separator prints exactly as `String.getBytes(UTF_8)` encodes it
//! alone. All observed in the pinned image
//! (`tests/fixtures/clean-room/q13-utf8-lone-surrogates/`). That is
//! [`JavaText::printed`], and `froe query` prints every value, column
//! name and exception text with it.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::fmt;

/// A Java `String`: UTF-16 code units, possibly with unpaired surrogates.
///
/// A string with no unpaired surrogate is held as Rust text, so building
/// one from a `String` and reading it back with [`as_str`](Self::as_str)
/// costs nothing; only a string holding a lone surrogate also keeps its
/// units. Equality and hashing are those of the Java string; ordering is
/// `String.compareTo`, by UTF-16 unit.
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct JavaText {
    /// The text, each unpaired surrogate as U+FFFD.
    lossy: String,
    /// The exact units, kept only when an unpaired surrogate makes
    /// `lossy` differ from the Java string.
    units: Option<Box<[u16]>>,
}

impl JavaText {
    /// The empty string.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            lossy: String::new(),
            units: None,
        }
    }

    /// The Java string of `units`.
    #[must_use]
    pub fn from_units(units: &[u16]) -> Self {
        match String::from_utf16(units) {
            Ok(text) => Self {
                lossy: text,
                units: None,
            },
            Err(_) => Self {
                lossy: String::from_utf16_lossy(units),
                units: Some(units.into()),
            },
        }
    }

    /// The Rust text of the string, `None` when it holds an unpaired
    /// surrogate.
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self.units {
            None => Some(&self.lossy),
            Some(_) => None,
        }
    }

    /// The text with each unpaired surrogate as U+FFFD.
    #[must_use]
    pub fn lossy(&self) -> &str {
        &self.lossy
    }

    /// Whether the string holds an unpaired surrogate.
    #[must_use]
    pub fn has_unpaired_surrogate(&self) -> bool {
        self.units.is_some()
    }

    /// The UTF-16 code units.
    #[must_use]
    pub fn units(&self) -> Cow<'_, [u16]> {
        match &self.units {
            Some(units) => Cow::Borrowed(units),
            None => Cow::Owned(self.lossy.encode_utf16().collect()),
        }
    }

    /// `String.length()`: the number of UTF-16 code units.
    #[must_use]
    pub fn len_utf16(&self) -> usize {
        match &self.units {
            Some(units) => units.len(),
            None => self.lossy.encode_utf16().count(),
        }
    }

    /// `String.hashCode()`: `31 * h + unit` over the UTF-16 units.
    #[must_use]
    pub fn hash_code(&self) -> i32 {
        let fold = |hash: i32, unit: u16| hash.wrapping_mul(31).wrapping_add(i32::from(unit));
        match &self.units {
            Some(units) => units.iter().copied().fold(0, fold),
            None => self.lossy.encode_utf16().fold(0, fold),
        }
    }

    /// Whether the string is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.lossy.is_empty()
    }

    /// The text a Java caller prints: the string through Java's UTF-8
    /// encoder, each unpaired surrogate as `?` (module documentation).
    #[must_use]
    pub fn printed(&self) -> Cow<'_, str> {
        match &self.units {
            None => Cow::Borrowed(&self.lossy),
            Some(units) => Cow::Owned(printed_units(units)),
        }
    }

    /// `map` applied to the string as Rust text, where `map` parses only
    /// its syntax characters and passes every other character through
    /// unchanged or drops it, as a name or path parser does. Each unpaired
    /// surrogate stands in `map`'s input as a private-use character the
    /// string does not hold, and is put back in its output, so the result
    /// is the Java one exactly.
    #[must_use]
    pub fn map_opaque(&self, map: impl FnOnce(&str) -> Option<String>) -> Option<Self> {
        let Some(units) = &self.units else {
            return map(&self.lossy).map(Self::from);
        };
        let mut stand_ins: Vec<(u16, char)> = Vec::new();
        let mut next = 0xE000_u32;
        let mut text = String::with_capacity(self.lossy.len());
        for decoded in char::decode_utf16(units.iter().copied()) {
            let surrogate = match decoded {
                Ok(character) => {
                    text.push(character);
                    continue;
                }
                Err(error) => error.unpaired_surrogate(),
            };
            let stand_in = if let Some(&(_, stand_in)) =
                stand_ins.iter().find(|(unit, _)| *unit == surrogate)
            {
                stand_in
            } else {
                // Upward from U+E000: a candidate is never a
                // surrogate, and the string holds fewer characters
                // than there are candidates.
                let stand_in = loop {
                    let candidate = char::from_u32(next)?;
                    next += 1;
                    if !self.lossy.contains(candidate) {
                        break candidate;
                    }
                };
                stand_ins.push((surrogate, stand_in));
                stand_in
            };
            text.push(stand_in);
        }
        let mapped = map(&text)?;
        let mut out: Vec<u16> = Vec::with_capacity(mapped.len());
        for character in mapped.chars() {
            match stand_ins
                .iter()
                .find(|(_, stand_in)| *stand_in == character)
            {
                Some(&(unit, _)) => out.push(unit),
                None => out.extend(character.encode_utf16(&mut [0; 2]).iter()),
            }
        }
        Some(Self::from_units(&out))
    }

    /// The text consumed, each unpaired surrogate as U+FFFD: exact for a
    /// string that holds none, such as any string read from a store.
    #[must_use]
    pub fn into_lossy(self) -> String {
        self.lossy
    }

    /// Appends `text`, as Java's `+` does.
    pub fn push_str(&mut self, text: &str) {
        if self.units.is_none() {
            self.lossy.push_str(text);
        } else {
            let mut units = self.units().into_owned();
            units.extend(text.encode_utf16());
            *self = Self::from_units(&units);
        }
    }

    /// Appends `character`.
    pub fn push(&mut self, character: char) {
        self.push_str(character.encode_utf8(&mut [0; 4]));
    }

    /// Appends `other`, as Java's `+` does: a high surrogate ending this
    /// string and a low one starting `other` become a pair.
    pub fn push_text(&mut self, other: &Self) {
        if self.units.is_none() && other.units.is_none() {
            self.lossy.push_str(&other.lossy);
        } else {
            let mut units = self.units().into_owned();
            units.extend_from_slice(&other.units());
            *self = Self::from_units(&units);
        }
    }

    /// The text, consumed: `Ok` when it holds no unpaired surrogate,
    /// otherwise `Err` with the units.
    ///
    /// # Errors
    ///
    /// The units of a string with an unpaired surrogate.
    pub fn into_string(self) -> Result<String, Vec<u16>> {
        match self.units {
            None => Ok(self.lossy),
            Some(units) => Err(units.into_vec()),
        }
    }
}

/// The text a Java caller prints for `units`: each unpaired surrogate as
/// `?` ([`JavaText::printed`]).
#[must_use]
pub fn printed_units(units: &[u16]) -> String {
    char::decode_utf16(units.iter().copied())
        .map(|decoded| decoded.unwrap_or('?'))
        .collect()
}

impl From<String> for JavaText {
    fn from(text: String) -> Self {
        Self {
            lossy: text,
            units: None,
        }
    }
}

impl From<&str> for JavaText {
    fn from(text: &str) -> Self {
        Self::from(text.to_owned())
    }
}

impl From<&Self> for JavaText {
    fn from(text: &Self) -> Self {
        text.clone()
    }
}

impl From<&String> for JavaText {
    fn from(text: &String) -> Self {
        Self::from(text.clone())
    }
}

impl From<Vec<u16>> for JavaText {
    fn from(units: Vec<u16>) -> Self {
        Self::from_units(&units)
    }
}

impl From<&[u16]> for JavaText {
    fn from(units: &[u16]) -> Self {
        Self::from_units(units)
    }
}

impl PartialEq<str> for JavaText {
    fn eq(&self, other: &str) -> bool {
        self.units.is_none() && self.lossy == other
    }
}

impl PartialEq<&str> for JavaText {
    fn eq(&self, other: &&str) -> bool {
        *self == **other
    }
}

impl PartialEq<String> for JavaText {
    fn eq(&self, other: &String) -> bool {
        *self == **other
    }
}

impl PartialEq<JavaText> for str {
    fn eq(&self, other: &JavaText) -> bool {
        *other == *self
    }
}

impl PartialEq<JavaText> for &str {
    fn eq(&self, other: &JavaText) -> bool {
        *other == **self
    }
}

impl PartialEq<JavaText> for String {
    fn eq(&self, other: &JavaText) -> bool {
        *other == **self
    }
}

impl Ord for JavaText {
    /// `String.compareTo`: by UTF-16 unit.
    fn cmp(&self, other: &Self) -> Ordering {
        if self.units.is_none() && other.units.is_none() {
            return self.lossy.encode_utf16().cmp(other.lossy.encode_utf16());
        }
        self.units().cmp(&other.units())
    }
}

impl fmt::Write for JavaText {
    /// Appends, as [`push_str`](JavaText::push_str), so that `write!` can
    /// build a Java string.
    fn write_str(&mut self, text: &str) -> fmt::Result {
        self.push_str(text);
        Ok(())
    }
}

impl PartialOrd for JavaText {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Debug for JavaText {
    /// As `str`'s `Debug`, an unpaired surrogate as `\u{d800}`.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Some(units) = &self.units else {
            return fmt::Debug::fmt(&self.lossy, formatter);
        };
        formatter.write_str("\"")?;
        for decoded in char::decode_utf16(units.iter().copied()) {
            match decoded {
                Ok(character) => write!(formatter, "{}", character.escape_debug())?,
                Err(error) => write!(formatter, "\\u{{{:x}}}", error.unpaired_surrogate())?,
            }
        }
        formatter.write_str("\"")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clean_room::{self, Case, Outcome};

    #[test]
    fn valid_text_round_trips_without_units() {
        let text = JavaText::from("a\u{1F600}b");
        assert_eq!(text.as_str(), Some("a\u{1F600}b"));
        assert!(!text.has_unpaired_surrogate());
        assert_eq!(text.len_utf16(), 4);
        assert_eq!(text, "a\u{1F600}b");
        assert_eq!(JavaText::from_units(&text.units()), text);
    }

    #[test]
    fn a_lone_surrogate_is_kept_exactly() {
        let units = [u16::from(b'x'), 0xD800, u16::from(b':')];
        let text = JavaText::from_units(&units);
        assert_eq!(text.as_str(), None);
        assert_eq!(text.lossy(), "x\u{FFFD}:");
        assert_eq!(&*text.units(), &units);
        assert_eq!(text.len_utf16(), 3);
        // Not equal to the U+FFFD text, which is another Java string.
        assert_ne!(text, JavaText::from("x\u{FFFD}:"));
        assert_ne!(text, "x\u{FFFD}:");
        assert_eq!(format!("{text:?}"), "\"x\\u{d800}:\"");
        assert_eq!(text.clone().into_string(), Err(units.to_vec()));
    }

    #[test]
    fn appending_pairs_halves_as_java_concatenation_does() {
        let mut text = JavaText::from_units(&[u16::from(b'a'), 0xD83D]);
        text.push_text(&JavaText::from_units(&[0xDE00]));
        assert_eq!(text.as_str(), Some("a\u{1F600}"));
        let mut text = JavaText::from("a");
        text.push_text(&JavaText::from_units(&[0xDC00]));
        text.push('b');
        text.push_str("c");
        std::fmt::Write::write_fmt(&mut text, format_args!("{}", 1)).expect("infallible");
        assert_eq!(
            &*text.units(),
            &[
                u16::from(b'a'),
                0xDC00,
                u16::from(b'b'),
                u16::from(b'c'),
                u16::from(b'1')
            ]
        );
    }

    #[test]
    fn map_opaque_keeps_lone_surrogates_through_a_str_parser() {
        // A name parser that upper-cases ASCII and drops `[`: the lone
        // surrogates pass through it unchanged, each kept apart from a
        // private-use character the text already holds.
        let units = [
            u16::from(b'['),
            0xD800,
            0xE000,
            u16::from(b'a'),
            0xDC00,
            0xD800,
        ];
        let text = JavaText::from_units(&units);
        let mapped = text
            .map_opaque(|text| Some(text.replace('[', "").to_ascii_uppercase()))
            .expect("mapped");
        assert_eq!(
            &*mapped.units(),
            &[0xD800, 0xE000, u16::from(b'A'), 0xDC00, 0xD800]
        );
        // A refusal stays one; valid text maps as Rust text.
        assert_eq!(text.map_opaque(|_| None), None);
        assert_eq!(
            JavaText::from("x").map_opaque(|text| Some(format!("{text}y"))),
            Some(JavaText::from("xy"))
        );
    }

    #[test]
    fn ordering_is_string_compare_to() {
        // U+E000 is above the surrogates by unit, below U+10000 by code
        // point: Java orders the supplementary character first.
        let private = JavaText::from("\u{E000}");
        let supplementary = JavaText::from("\u{10000}");
        assert!(supplementary < private);
        let lone = JavaText::from_units(&[0xDC00]);
        assert!(lone < private);
        assert!(supplementary < lone);
    }

    /// `printed` against the image's UTF-8 encoders: `getBytes`,
    /// `charsetEncode` and the `line` channel (a value followed by an
    /// ASCII separator) agree with it byte for byte. The streaming
    /// channels without a separator hold a trailing high surrogate, which
    /// froe never prints without one.
    #[test]
    fn printed_matches_the_image_utf8_encoder() {
        let file = clean_room::load("q13-utf8-lone-surrogates/utf8-encode.tsv");
        assert_eq!(
            file.metadata.get("stdout.encoding").map(String::as_str),
            Some("UTF-8")
        );
        assert_eq!(
            file.metadata.get("stderr.encoding").map(String::as_str),
            Some("UTF-8")
        );
        let mut compared = 0;
        let printed = |case: &Case| {
            let text = JavaText::from_units(&case.input_utf16().expect("input"));
            let mut bytes = text.printed().into_owned().into_bytes();
            if case.identifier.starts_with("line/") {
                bytes.extend_from_slice(b"\t\n");
            }
            Outcome::returned(&clean_room::escape::encode_hex(&bytes))
        };
        let comparison = file.compare(|case| {
            let channel = case.identifier.split('/').next().unwrap_or_default();
            if matches!(channel, "getBytes" | "charsetEncode" | "line") {
                compared += 1;
                printed(case)
            } else {
                case.expected.clone()
            }
        });
        comparison.assert_conforms();
        assert_eq!(compared, 75);
    }
}
