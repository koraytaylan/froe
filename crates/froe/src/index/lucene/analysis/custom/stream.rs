//! Lucene 4.7.2's token stream contract, as the ported components share it.
//!
//! Lucene's components do not pass tokens to one another: they share one
//! `AttributeSource`, and each `incrementToken()` rewrites the attributes in
//! place. Several filters depend on exactly that — they `captureState()` a
//! token, let the stage below overwrite the attributes, and restore it
//! later — so the port keeps the model: one [`Attributes`] value, borrowed
//! mutably down the chain on every call. A captured state is a clone.
//!
//! The components also keep their state between values — Oak reuses one
//! chain per field — and the order of `reset()`, `incrementToken()`,
//! `end()` and `close()` is the contract `TokenStream`'s javadoc states and
//! `Analyzer.tokenStream` relies on, so each component implements the four
//! calls as its Java class does, and nothing runs them out of that order.

use super::error::{AnalysisResult, JavaException};
use super::reader::CharStream;

/// `TypeAttribute.DEFAULT_TYPE`.
pub(crate) const DEFAULT_TYPE: &str = "word";

/// `CharTermAttribute`'s buffer: the term's UTF-16 code units, and what the
/// buffer's first slot holds when the term is empty.
///
/// Lucene never clears the buffer: `setEmpty`, `setLength(0)` and
/// `copyBuffer` of nothing only move the length, `resizeBuffer` copies the
/// old content, and the fresh array `copyBuffer` grows into is written from
/// slot 0 at once. So slot 0 of an empty term is the first unit of the last
/// non-empty term the attribute held — zero before any — and
/// `ChineseFilter` reads it. Every change to the units goes through
/// [`DerefMut`](std::ops::DerefMut), which records the first unit before
/// the change; a restored state goes through [`Attributes::restore`].
#[derive(Clone, Debug)]
pub(crate) struct TermBuffer {
    /// The term.
    units: Vec<u16>,
    /// Slot 0 of the buffer when `units` is empty.
    stale_first: u16,
}

impl TermBuffer {
    /// An attribute's first buffer: all zeros.
    pub(crate) const fn new() -> Self {
        Self {
            units: Vec::new(),
            stale_first: 0,
        }
    }

    /// `buffer()[0]`: the term's first unit, or what an earlier term left.
    pub(crate) fn buffer_first(&self) -> u16 {
        self.units.first().copied().unwrap_or(self.stale_first)
    }
}

impl std::ops::Deref for TermBuffer {
    type Target = Vec<u16>;

    fn deref(&self) -> &Vec<u16> {
        &self.units
    }
}

impl std::ops::DerefMut for TermBuffer {
    fn deref_mut(&mut self) -> &mut Vec<u16> {
        if let Some(&first) = self.units.first() {
            self.stale_first = first;
        }
        &mut self.units
    }
}

impl PartialEq for TermBuffer {
    fn eq(&self, other: &Self) -> bool {
        self.units == other.units
    }
}

impl Eq for TermBuffer {}

/// Every attribute a component of the ported chains reads or writes.
///
/// Lucene adds attributes lazily, but the consumer Oak runs (the indexer)
/// and every chain end up with all of these present, and a present
/// attribute's value is all that is observable — so they are fields.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Attributes {
    /// `CharTermAttribute`: the term's UTF-16 code units.
    pub(crate) term: TermBuffer,
    /// `PositionIncrementAttribute`.
    pub(crate) position_increment: i32,
    /// `PositionLengthAttribute`.
    pub(crate) position_length: i32,
    /// `OffsetAttribute.startOffset()`.
    pub(crate) start_offset: i32,
    /// `OffsetAttribute.endOffset()`.
    pub(crate) end_offset: i32,
    /// `TypeAttribute`.
    pub(crate) token_type: String,
    /// `FlagsAttribute`.
    pub(crate) flags: i32,
    /// `KeywordAttribute`.
    pub(crate) keyword: bool,
    /// `PayloadAttribute`; `None` is Java's `null`.
    pub(crate) payload: Option<Vec<u8>>,
}

impl Default for Attributes {
    fn default() -> Self {
        Self {
            term: TermBuffer::new(),
            position_increment: 1,
            position_length: 1,
            start_offset: 0,
            end_offset: 0,
            token_type: DEFAULT_TYPE.to_owned(),
            flags: 0,
            keyword: false,
            payload: None,
        }
    }
}

impl Attributes {
    /// `AttributeSource.clearAttributes()`: every attribute's `clear()`.
    pub(crate) fn clear(&mut self) {
        self.term.clear();
        self.position_increment = 1;
        self.position_length = 1;
        self.start_offset = 0;
        self.end_offset = 0;
        if self.token_type != DEFAULT_TYPE {
            DEFAULT_TYPE.clone_into(&mut self.token_type);
        }
        self.flags = 0;
        self.keyword = false;
        self.payload = None;
    }

    /// `AttributeSource.restoreState(state)`: every attribute takes the
    /// state's value, and the term is copied into this attribute's buffer
    /// (`copyBuffer`), so an empty term leaves the buffer as it was.
    pub(crate) fn restore(&mut self, state: Self) {
        let first = self.term.buffer_first();
        *self = state;
        if self.term.units.is_empty() {
            self.term.stale_first = first;
        }
    }

    /// `OffsetAttribute.setOffset`, which refuses a negative start or an
    /// end before the start.
    pub(crate) fn set_offset(&mut self, start_offset: i32, end_offset: i32) -> AnalysisResult<()> {
        if start_offset < 0 || end_offset < start_offset {
            return Err(JavaException::illegal_argument(format!(
                "startOffset must be non-negative, and endOffset must be >= startOffset, startOffset={start_offset},endOffset={end_offset}"
            ))
            .into());
        }
        self.start_offset = start_offset;
        self.end_offset = end_offset;
        Ok(())
    }

    /// `PositionIncrementAttribute.setPositionIncrement`, which refuses a
    /// negative increment.
    pub(crate) fn set_position_increment(&mut self, increment: i32) -> AnalysisResult<()> {
        if increment < 0 {
            return Err(JavaException::illegal_argument(format!(
                "Increment must be zero or greater: got {increment}"
            ))
            .into());
        }
        self.position_increment = increment;
        Ok(())
    }

    /// `PositionLengthAttribute.setPositionLength`, which refuses a length
    /// below one.
    pub(crate) fn set_position_length(&mut self, length: i32) -> AnalysisResult<()> {
        if length < 1 {
            return Err(JavaException::illegal_argument(format!(
                "Position length must be 1 or greater: got {length}"
            ))
            .into());
        }
        self.position_length = length;
        Ok(())
    }

    /// `TypeAttribute.setType`.
    pub(crate) fn set_type(&mut self, token_type: &str) {
        if self.token_type != token_type {
            token_type.clone_into(&mut self.token_type);
        }
    }
}

/// Lucene's `TokenStream`, the four calls of its consuming workflow and the
/// reader hand-over a `Tokenizer` adds.
pub(crate) trait TokenStream {
    /// `incrementToken()`: the next token into `attributes`, or `false`.
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool>;

    /// `reset()`.
    fn reset(&mut self) -> AnalysisResult<()>;

    /// `end()`: the end-of-stream state into `attributes`.
    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()>;

    /// `close()`.
    fn close(&mut self) -> AnalysisResult<()>;

    /// `Tokenizer.setReader`, reached through the filters above the
    /// tokenizer the way `TokenStreamComponents.setReader` reaches it.
    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()>;
}

/// `TokenStream.end()`'s own body: clear, then a zero increment.
pub(crate) fn default_end(attributes: &mut Attributes) {
    attributes.clear();
    attributes.position_increment = 0;
}

/// The reader a `Tokenizer` holds, with Lucene's `ILLEGAL_STATE_READER`
/// as `None`: a tokenizer read before `reset()` or after `close()` throws.
#[derive(Default)]
pub(crate) struct TokenizerInput {
    input: Option<Box<dyn CharStream>>,
    pending: Option<Box<dyn CharStream>>,
}

/// `ILLEGAL_STATE_READER`'s message.
const CONTRACT_VIOLATION: &str = "TokenStream contract violation: reset()/close() call missing, reset() called multiple times, or subclass does not call super.reset(). Please see Javadocs of TokenStream class for more information about the correct consuming workflow.";

impl TokenizerInput {
    /// `Tokenizer.setReader`.
    pub(crate) fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        if self.input.is_some() {
            return Err(JavaException::illegal_state(
                "TokenStream contract violation: close() call missing",
            )
            .into());
        }
        self.pending = Some(reader);
        Ok(())
    }

    /// `Tokenizer.reset()`: the pending reader becomes the input.
    pub(crate) fn reset(&mut self) {
        self.input = self.pending.take();
    }

    /// `Tokenizer.close()`.
    pub(crate) fn close(&mut self) -> AnalysisResult<()> {
        let closing = self.input.take();
        self.pending = None;
        if let Some(mut reader) = closing {
            reader.close()?;
        }
        Ok(())
    }

    /// `input.read(buffer, 0, buffer.len())`; `None` is Java's `-1`.
    pub(crate) fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        match self.input.as_mut() {
            Some(reader) => reader.read(buffer),
            None => Err(JavaException::illegal_state(CONTRACT_VIOLATION).into()),
        }
    }

    /// `Tokenizer.correctOffset`.
    pub(crate) fn correct_offset(&self, offset: i32) -> i32 {
        self.input
            .as_ref()
            .map_or(offset, |reader| reader.correct_offset(offset))
    }

    /// The reader itself, for the scanners that drive it directly.
    pub(crate) fn reader(&mut self) -> AnalysisResult<&mut dyn CharStream> {
        match self.input.as_mut() {
            Some(reader) => Ok(reader.as_mut()),
            None => Err(JavaException::illegal_state(CONTRACT_VIOLATION).into()),
        }
    }

    /// `CharacterUtils.readFully`: reads until `buffer` is full or the input
    /// ends, and returns how much it read.
    pub(crate) fn read_fully(&mut self, buffer: &mut [u16]) -> AnalysisResult<usize> {
        let mut read = 0;
        while read < buffer.len() {
            match self.read(&mut buffer[read..])? {
                Some(count) => read += count,
                None => break,
            }
        }
        Ok(read)
    }
}

/// The token filter boilerplate: every call but `incrementToken()` goes to
/// the stage below unchanged, as `TokenFilter` does.
macro_rules! delegate_to_input {
    () => {
        fn reset(&mut self) -> $crate::index::lucene::analysis::custom::error::AnalysisResult<()> {
            self.input.reset()
        }

        fn end(
            &mut self,
            attributes: &mut $crate::index::lucene::analysis::custom::stream::Attributes,
        ) -> $crate::index::lucene::analysis::custom::error::AnalysisResult<()> {
            self.input.end(attributes)
        }

        fn close(&mut self) -> $crate::index::lucene::analysis::custom::error::AnalysisResult<()> {
            self.input.close()
        }

        fn set_reader(
            &mut self,
            reader: Box<dyn $crate::index::lucene::analysis::custom::reader::CharStream>,
        ) -> $crate::index::lucene::analysis::custom::error::AnalysisResult<()> {
            self.input.set_reader(reader)
        }
    };
}

/// Everything but `reset()` delegated, for filters with state to clear.
macro_rules! delegate_to_input_except_reset {
    () => {
        fn end(
            &mut self,
            attributes: &mut $crate::index::lucene::analysis::custom::stream::Attributes,
        ) -> $crate::index::lucene::analysis::custom::error::AnalysisResult<()> {
            self.input.end(attributes)
        }

        fn close(&mut self) -> $crate::index::lucene::analysis::custom::error::AnalysisResult<()> {
            self.input.close()
        }

        fn set_reader(
            &mut self,
            reader: Box<dyn $crate::index::lucene::analysis::custom::reader::CharStream>,
        ) -> $crate::index::lucene::analysis::custom::error::AnalysisResult<()> {
            self.input.set_reader(reader)
        }
    };
}

pub(crate) use delegate_to_input;
pub(crate) use delegate_to_input_except_reset;
