//! `CJKTokenizer` (`analysis/cjk/CJKTokenizer.java` of Lucene 4.7.2, deprecated
//! there): Basic Latin and the halfwidth and fullwidth forms make
//! lower-cased "single" words of letters, digits, `_`, `+` and `#`; any
//! other letter joins overlapping "double" bigrams. It reads 256 units at a
//! time and judges each UTF-16 unit on its own, so a supplementary
//! character is never a letter.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenizerFactory;
use super::super::jdk_character::{is_letter, is_letter_or_digit, to_lower_case};
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::version::Version;

/// `CJKTokenizer.MAX_WORD_LEN`.
const MAX_WORD_LENGTH: usize = 255;
/// `CJKTokenizer.IO_BUFFER_SIZE`.
const IO_BUFFER_SIZE: usize = 256;

/// `CJKTokenizer`'s token kinds, `TOKEN_TYPE_NAMES` in order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `WORD_TYPE`, the state before any token.
    Word,
    /// `SINGLE_TOKEN_TYPE`.
    Single,
    /// `DOUBLE_TOKEN_TYPE`.
    Double,
}

impl Kind {
    /// `TOKEN_TYPE_NAMES[tokenType]`.
    const fn name(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Single => "single",
            Self::Double => "double",
        }
    }
}

/// What one unit does to the token being built.
enum Step {
    /// Keep reading.
    Continue,
    /// The token is complete.
    Stop,
}

/// `CJKTokenizer`.
pub(crate) struct CjkTokenizer {
    input: TokenizerInput,
    offset: i32,
    buffer_index: usize,
    /// `dataLen`; `None` is Java's `-1`.
    data_length: Option<usize>,
    io_buffer: Vec<u16>,
    buffer: Vec<u16>,
    kind: Kind,
    previous_is_tokened: bool,
    start: i32,
}

impl Default for CjkTokenizer {
    fn default() -> Self {
        Self {
            input: TokenizerInput::default(),
            offset: 0,
            buffer_index: 0,
            data_length: Some(0),
            io_buffer: vec![0; IO_BUFFER_SIZE],
            buffer: Vec::with_capacity(MAX_WORD_LENGTH),
            kind: Kind::Word,
            previous_is_tokened: false,
            start: 0,
        }
    }
}

/// `UnicodeBlock.of(c)` is `BASIC_LATIN` or `HALFWIDTH_AND_FULLWIDTH_FORMS`.
const fn is_latin_or_width_form(unit: u16) -> bool {
    unit <= 0x7f || (unit >= 0xff00 && unit <= 0xffef)
}

impl CjkTokenizer {
    /// The next unit, refilling the I/O buffer as Java does; `None` at the
    /// end of the input.
    fn next_unit(&mut self) -> AnalysisResult<Option<u16>> {
        if self
            .data_length
            .is_none_or(|length| self.buffer_index >= length)
        {
            self.data_length = self.input.read(&mut self.io_buffer)?;
            self.buffer_index = 0;
        }
        if self.data_length.is_none() {
            return Ok(None);
        }
        let unit = self.io_buffer[self.buffer_index];
        self.buffer_index += 1;
        Ok(Some(unit))
    }

    /// Gives the unit back to the next call.
    fn push_back(&mut self) {
        self.offset -= 1;
        self.buffer_index -= 1;
    }

    /// A unit outside both letter branches: it ends a non-empty token,
    /// unless that token was the overlap of a bigram already emitted.
    fn separator(&mut self) -> Step {
        if self.buffer.is_empty() {
            return Step::Continue;
        }
        if self.previous_is_tokened {
            self.buffer.clear();
            self.previous_is_tokened = false;
            Step::Continue
        } else {
            Step::Stop
        }
    }

    /// A Basic Latin or width-form unit.
    fn latin(&mut self, mut unit: u16) -> Step {
        if (0xff01..=0xff5e).contains(&unit) {
            unit -= 0xfee0;
        }
        let point = u32::from(unit);
        if !(is_letter_or_digit(point)
            || unit == u16::from(b'_')
            || unit == u16::from(b'+')
            || unit == u16::from(b'#'))
        {
            return self.separator();
        }
        if self.buffer.is_empty() {
            self.start = self.offset - 1;
        } else if self.kind == Kind::Double {
            self.push_back();
            if self.previous_is_tokened {
                self.buffer.clear();
                self.previous_is_tokened = false;
            }
            return Step::Stop;
        }
        self.buffer.push(to_lower_case(point) as u16);
        self.kind = Kind::Single;
        if self.buffer.len() == MAX_WORD_LENGTH {
            Step::Stop
        } else {
            Step::Continue
        }
    }

    /// Any other unit.
    fn other(&mut self, unit: u16) -> Step {
        if !is_letter(u32::from(unit)) {
            return self.separator();
        }
        if self.buffer.is_empty() {
            self.start = self.offset - 1;
            self.buffer.push(unit);
            self.kind = Kind::Double;
            return Step::Continue;
        }
        if self.kind == Kind::Single {
            self.push_back();
            return Step::Stop;
        }
        self.buffer.push(unit);
        self.kind = Kind::Double;
        if self.buffer.len() == 2 {
            self.push_back();
            self.previous_is_tokened = true;
            return Step::Stop;
        }
        Step::Continue
    }

    /// The inner loop: builds one token, possibly empty; whether the input
    /// ended with nothing buffered.
    fn scan(&mut self) -> AnalysisResult<bool> {
        self.buffer.clear();
        self.start = self.offset;
        loop {
            self.offset += 1;
            let Some(unit) = self.next_unit()? else {
                if self.buffer.is_empty() {
                    self.offset -= 1;
                    return Ok(true);
                }
                if self.previous_is_tokened {
                    self.buffer.clear();
                    self.previous_is_tokened = false;
                } else {
                    self.offset -= 1;
                }
                return Ok(false);
            };
            let step = if is_latin_or_width_form(unit) {
                self.latin(unit)
            } else {
                self.other(unit)
            };
            if matches!(step, Step::Stop) {
                return Ok(false);
            }
        }
    }
}

impl TokenStream for CjkTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        loop {
            if self.scan()? {
                return Ok(false);
            }
            if !self.buffer.is_empty() {
                (*attributes.term).clone_from(&self.buffer);
                let length = self.buffer.len() as i32;
                let start = self.input.correct_offset(self.start);
                let end = self.input.correct_offset(self.start + length);
                attributes.set_offset(start, end)?;
                attributes.set_type(self.kind.name());
                return Ok(true);
            }
            if self.data_length.is_none() {
                self.offset -= 1;
                return Ok(false);
            }
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.offset = 0;
        self.buffer_index = 0;
        self.data_length = Some(0);
        self.previous_is_tokened = false;
        self.kind = Kind::Word;
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        default_end(attributes);
        let final_offset = self.input.correct_offset(self.offset);
        attributes.set_offset(final_offset, final_offset)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

/// `CJKTokenizerFactory`.
pub(crate) struct CjkTokenizerFactory;

impl CjkTokenizerFactory {
    /// `CJKTokenizerFactory(args)`: no parameters.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl TokenizerFactory for CjkTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(CjkTokenizer::default()))
    }
}
