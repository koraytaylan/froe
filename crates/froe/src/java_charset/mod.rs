//! The charsets of the image's JVM (Eclipse Temurin 21.0.10), as froe's
//! Tika, Lucene-analysis and XML code decode with them: name resolution,
//! whole-array decoding, and the `java.io.InputStreamReader` and
//! `java.io.BufferedReader` read models every streamed consumer shares.
//!
//! Specification: `docs/clean-room/spec-java-charsets.md` (part A, work
//! package `WP4a`; part B, `WP4b`). Public references: the Java SE 21 Javadoc of
//! `java.nio.charset.Charset`, `CharsetDecoder`, `CoderResult`,
//! `java.io.InputStreamReader` and `java.io.BufferedReader`; the Unicode
//! Standard ch. 3 (UTF-8, UTF-16, UTF-32), RFC 3629, RFC 2781 and Unicode
//! TR #26 (CESU-8). Probe corpus:
//! `tests/fixtures/clean-room/wp4a-charsets/` (`CharsetTablesProbe.java`,
//! `ReaderProbe.java`), whose `names` and `single-byte` runs also produce
//! the data under `data/`. Written clean-room; no JDK or prior-port source
//! consulted.
//!
//! The decoders of this module cover the single-byte charsets (104 of the
//! image's 173, found single-byte and stateless by probe, their tables in
//! `data/single-byte.tsv`) and the Unicode family (UTF-8, CESU-8, the
//! UTF-16 and UTF-32 variants). The multi-byte families (double-byte,
//! EUC, ISO-2022, GB18030, HKSCS, ISCII, JIS X 0213, `x-JISAutoDetect`)
//! are in `multi_byte`: step tables probed by
//! `tests/fixtures/clean-room/wp4b-charsets/MultiByteProbe.java`
//! (`data/multi-byte.tsv`, `data/gb18030.tsv`, `data/iscii.tsv`), walked
//! by `steps`, with the shifting state of each family modelled from the
//! probes.

mod buffered;
mod decoder;
mod iscii;
mod jis_auto;
mod multi_byte;
mod names;
pub(crate) mod reader;
mod steps;
pub(crate) mod stream;
mod table;
mod trie;
mod utf16;
mod utf32;
mod utf8;

#[cfg(test)]
pub(crate) mod tests;

use std::fmt;

pub(crate) use buffered::{BufferedReader, UnitSource};
pub(crate) use decoder::CharsetDecoder;
#[cfg(test)]
pub(crate) use names::NameError;
pub use stream::Availability;

/// Decodes the complete UTF-8 sequences in a chunk as Java does, returning
/// the text and the number of bytes consumed. Prepend the remaining bytes
/// (at most three) to the next chunk. Set `end_of_input` on the final call
/// to replace any truncated sequence with a single U+FFFD.
#[must_use]
pub fn decode_utf8_chunk(bytes: &[u8], end_of_input: bool) -> (String, usize) {
    // UTF-8 is stateless between sequences. Even with replacement, each
    // input byte contributes at most one UTF-16 code unit.
    let mut units = vec![0; bytes.len()];
    let (mut consumed, mut written) = (0, 0);
    Charset::fixed("UTF-8").new_decoder().decode(
        bytes,
        &mut consumed,
        &mut units,
        &mut written,
        end_of_input,
    );
    (String::from_utf16_lossy(&units[..written]), consumed)
}

/// What one decoding step stopped at (`java.nio.charset.CoderResult`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CoderResult {
    /// The input is used up, or what is left is the start of a longer
    /// sequence.
    Underflow,
    /// The output has no room for the next character.
    Overflow,
    /// Malformed input of this many bytes.
    Malformed(usize),
    /// Unmappable input of this many bytes.
    Unmappable(usize),
}

impl CoderResult {
    /// The `CharacterCodingException` a reporting decoder throws for this
    /// result: its class and message (`Input length = n`); `None` for
    /// underflow and overflow.
    pub(crate) fn exception(self) -> Option<(&'static str, String)> {
        match self {
            Self::Malformed(length) => Some((
                "java.nio.charset.MalformedInputException",
                format!("Input length = {length}"),
            )),
            Self::Unmappable(length) => Some((
                "java.nio.charset.UnmappableCharacterException",
                format!("Input length = {length}"),
            )),
            Self::Underflow | Self::Overflow => None,
        }
    }
}

/// One charset of the image's JVM.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Charset(&'static names::Entry);

impl fmt::Debug for Charset {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Charset({})", self.0.name)
    }
}

impl Charset {
    /// `Charset.forName(name)`: the charset whose canonical name or one of
    /// whose aliases equals `name`, ignoring ASCII case only.
    #[must_use]
    pub fn for_name(name: &str) -> Option<Self> {
        names::lookup(name).map(Self)
    }

    /// `Charset.forName(name)` with the exception it throws when no
    /// charset answers to `name`.
    #[cfg(test)]
    pub(crate) fn for_name_or_error(name: &str) -> Result<Self, NameError> {
        Self::for_name(name).ok_or_else(|| NameError::of(name))
    }

    /// The charset whose canonical name is `name`, a name a caller fixes in
    /// its code.
    ///
    /// # Panics
    ///
    /// If the image has no such charset: a bug in the caller.
    #[must_use]
    pub(crate) fn fixed(name: &str) -> Self {
        Self::for_name(name).unwrap_or_else(|| panic!("the image's JVM has no charset {name}"))
    }

    /// The canonical name (`Charset.name()`).
    #[must_use]
    pub fn name(self) -> &'static str {
        self.0.name
    }

    /// The aliases (`Charset.aliases()`), sorted.
    #[must_use]
    pub fn aliases(self) -> Vec<String> {
        self.0
            .aliases
            .iter()
            .map(|alias| (*alias).to_owned())
            .collect()
    }

    /// Every charset (`Charset.availableCharsets()`), ordered by canonical
    /// name ignoring case.
    #[must_use]
    pub fn available() -> Vec<Self> {
        names::all().iter().map(Self).collect()
    }

    /// A decoder that replaces malformed and unmappable input with U+FFFD
    /// (what `new String`, `Charset.decode` and `InputStreamReader(in,
    /// charset)` use).
    #[must_use]
    pub(crate) fn new_decoder(self) -> CharsetDecoder {
        CharsetDecoder::new(self.0, false)
    }

    /// `newDecoder()`: a decoder that reports the first malformed or
    /// unmappable input.
    #[must_use]
    pub(crate) fn new_reporting_decoder(self) -> CharsetDecoder {
        CharsetDecoder::new(self.0, true)
    }

    /// `new String(bytes, charset)`: the whole array decoded with
    /// end-of-input set and then flushed, errors replaced.
    #[must_use]
    pub fn decode_complete(self, bytes: &[u8]) -> Vec<u16> {
        self.new_decoder().decode_all(bytes).unwrap_or_default()
    }

    /// The characters an `InputStreamReader(stream, charset)` reads from a
    /// stream over `bytes` until its end, `char[8192]` at a time, the
    /// stream answering `available()` as `availability` says; errors
    /// replaced.
    #[must_use]
    pub fn decode(self, bytes: &[u8], availability: Availability) -> Vec<u16> {
        let (text, _) = stream::read_to_end(self.new_decoder(), bytes, availability);
        text
    }

    /// As [`Charset::decode`] over `charset.newDecoder()`: the whole text,
    /// or the first malformed or unmappable input.
    pub(crate) fn decode_reporting(
        self,
        bytes: &[u8],
        availability: Availability,
    ) -> Result<Vec<u16>, CoderResult> {
        match stream::read_to_end(self.new_reporting_decoder(), bytes, availability) {
            (text, None) => Ok(text),
            (_, Some(error)) => Err(error),
        }
    }

    /// As [`Charset::decode_reporting`], keeping what the reads before the
    /// failing one returned: reads of 8,192 characters (a
    /// `BufferedReader`'s fills), the read that meets the error returning
    /// none of what it decoded.
    pub(crate) fn decode_reporting_prefix(
        self,
        bytes: &[u8],
        availability: Availability,
    ) -> (Vec<u16>, Option<CoderResult>) {
        stream::read_to_end(self.new_reporting_decoder(), bytes, availability)
    }
}

/// The image's JVM charsets behind the Tika seam [`crate::tika::JavaCharsets`].
#[derive(Clone, Copy, Debug, Default)]
pub struct JdkCharsets;

impl crate::tika::JavaCharsets for JdkCharsets {
    fn decode(&self, name: &str, bytes: &[u8]) -> Option<Vec<u16>> {
        Charset::for_name(name).map(|charset| charset.decode_complete(bytes))
    }
}
