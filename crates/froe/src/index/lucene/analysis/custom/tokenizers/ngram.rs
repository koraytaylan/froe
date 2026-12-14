//! The n-gram tokenizers: `NGramTokenizer` and `EdgeNGramTokenizer` from
//! 4.4 on, `Lucene43NGramTokenizer` and `Lucene43EdgeNGramTokenizer`
//! before (`analysis/ngram/` of Lucene 4.7.2).
//!
//! The 4.4 tokenizers stream the input through a code point buffer of
//! `2 * maxGram + 1024`; the older ones read at most 1024 units (the edge
//! one at most `maxGram` from the front), trim them with `String.trim`,
//! and count offsets in the trimmed text.

use super::super::arguments::Arguments;
use super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::factory::TokenizerFactory;
use super::super::java::trim;
use super::super::jdk_character::{char_count, code_point_at, write_code_point};
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream, TokenizerInput, default_end};
use super::super::version::Version;
use super::CharacterBuffer;

/// Buffers past this many units are left to the JVM's heap, which the
/// port cannot know.
const LARGEST_BUFFER: i32 = 1 << 24;

/// The size checks every n-gram class makes, in their order.
pub(crate) fn check_gram_sizes(min_gram: i32, max_gram: i32) -> Result<(), JavaException> {
    if min_gram < 1 {
        return Err(JavaException::illegal_argument(
            "minGram must be greater than zero",
        ));
    }
    if min_gram > max_gram {
        return Err(JavaException::illegal_argument(
            "minGram must not be greater than maxGram",
        ));
    }
    Ok(())
}

/// `NGramTokenizer`, `edges_only` for `EdgeNGramTokenizer`.
///
/// `isTokenChar` is always true for both, so `lastNonTokenChar` only ever
/// moves when the buffer shifts: an edge n-gram starts at the input's
/// first code point or nowhere.
pub(crate) struct NGramTokenizer {
    input: TokenizerInput,
    characters: CharacterBuffer,
    buffer: Vec<u32>,
    buffer_start: i64,
    buffer_end: i64,
    offset: i32,
    gram_size: i64,
    min_gram: i64,
    max_gram: i64,
    exhausted: bool,
    last_non_token_char: i64,
    edges_only: bool,
}

impl NGramTokenizer {
    /// The constructor's checks and buffers.
    pub(crate) fn new(
        version: Version,
        min_gram: i32,
        max_gram: i32,
        edges_only: bool,
    ) -> AnalysisResult<Self> {
        if !version.on_or_after(Version::Lucene44) {
            return Err(JavaException::illegal_argument(
                "This class only works with Lucene 4.4+. To emulate the old (broken) behavior of NGramTokenizer, use Lucene43NGramTokenizer/Lucene43EdgeNGramTokenizer",
            )
            .into());
        }
        check_gram_sizes(min_gram, max_gram)?;
        let wrapped_size = max_gram.wrapping_mul(2).wrapping_add(1024);
        if wrapped_size < 2 {
            return Err(JavaException::illegal_argument("buffersize must be >= 2").into());
        }
        let size = i64::from(max_gram) * 2 + 1024;
        if size > i64::from(LARGEST_BUFFER) {
            return Err(AnalysisError::Unsupported(format!(
                "an n-gram buffer of {size} units depends on the JVM's heap"
            )));
        }
        let length = usize::try_from(size).map_err(|_| {
            AnalysisError::Unsupported(format!(
                "an n-gram buffer of {size} units depends on the JVM's heap"
            ))
        })?;
        Ok(Self {
            input: TokenizerInput::default(),
            characters: CharacterBuffer::new(length, version),
            buffer: vec![0; length],
            buffer_start: 0,
            buffer_end: 0,
            offset: 0,
            gram_size: 0,
            min_gram: i64::from(min_gram),
            max_gram: i64::from(max_gram),
            exhausted: false,
            last_non_token_char: 0,
            edges_only,
        })
    }

    /// The refill at the top of the loop: shift what is left to the front,
    /// then fill the rest.
    fn refill(&mut self) -> AnalysisResult<()> {
        let start = self.buffer_start as usize;
        let end = self.buffer_end as usize;
        self.buffer.copy_within(start..end, 0);
        self.buffer_end -= self.buffer_start;
        self.last_non_token_char -= self.buffer_start;
        self.buffer_start = 0;
        let limit = self.buffer.len() - self.buffer_end as usize;
        self.exhausted = !self.characters.fill_limited(&mut self.input, limit)?;
        let units = self.characters.units();
        let mut at = 0;
        let mut written = self.buffer_end as usize;
        while at < units.len() {
            let point = code_point_at(units, at, units.len());
            self.buffer[written] = point;
            written += 1;
            at += char_count(point);
        }
        self.buffer_end = written as i64;
        Ok(())
    }

    /// `consume()`.
    fn consume(&mut self) {
        let point = self.buffer[self.buffer_start as usize];
        self.offset += char_count(point) as i32;
        self.buffer_start += 1;
    }
}

impl TokenStream for NGramTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        loop {
            if self.buffer_start >= self.buffer_end - self.max_gram - 1 && !self.exhausted {
                self.refill()?;
            }
            if self.gram_size > self.max_gram
                || self.buffer_start + self.gram_size > self.buffer_end
            {
                if self.buffer_start + 1 + self.min_gram > self.buffer_end {
                    return Ok(false);
                }
                self.consume();
                self.gram_size = self.min_gram;
            }
            if self.edges_only && self.last_non_token_char != self.buffer_start - 1 {
                self.consume();
                self.gram_size = self.min_gram;
                continue;
            }
            let start = self.buffer_start as usize;
            let points = &self.buffer[start..start + self.gram_size as usize];
            attributes.term.clear();
            for &point in points {
                let mut units = [0u16; 2];
                let count = write_code_point(&mut units, 0, point);
                attributes.term.extend_from_slice(&units[..count]);
            }
            let length = attributes.term.len() as i32;
            attributes.position_increment = 1;
            attributes.position_length = 1;
            let corrected_start = self.input.correct_offset(self.offset);
            let corrected_end = self.input.correct_offset(self.offset + length);
            attributes.set_offset(corrected_start, corrected_end)?;
            self.gram_size += 1;
            return Ok(true);
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.buffer_start = self.buffer.len() as i64;
        self.buffer_end = self.buffer_start;
        self.last_non_token_char = self.buffer_start - 1;
        self.offset = 0;
        self.gram_size = self.min_gram;
        self.exhausted = false;
        self.characters.reset();
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        default_end(attributes);
        let mut end_offset = self.offset;
        for &point in &self.buffer[self.buffer_start as usize..self.buffer_end as usize] {
            end_offset += char_count(point) as i32;
        }
        let end_offset = self.input.correct_offset(end_offset);
        attributes.set_offset(end_offset, end_offset)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

/// `Lucene43NGramTokenizer`.
pub(crate) struct Lucene43NGramTokenizer {
    input: TokenizerInput,
    min_gram: i32,
    max_gram: i32,
    gram_size: i32,
    position: i32,
    characters_read: i32,
    text: Vec<u16>,
    started: bool,
}

/// Reads into `buffer` from `filled` until it is full or the input ends;
/// whether the input ended.
fn read_into(
    input: &mut TokenizerInput,
    buffer: &mut [u16],
    filled: &mut usize,
) -> AnalysisResult<bool> {
    while *filled < buffer.len() {
        match input.read(&mut buffer[*filled..])? {
            Some(count) => *filled += count,
            None => return Ok(true),
        }
    }
    Ok(false)
}

/// Reads and counts the rest of the input in 1024-unit reads.
fn read_rest(input: &mut TokenizerInput) -> AnalysisResult<i32> {
    let mut throwaway = [0u16; 1024];
    let mut count = 0i32;
    while let Some(read) = input.read(&mut throwaway)? {
        count = count.wrapping_add(read as i32);
    }
    Ok(count)
}

impl Lucene43NGramTokenizer {
    fn new(min_gram: i32, max_gram: i32) -> Result<Self, JavaException> {
        check_gram_sizes(min_gram, max_gram)?;
        Ok(Self {
            input: TokenizerInput::default(),
            min_gram,
            max_gram,
            gram_size: 0,
            position: 0,
            characters_read: 0,
            text: Vec::new(),
            started: false,
        })
    }

    /// The first call's read: up to 1024 units, trimmed, then the rest
    /// counted.
    fn start(&mut self) -> AnalysisResult<()> {
        self.started = true;
        self.gram_size = self.min_gram;
        let mut chars = [0u16; 1024];
        let mut filled = 0;
        read_into(&mut self.input, &mut chars, &mut filled)?;
        self.characters_read = filled as i32;
        self.text = trim(&chars[..filled]).to_vec();
        if filled == chars.len() {
            self.characters_read = self
                .characters_read
                .wrapping_add(read_rest(&mut self.input)?);
        }
        Ok(())
    }
}

impl TokenStream for Lucene43NGramTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        if !self.started {
            self.start()?;
            if self.text.is_empty() {
                return Ok(false);
            }
        }
        let length = self.text.len() as i32;
        if i64::from(self.position) + i64::from(self.gram_size) > i64::from(length) {
            self.position = 0;
            if self.gram_size >= self.max_gram {
                return Ok(false);
            }
            self.gram_size += 1;
            if i64::from(self.position) + i64::from(self.gram_size) > i64::from(length) {
                return Ok(false);
            }
        }
        let old = self.position;
        self.position += 1;
        attributes.term.clear();
        attributes
            .term
            .extend_from_slice(&self.text[old as usize..(old + self.gram_size) as usize]);
        let start = self.input.correct_offset(old);
        let end = self.input.correct_offset(old + self.gram_size);
        attributes.set_offset(start, end)?;
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.started = false;
        self.position = 0;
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

/// `Lucene43EdgeNGramTokenizer`, only built for match versions before 4.4.
pub(crate) struct Lucene43EdgeNGramTokenizer {
    input: TokenizerInput,
    min_gram: i32,
    max_gram: i32,
    front: bool,
    gram_size: i32,
    characters_read: i32,
    text: Vec<u16>,
    started: bool,
}

impl Lucene43EdgeNGramTokenizer {
    fn new(side: &str, min_gram: i32, max_gram: i32) -> Result<Self, JavaException> {
        let front = match side {
            "front" => true,
            "back" => false,
            _ => {
                return Err(JavaException::illegal_argument(
                    "sideLabel must be either front or back",
                ));
            }
        };
        check_gram_sizes(min_gram, max_gram)?;
        Ok(Self {
            input: TokenizerInput::default(),
            min_gram,
            max_gram: max_gram.min(1024),
            front,
            gram_size: 0,
            characters_read: 0,
            text: Vec::new(),
            started: false,
        })
    }

    /// The first call's read: `maxGram` units from the front, 1024 from the
    /// back, trimmed, then the rest counted.
    fn start(&mut self) -> AnalysisResult<()> {
        self.started = true;
        self.gram_size = self.min_gram;
        let limit = if self.front { self.max_gram } else { 1024 };
        let mut chars = vec![0u16; limit as usize];
        let mut filled = 0;
        let exhausted = read_into(&mut self.input, &mut chars, &mut filled)?;
        self.characters_read = filled as i32;
        self.text = trim(&chars[..filled]).to_vec();
        if !exhausted {
            self.characters_read = self
                .characters_read
                .wrapping_add(read_rest(&mut self.input)?);
        }
        Ok(())
    }
}

impl TokenStream for Lucene43EdgeNGramTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        attributes.clear();
        if self.started {
            attributes.position_increment = 0;
        } else {
            self.start()?;
            if self.text.is_empty() {
                return Ok(false);
            }
            attributes.position_increment = 1;
        }
        let length = self.text.len() as i32;
        if self.gram_size > length || self.gram_size > self.max_gram {
            return Ok(false);
        }
        let start = if self.front {
            0
        } else {
            length - self.gram_size
        };
        let end = start + self.gram_size;
        attributes.term.clear();
        attributes
            .term
            .extend_from_slice(&self.text[start as usize..end as usize]);
        let corrected_start = self.input.correct_offset(start);
        let corrected_end = self.input.correct_offset(end);
        attributes.set_offset(corrected_start, corrected_end)?;
        self.gram_size += 1;
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.started = false;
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

/// `NGramTokenizerFactory` and `EdgeNGramTokenizerFactory`; `side` is
/// only read by the edge one.
pub(crate) struct NGramTokenizerFactory {
    version: Version,
    min_gram: i32,
    max_gram: i32,
    side: Option<String>,
}

impl NGramTokenizerFactory {
    /// `NGramTokenizerFactory(args)`.
    pub(crate) fn construct_ngram(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        let min_gram = arguments.get_int("minGramSize", 1)?;
        let max_gram = arguments.get_int("maxGramSize", 2)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            min_gram,
            max_gram,
            side: None,
        }))
    }

    /// `EdgeNGramTokenizerFactory(args)`.
    pub(crate) fn construct_edge(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        let min_gram = arguments.get_int("minGramSize", 1)?;
        let max_gram = arguments.get_int("maxGramSize", 1)?;
        let side = arguments.get_or("side", "front");
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            min_gram,
            max_gram,
            side: Some(side),
        }))
    }
}

impl TokenizerFactory for NGramTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        let modern = self.version.on_or_after(Version::Lucene44);
        Ok(match (&self.side, modern) {
            (None, true) => Box::new(NGramTokenizer::new(
                self.version,
                self.min_gram,
                self.max_gram,
                false,
            )?),
            (None, false) => Box::new(Lucene43NGramTokenizer::new(self.min_gram, self.max_gram)?),
            (Some(side), true) => {
                if side != "front" {
                    return Err(JavaException::illegal_argument(
                        "EdgeNGramTokenizer does not support backward n-grams as of Lucene 4.4",
                    )
                    .into());
                }
                Box::new(NGramTokenizer::new(
                    self.version,
                    self.min_gram,
                    self.max_gram,
                    true,
                )?)
            }
            (Some(side), false) => Box::new(Lucene43EdgeNGramTokenizer::new(
                side,
                self.min_gram,
                self.max_gram,
            )?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::reader::StringReader;
    use super::*;

    #[test]
    fn ngram_tokenizer_rejects_max_gram_i32_max_without_wrapping() {
        let result = NGramTokenizer::new(Version::Lucene47, 1, i32::MAX, false);
        assert!(matches!(result, Err(AnalysisError::Unsupported(_))));

        let edge_result = NGramTokenizer::new(Version::Lucene47, 1, i32::MAX, true);
        assert!(matches!(edge_result, Err(AnalysisError::Unsupported(_))));
    }

    #[test]
    fn lucene43_ngram_tokenizer_handles_max_gram_i32_max_without_panicking() {
        for min_gram in [1, i32::MAX] {
            let mut tokenizer =
                Lucene43NGramTokenizer::new(min_gram, i32::MAX).expect("valid gram sizes");
            tokenizer
                .set_reader(Box::new(StringReader::new("ab".encode_utf16().collect())))
                .expect("set reader");
            tokenizer.reset().expect("reset");
            let mut attrs = Attributes::default();
            let mut tokens = Vec::new();
            while tokenizer.increment_token(&mut attrs).expect("increment") {
                tokens.push(String::from_utf16_lossy(&attrs.term));
            }
            if min_gram == 1 {
                assert_eq!(tokens, vec!["a", "b", "ab"]);
            } else {
                assert_eq!(tokens, Vec::<String>::new());
            }
        }
    }
}
