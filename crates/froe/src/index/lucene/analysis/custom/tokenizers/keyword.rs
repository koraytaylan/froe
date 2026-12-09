//! `KeywordTokenizer`: the whole input as one token.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenizerFactory;
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::version::Version;

/// `KeywordTokenizer.DEFAULT_BUFFER_SIZE`, which only sizes the first read:
/// the tokenizer reads to the end before it corrects any offset, so the
/// read sizes never show.
const DEFAULT_BUFFER_SIZE: usize = 256;

/// `KeywordTokenizer`.
#[derive(Default)]
pub(crate) struct KeywordTokenizer {
    input: TokenizerInput,
    done: bool,
    final_offset: i32,
}

/// Reads a tokenizer's whole input, growing the buffer as Java does.
pub(crate) fn read_all(input: &mut TokenizerInput, initial: usize) -> AnalysisResult<Vec<u16>> {
    let mut buffer = vec![0u16; initial.max(1)];
    let mut filled = 0;
    while let Some(count) = input.read(&mut buffer[filled..])? {
        filled += count;
        if filled == buffer.len() {
            buffer.resize(buffer.len() + 1 + buffer.len() / 8, 0);
        }
    }
    buffer.truncate(filled);
    Ok(buffer)
}

impl TokenStream for KeywordTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.done {
            return Ok(false);
        }
        attributes.clear();
        self.done = true;
        *attributes.term = read_all(&mut self.input, DEFAULT_BUFFER_SIZE)?;
        let length = attributes.term.len() as i32;
        self.final_offset = self.input.correct_offset(length);
        let start = self.input.correct_offset(0);
        attributes.set_offset(start, self.final_offset)?;
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.done = false;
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

/// `KeywordTokenizerFactory`.
pub(crate) struct KeywordTokenizerFactory;

impl KeywordTokenizerFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self))
    }
}

impl TokenizerFactory for KeywordTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(KeywordTokenizer::default()))
    }
}
