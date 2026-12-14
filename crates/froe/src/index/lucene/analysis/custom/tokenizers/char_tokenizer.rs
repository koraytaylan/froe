//! `CharTokenizer` and the five tokenizers built on it: letter, lower
//! case, whitespace, Arabic letter and Russian letter.
//!
//! `analysis/util/CharTokenizer.java` of Lucene 4.7.2: a token is a
//! maximal run of "token characters", cut at 255 units (256 when the last
//! is a supplementary pair), read through a 4096-unit buffer that never
//! ends on a high surrogate. Before match version 3.1 the code points are
//! UTF-16 units (`Java4CharacterUtils`), so a supplementary letter is two
//! non-letters.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenizerFactory;
use super::super::jdk_character::{
    self, NON_SPACING_MARK, char_count, code_point_at, is_high_surrogate, write_code_point,
};
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::version::Version;

/// `CharTokenizer.MAX_WORD_LEN`.
const MAXIMUM_WORD_LENGTH: usize = 255;
/// `CharTokenizer.IO_BUFFER_SIZE`.
const BUFFER_SIZE: usize = 4096;

/// Which `isTokenChar` and `normalize` a tokenizer has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CharKind {
    /// `LetterTokenizer`: `Character.isLetter`.
    Letter,
    /// `LowerCaseTokenizer`: letters, lower-cased.
    LowerCase,
    /// `WhitespaceTokenizer`: anything but `Character.isWhitespace`.
    Whitespace,
    /// `ArabicLetterTokenizer`: letters and non-spacing marks.
    ArabicLetter,
    /// `RussianLetterTokenizer`: letters and ASCII digits.
    RussianLetter,
    /// `in/IndicTokenizer`, which `HindiAnalyzer` uses before 3.6 and no
    /// factory exposes: letters, non-spacing and combining spacing marks,
    /// and format characters.
    Indic,
}

/// `Character.FORMAT`.
const FORMAT: u8 = 16;

impl CharKind {
    fn is_token_char(self, point: u32) -> bool {
        match self {
            Self::Letter | Self::LowerCase => jdk_character::is_letter(point),
            Self::Whitespace => !jdk_character::is_whitespace(point),
            Self::ArabicLetter => {
                jdk_character::is_letter(point)
                    || jdk_character::general_category(point) == NON_SPACING_MARK
            }
            Self::RussianLetter => {
                jdk_character::is_letter(point)
                    || (u32::from(b'0')..=u32::from(b'9')).contains(&point)
            }
            Self::Indic => {
                jdk_character::is_letter(point)
                    || matches!(
                        jdk_character::general_category(point),
                        NON_SPACING_MARK | jdk_character::COMBINING_SPACING_MARK | FORMAT
                    )
            }
        }
    }

    fn normalize(self, point: u32) -> u32 {
        if self == Self::LowerCase {
            jdk_character::to_lower_case(point)
        } else {
            point
        }
    }
}

/// `CharacterUtils.CharacterBuffer` with its `fill`.
pub(crate) struct CharacterBuffer {
    buffer: Vec<u16>,
    length: usize,
    last_trailing_high_surrogate: Option<u16>,
    per_unit: bool,
}

impl CharacterBuffer {
    /// `CharacterUtils.newCharacterBuffer(size)` for a match version.
    pub(crate) fn new(size: usize, version: Version) -> Self {
        Self {
            buffer: vec![0; size],
            length: 0,
            last_trailing_high_surrogate: None,
            per_unit: !version.on_or_after(Version::Lucene31),
        }
    }

    /// `CharacterBuffer.reset()`.
    pub(crate) fn reset(&mut self) {
        self.length = 0;
        self.last_trailing_high_surrogate = None;
    }

    /// The units read.
    pub(crate) fn units(&self) -> &[u16] {
        &self.buffer[..self.length]
    }

    /// `CharacterUtils.fill(buffer, reader)`: the Java 5 version keeps a
    /// trailing high surrogate back for the next fill.
    pub(crate) fn fill(&mut self, input: &mut TokenizerInput) -> AnalysisResult<bool> {
        self.fill_limited(input, self.buffer.len())
    }

    /// `CharacterUtils.fill(buffer, reader, numChars)`, which fills at most
    /// `limit` units; the callers keep `limit` within the buffer.
    pub(crate) fn fill_limited(
        &mut self,
        input: &mut TokenizerInput,
        limit: usize,
    ) -> AnalysisResult<bool> {
        let limit = limit.min(self.buffer.len());
        if limit == 0 {
            self.length = 0;
            return Ok(true);
        }
        if self.per_unit {
            self.length = input.read_fully(&mut self.buffer[..limit])?;
            self.last_trailing_high_surrogate = None;
            return Ok(self.length == limit);
        }
        let offset = match self.last_trailing_high_surrogate.take() {
            Some(unit) => {
                self.buffer[0] = unit;
                1
            }
            None => 0,
        };
        if offset >= limit {
            self.length = limit;
            if self.length > 0 && is_high_surrogate(self.buffer[self.length - 1]) {
                self.length -= 1;
                self.last_trailing_high_surrogate = Some(self.buffer[self.length]);
            }
            return Ok(true);
        }
        let read = input.read_fully(&mut self.buffer[offset..limit])?;
        self.length = offset + read;
        if self.length < limit {
            return Ok(false);
        }
        if self.length == 0 {
            return Ok(true);
        }
        if is_high_surrogate(self.buffer[self.length - 1]) {
            self.length -= 1;
            self.last_trailing_high_surrogate = Some(self.buffer[self.length]);
        }
        Ok(true)
    }

    /// `charUtils.codePointAt(buffer, at, length)`.
    pub(crate) fn code_point_at(&self, at: usize) -> u32 {
        if self.per_unit {
            u32::from(self.buffer[at])
        } else {
            code_point_at(&self.buffer, at, self.length)
        }
    }
}

/// `CharTokenizer`.
pub(crate) struct CharTokenizer {
    kind: CharKind,
    input: TokenizerInput,
    offset: i32,
    buffer_index: usize,
    data_length: usize,
    final_offset: i32,
    io_buffer: CharacterBuffer,
}

impl CharTokenizer {
    pub(crate) fn new(kind: CharKind, version: Version) -> Self {
        Self {
            kind,
            input: TokenizerInput::default(),
            offset: 0,
            buffer_index: 0,
            data_length: 0,
            final_offset: 0,
            io_buffer: CharacterBuffer::new(BUFFER_SIZE, version),
        }
    }
}

impl TokenStream for CharTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        let mut term = std::mem::take(&mut *attributes.term);
        term.clear();
        let mut start: i32 = -1;
        let mut end: i32 = -1;
        loop {
            if self.buffer_index >= self.data_length {
                self.offset = self.offset.wrapping_add(self.data_length as i32);
                self.io_buffer.fill(&mut self.input)?;
                if self.io_buffer.length == 0 {
                    self.data_length = 0;
                    if term.is_empty() {
                        self.final_offset = self.input.correct_offset(self.offset);
                        *attributes.term = term;
                        return Ok(false);
                    }
                    break;
                }
                self.data_length = self.io_buffer.length;
                self.buffer_index = 0;
            }
            let point = self.io_buffer.code_point_at(self.buffer_index);
            let count = if self.io_buffer.per_unit {
                1
            } else {
                char_count(point)
            };
            self.buffer_index += count;
            if self.kind.is_token_char(point) {
                if term.is_empty() {
                    start = self.offset + (self.buffer_index - count) as i32;
                    end = start;
                }
                end += count as i32;
                let normalized = self.kind.normalize(point);
                let at = term.len();
                term.resize(at + char_count(normalized), 0);
                write_code_point(&mut term, at, normalized);
                if term.len() >= MAXIMUM_WORD_LENGTH {
                    break;
                }
            } else if !term.is_empty() {
                break;
            }
        }
        *attributes.term = term;
        let corrected_start = self.input.correct_offset(start);
        self.final_offset = self.input.correct_offset(end);
        attributes.set_offset(corrected_start, self.final_offset)?;
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.buffer_index = 0;
        self.offset = 0;
        self.data_length = 0;
        self.final_offset = 0;
        self.io_buffer.reset();
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        default_end(attributes);
        attributes.set_offset(self.final_offset, self.final_offset)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

/// The five factories: each takes nothing but `luceneMatchVersion`.
pub(crate) struct CharTokenizerFactory {
    kind: CharKind,
    version: Version,
}

impl CharTokenizerFactory {
    fn construct(
        kind: CharKind,
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { kind, version }))
    }

    /// `LetterTokenizerFactory`.
    pub(crate) fn letter(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(CharKind::Letter, arguments, version)
    }

    /// `LowerCaseTokenizerFactory`.
    pub(crate) fn lower_case(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(CharKind::LowerCase, arguments, version)
    }

    /// `WhitespaceTokenizerFactory`.
    pub(crate) fn whitespace(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(CharKind::Whitespace, arguments, version)
    }

    /// `ArabicLetterTokenizerFactory`.
    pub(crate) fn arabic_letter(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(CharKind::ArabicLetter, arguments, version)
    }

    /// `RussianLetterTokenizerFactory`.
    pub(crate) fn russian_letter(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        Self::construct(CharKind::RussianLetter, arguments, version)
    }
}

impl TokenizerFactory for CharTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(CharTokenizer::new(self.kind, self.version)))
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::reader::StringReader;
    use super::*;

    #[test]
    fn fill_limited_handles_zero_and_trailing_high_surrogate_limits() {
        let mut input = TokenizerInput::default();
        input
            .set_reader(Box::new(StringReader::new(vec![
                0xD83D,
                0xDE00,
                u16::from(b'a'),
            ])))
            .expect("set reader");
        input.reset();

        let mut buf = CharacterBuffer::new(4, Version::Lucene47);
        assert!(buf.fill_limited(&mut input, 1).expect("fill 1"));
        assert_eq!(buf.units(), []);

        // With a buffered high surrogate, limit=0 must not panic on buffer[1..0].
        assert!(buf.fill_limited(&mut input, 0).expect("fill 0"));
        assert_eq!(buf.units(), []);

        // With a buffered high surrogate, limit=1 must not panic on buffer[1..1].
        assert!(buf.fill_limited(&mut input, 1).expect("fill 1 again"));
        assert_eq!(buf.units(), []);

        assert!(!buf.fill_limited(&mut input, 4).expect("fill rest"));
        assert_eq!(buf.units(), &[0xD83D, 0xDE00, u16::from(b'a')]);
    }
}
