//! `ChineseTokenizer` (`analysis/cn/ChineseTokenizer.java` of Lucene 4.7.2,
//! deprecated there): runs of lower-case letters, upper-case letters and
//! decimal digits make one lower-cased token; every other letter is a
//! token of its own. Each UTF-16 unit is judged by `Character.getType(char)`,
//! reading 1024 units at a time.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenizerFactory;
use super::super::jdk_character::{
    DECIMAL_DIGIT_NUMBER, LOWERCASE_LETTER, OTHER_LETTER, UPPERCASE_LETTER, general_category,
    to_lower_case,
};
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::version::Version;

/// `ChineseTokenizer.MAX_WORD_LEN`.
const MAX_WORD_LENGTH: usize = 255;
/// `ChineseTokenizer.IO_BUFFER_SIZE`.
const IO_BUFFER_SIZE: usize = 1024;

/// `ChineseTokenizer`.
pub(crate) struct ChineseTokenizer {
    input: TokenizerInput,
    offset: i32,
    buffer_index: usize,
    /// `dataLen`; `None` is Java's `-1`.
    data_length: Option<usize>,
    io_buffer: Vec<u16>,
    buffer: Vec<u16>,
    start: i32,
}

impl Default for ChineseTokenizer {
    fn default() -> Self {
        Self {
            input: TokenizerInput::default(),
            offset: 0,
            buffer_index: 0,
            data_length: Some(0),
            io_buffer: vec![0; IO_BUFFER_SIZE],
            buffer: Vec::with_capacity(MAX_WORD_LENGTH),
            start: 0,
        }
    }
}

impl ChineseTokenizer {
    /// `push(c)`.
    fn push(&mut self, unit: u16) {
        if self.buffer.is_empty() {
            self.start = self.offset - 1;
        }
        self.buffer.push(to_lower_case(u32::from(unit)) as u16);
    }

    /// `flush()`.
    fn flush(&self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.buffer.is_empty() {
            return Ok(false);
        }
        (*attributes.term).clone_from(&self.buffer);
        let length = self.buffer.len() as i32;
        let start = self.input.correct_offset(self.start);
        let end = self.input.correct_offset(self.start + length);
        attributes.set_offset(start, end)?;
        Ok(true)
    }

    /// The next unit, refilling as Java does; `None` at the end.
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
}

impl TokenStream for ChineseTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        self.buffer.clear();
        self.start = self.offset;
        loop {
            self.offset += 1;
            let Some(unit) = self.next_unit()? else {
                self.offset -= 1;
                return self.flush(attributes);
            };
            match general_category(u32::from(unit)) {
                DECIMAL_DIGIT_NUMBER | LOWERCASE_LETTER | UPPERCASE_LETTER => {
                    self.push(unit);
                    if self.buffer.len() == MAX_WORD_LENGTH {
                        return self.flush(attributes);
                    }
                }
                OTHER_LETTER => {
                    if !self.buffer.is_empty() {
                        self.buffer_index -= 1;
                        self.offset -= 1;
                        return self.flush(attributes);
                    }
                    self.push(unit);
                    return self.flush(attributes);
                }
                _ => {
                    if !self.buffer.is_empty() {
                        return self.flush(attributes);
                    }
                }
            }
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.offset = 0;
        self.buffer_index = 0;
        self.data_length = Some(0);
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

/// `ChineseTokenizerFactory`.
pub(crate) struct ChineseTokenizerFactory;

impl ChineseTokenizerFactory {
    /// `ChineseTokenizerFactory(args)`: no parameters.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl TokenizerFactory for ChineseTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(ChineseTokenizer::default()))
    }
}
