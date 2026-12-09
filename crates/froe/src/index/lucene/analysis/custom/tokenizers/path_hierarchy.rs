//! `PathHierarchyTokenizer` and `ReversePathHierarchyTokenizer`.
//!
//! `analysis/path/` of Lucene 4.7.2. The forward tokenizer reads one unit
//! at a time and emits each prefix ending before a delimiter, with the
//! delimiters replaced; the reverse one reads everything first and emits
//! the suffixes. `skip` drops that many leading (or trailing) segments.
//! A negative `skip` is refused when the tokenizer is constructed — which
//! is when Oak first analyzes a value, not when it reads the definition.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenizerFactory;
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::version::Version;

/// `PathHierarchyTokenizer.DEFAULT_DELIMITER`.
const DEFAULT_DELIMITER: u16 = b'/' as u16;

/// `PathHierarchyTokenizer`.
pub(crate) struct PathHierarchyTokenizer {
    input: TokenizerInput,
    delimiter: u16,
    replacement: u16,
    skip: i32,
    start_position: i32,
    skipped: i32,
    end_delimiter: bool,
    result_token: Vec<u16>,
    characters_read: i32,
}

impl PathHierarchyTokenizer {
    fn new(delimiter: u16, replacement: u16, skip: i32) -> Self {
        Self {
            input: TokenizerInput::default(),
            delimiter,
            replacement,
            skip,
            start_position: 0,
            skipped: 0,
            end_delimiter: false,
            result_token: Vec::new(),
            characters_read: 0,
        }
    }

    /// One unit of the loop: what it appends, or whether the delimiter ends
    /// the token. `added` says whether this token has its first unit.
    fn consume(&mut self, unit: u16, added: &mut bool, term: &mut Vec<u16>) -> bool {
        if !*added {
            *added = true;
            self.skipped += 1;
            if self.skipped > self.skip {
                term.push(if unit == self.delimiter {
                    self.replacement
                } else {
                    unit
                });
            } else {
                self.start_position += 1;
            }
            return false;
        }
        if unit == self.delimiter {
            if self.skipped > self.skip {
                self.end_delimiter = true;
                return true;
            }
            self.skipped += 1;
            if self.skipped > self.skip {
                term.push(self.replacement);
            } else {
                self.start_position += 1;
            }
        } else if self.skipped > self.skip {
            term.push(unit);
        } else {
            self.start_position += 1;
        }
        false
    }

    /// The token's offsets, once its text is complete.
    fn finish(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        let length = attributes.term.len() as i32;
        let start = self.input.correct_offset(self.start_position);
        let end = self.input.correct_offset(self.start_position + length);
        attributes.set_offset(start, end)
    }
}

impl TokenStream for PathHierarchyTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        attributes.term.extend_from_slice(&self.result_token);
        attributes.position_increment = i32::from(self.result_token.is_empty());
        let mut added = false;
        let mut appended = Vec::new();
        if self.end_delimiter {
            appended.push(self.replacement);
            self.end_delimiter = false;
            added = true;
        }
        loop {
            let Some(unit) = self.input.reader()?.read_unit()? else {
                if self.skipped <= self.skip {
                    return Ok(false);
                }
                attributes.term.extend_from_slice(&appended);
                self.finish(attributes)?;
                if added {
                    self.result_token.clone_from(&attributes.term);
                }
                return Ok(added);
            };
            self.characters_read += 1;
            if self.consume(unit, &mut added, &mut appended) {
                break;
            }
        }
        attributes.term.extend_from_slice(&appended);
        self.finish(attributes)?;
        self.result_token.clone_from(&attributes.term);
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.result_token.clear();
        self.characters_read = 0;
        self.end_delimiter = false;
        self.skipped = 0;
        self.start_position = 0;
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        default_end(attributes);
        let final_offset = self.input.correct_offset(self.characters_read);
        attributes.set_offset(final_offset, final_offset)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

/// `ReversePathHierarchyTokenizer`.
pub(crate) struct ReversePathHierarchyTokenizer {
    input: TokenizerInput,
    delimiter: u16,
    replacement: u16,
    skip: i32,
    end_position: i32,
    final_offset: i32,
    skipped: i32,
    delimiter_positions: Vec<i32>,
    delimiters_count: i32,
    result_token: Vec<u16>,
}

impl ReversePathHierarchyTokenizer {
    fn new(delimiter: u16, replacement: u16, skip: i32) -> Self {
        Self {
            input: TokenizerInput::default(),
            delimiter,
            replacement,
            skip,
            end_position: 0,
            final_offset: 0,
            skipped: 0,
            delimiter_positions: Vec::new(),
            delimiters_count: -1,
            result_token: Vec::new(),
        }
    }

    /// The first call's work: read everything, note the delimiters.
    fn read_whole_path(&mut self) -> AnalysisResult<()> {
        let mut length = 0;
        self.delimiter_positions.push(0);
        let mut token = Vec::new();
        while let Some(unit) = self.input.reader()?.read_unit()? {
            length += 1;
            if unit == self.delimiter {
                self.delimiter_positions.push(length);
                token.push(self.replacement);
            } else {
                token.push(unit);
            }
        }
        self.delimiters_count = self.delimiter_positions.len() as i32;
        if self.delimiter_positions.last().copied().unwrap_or(0) < length {
            self.delimiter_positions.push(length);
            self.delimiters_count += 1;
        }
        self.result_token = token;
        let index = self.delimiters_count - 1 - self.skip;
        if index >= 0 {
            self.end_position = self.delimiter_positions[index as usize];
        }
        self.final_offset = self.input.correct_offset(length);
        Ok(())
    }
}

impl TokenStream for ReversePathHierarchyTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        if self.delimiters_count == -1 {
            self.read_whole_path()?;
            attributes.position_increment = 1;
        } else {
            attributes.position_increment = 0;
        }
        if self.skipped < self.delimiters_count - self.skip - 1 {
            let start = self.delimiter_positions[self.skipped as usize];
            attributes.term.clear();
            attributes
                .term
                .extend_from_slice(&self.result_token[start as usize..self.end_position as usize]);
            let corrected_start = self.input.correct_offset(start);
            let corrected_end = self.input.correct_offset(self.end_position);
            attributes.set_offset(corrected_start, corrected_end)?;
            self.skipped += 1;
            return Ok(true);
        }
        Ok(false)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.result_token.clear();
        self.final_offset = 0;
        self.end_position = 0;
        self.skipped = 0;
        self.delimiters_count = -1;
        self.delimiter_positions.clear();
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

/// `PathHierarchyTokenizerFactory`.
pub(crate) struct PathHierarchyTokenizerFactory {
    delimiter: u16,
    replacement: u16,
    reverse: bool,
    skip: i32,
}

impl PathHierarchyTokenizerFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        let delimiter = arguments.get_char("delimiter", DEFAULT_DELIMITER)?;
        let replacement = arguments.get_char("replace", delimiter)?;
        let reverse = arguments.get_boolean("reverse", false);
        let skip = arguments.get_int("skip", 0)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            delimiter,
            replacement,
            reverse,
            skip,
        }))
    }
}

impl TokenizerFactory for PathHierarchyTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        if self.skip < 0 {
            return Err(JavaException::illegal_argument("skip cannot be negative").into());
        }
        Ok(if self.reverse {
            Box::new(ReversePathHierarchyTokenizer::new(
                self.delimiter,
                self.replacement,
                self.skip,
            ))
        } else {
            Box::new(PathHierarchyTokenizer::new(
                self.delimiter,
                self.replacement,
                self.skip,
            ))
        })
    }
}
