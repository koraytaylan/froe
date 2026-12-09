//! `WordDelimiterFilter`: splits terms into subwords and catenations.

use std::sync::Arc;

use super::super::super::char_array_set::CharArraySet;
use super::super::super::error::AnalysisResult;
use super::super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::iterator::{DONE, WordDelimiterIterator, is_alpha, is_digit};

/// `WordDelimiterFilter.GENERATE_WORD_PARTS`.
pub(crate) const GENERATE_WORD_PARTS: i32 = 1;
/// `WordDelimiterFilter.GENERATE_NUMBER_PARTS`.
pub(crate) const GENERATE_NUMBER_PARTS: i32 = 2;
/// `WordDelimiterFilter.CATENATE_WORDS`.
pub(crate) const CATENATE_WORDS: i32 = 4;
/// `WordDelimiterFilter.CATENATE_NUMBERS`.
pub(crate) const CATENATE_NUMBERS: i32 = 8;
/// `WordDelimiterFilter.CATENATE_ALL`.
pub(crate) const CATENATE_ALL: i32 = 16;
/// `WordDelimiterFilter.PRESERVE_ORIGINAL`.
pub(crate) const PRESERVE_ORIGINAL: i32 = 32;
/// `WordDelimiterFilter.SPLIT_ON_CASE_CHANGE`.
pub(crate) const SPLIT_ON_CASE_CHANGE: i32 = 64;
/// `WordDelimiterFilter.SPLIT_ON_NUMERICS`.
pub(crate) const SPLIT_ON_NUMERICS: i32 = 128;
/// `WordDelimiterFilter.STEM_ENGLISH_POSSESSIVE`.
pub(crate) const STEM_ENGLISH_POSSESSIVE: i32 = 256;

/// `WordDelimiterConcatenation`: subwords joined into one token.
#[derive(Default)]
struct Concatenation {
    buffer: Vec<u16>,
    start_offset: i32,
    end_offset: i32,
    word_type: u8,
    subword_count: i32,
}

impl Concatenation {
    fn append(&mut self, text: &[u16]) {
        self.buffer.extend_from_slice(text);
        self.subword_count += 1;
    }

    fn is_empty(&self) -> bool {
        self.buffer.is_empty()
    }

    fn clear(&mut self) {
        self.buffer.clear();
        self.start_offset = 0;
        self.end_offset = 0;
        self.word_type = 0;
        self.subword_count = 0;
    }
}

/// Which of the two concatenations an operation addresses.
#[derive(Clone, Copy)]
enum Which {
    Words,
    All,
}

/// `WordDelimiterFilter`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors the Java filter's fields one to one"
)]
pub(crate) struct WordDelimiterFilter {
    input: Box<dyn TokenStream>,
    protected_words: Option<Arc<CharArraySet>>,
    flags: i32,
    iterator: WordDelimiterIterator,
    concatenation: Concatenation,
    last_concatenation_count: i32,
    concatenation_all: Concatenation,
    accumulated_position_increment: i32,
    saved_start_offset: i32,
    saved_end_offset: i32,
    saved_type: String,
    has_saved_state: bool,
    has_illegal_offsets: bool,
    has_output_token: bool,
    has_output_following_original: bool,
}

impl WordDelimiterFilter {
    /// The filter over `input` with a character type `table`.
    pub(crate) fn new(
        input: Box<dyn TokenStream>,
        table: Arc<Vec<u8>>,
        flags: i32,
        protected_words: Option<Arc<CharArraySet>>,
    ) -> Self {
        let has = |flag: i32| flags & flag != 0;
        let iterator = WordDelimiterIterator::new(
            table,
            has(SPLIT_ON_CASE_CHANGE),
            has(SPLIT_ON_NUMERICS),
            has(STEM_ENGLISH_POSSESSIVE),
        );
        Self {
            input,
            protected_words,
            flags,
            iterator,
            concatenation: Concatenation::default(),
            last_concatenation_count: 0,
            concatenation_all: Concatenation::default(),
            accumulated_position_increment: 0,
            saved_start_offset: 0,
            saved_end_offset: 0,
            saved_type: String::new(),
            has_saved_state: false,
            has_illegal_offsets: false,
            has_output_token: false,
            has_output_following_original: false,
        }
    }

    const fn has(&self, flag: i32) -> bool {
        self.flags & flag != 0
    }

    /// The unsaved half of `incrementToken`: reads the next term and
    /// returns `Some` when it settles the call, `None` to go on splitting.
    fn next_input(&mut self, attributes: &mut Attributes) -> AnalysisResult<Option<bool>> {
        if !self.input.increment_token(attributes)? {
            return Ok(Some(false));
        }
        let term_length = i32::try_from(attributes.term.len()).unwrap_or(i32::MAX);
        self.accumulated_position_increment += attributes.position_increment;
        self.iterator.set_text(attributes.term.to_vec());
        self.iterator.next();
        let protected = self
            .protected_words
            .as_ref()
            .is_some_and(|words| words.contains(&attributes.term));
        if (self.iterator.current == 0 && self.iterator.end == term_length) || protected {
            attributes.set_position_increment(self.accumulated_position_increment)?;
            self.accumulated_position_increment = 0;
            return Ok(Some(true));
        }
        if self.iterator.end == DONE && !self.has(PRESERVE_ORIGINAL) {
            if attributes.position_increment == 1 {
                self.accumulated_position_increment -= 1;
            }
            return Ok(None);
        }
        self.save_state(attributes);
        self.has_output_token = false;
        self.has_output_following_original = !self.has(PRESERVE_ORIGINAL);
        self.last_concatenation_count = 0;
        if self.has(PRESERVE_ORIGINAL) {
            attributes.set_position_increment(self.accumulated_position_increment)?;
            self.accumulated_position_increment = 0;
            return Ok(Some(true));
        }
        Ok(None)
    }

    /// The saved half: the next subword or concatenation of the saved
    /// term, `Some(true)` when one was written.
    fn next_part(&mut self, attributes: &mut Attributes) -> AnalysisResult<Option<bool>> {
        if self.iterator.end == DONE {
            if !self.concatenation.is_empty()
                && self.flush_concatenation(Which::Words, attributes)?
            {
                return Ok(Some(true));
            }
            if !self.concatenation_all.is_empty() {
                if self.concatenation_all.subword_count > self.last_concatenation_count {
                    self.write_and_clear(Which::All, attributes)?;
                    return Ok(Some(true));
                }
                self.concatenation_all.clear();
            }
            self.has_saved_state = false;
            return Ok(None);
        }
        if self.iterator.is_single_word() {
            self.generate_part(true, attributes)?;
            self.iterator.next();
            return Ok(Some(true));
        }
        let word_type = self.iterator.word_type();
        if !self.concatenation.is_empty() && self.concatenation.word_type & word_type == 0 {
            if self.flush_concatenation(Which::Words, attributes)? {
                self.has_output_token = false;
                return Ok(Some(true));
            }
            self.has_output_token = false;
        }
        if self.should_concatenate(word_type) {
            if self.concatenation.is_empty() {
                self.concatenation.word_type = word_type;
            }
            self.concatenate(Which::Words);
        }
        if self.has(CATENATE_ALL) {
            self.concatenate(Which::All);
        }
        if self.should_generate_parts(word_type) {
            self.generate_part(false, attributes)?;
            self.iterator.next();
            return Ok(Some(true));
        }
        self.iterator.next();
        Ok(None)
    }

    fn save_state(&mut self, attributes: &Attributes) {
        self.saved_start_offset = attributes.start_offset;
        self.saved_end_offset = attributes.end_offset;
        let length = i64::try_from(attributes.term.len()).unwrap_or(i64::MAX);
        self.has_illegal_offsets =
            i64::from(self.saved_end_offset) - i64::from(self.saved_start_offset) != length;
        self.saved_type.clone_from(&attributes.token_type);
        self.has_saved_state = true;
    }

    fn concatenation_mut(&mut self, which: Which) -> &mut Concatenation {
        match which {
            Which::Words => &mut self.concatenation,
            Which::All => &mut self.concatenation_all,
        }
    }

    fn flush_concatenation(
        &mut self,
        which: Which,
        attributes: &mut Attributes,
    ) -> AnalysisResult<bool> {
        let (count, word_type) = {
            let concatenation = self.concatenation_mut(which);
            (concatenation.subword_count, concatenation.word_type)
        };
        self.last_concatenation_count = count;
        if count != 1 || !self.should_generate_parts(word_type) {
            self.write_and_clear(which, attributes)?;
            return Ok(true);
        }
        self.concatenation_mut(which).clear();
        Ok(false)
    }

    const fn should_concatenate(&self, word_type: u8) -> bool {
        (self.has(CATENATE_WORDS) && is_alpha(word_type))
            || (self.has(CATENATE_NUMBERS) && is_digit(word_type))
    }

    const fn should_generate_parts(&self, word_type: u8) -> bool {
        (self.has(GENERATE_WORD_PARTS) && is_alpha(word_type))
            || (self.has(GENERATE_NUMBER_PARTS) && is_digit(word_type))
    }

    fn subword(&self) -> &[u16] {
        let current = usize::try_from(self.iterator.current).unwrap_or_default();
        let end = usize::try_from(self.iterator.end).unwrap_or_default();
        &self.iterator.text[current..end]
    }

    fn concatenate(&mut self, which: Which) {
        let start = self.saved_start_offset + self.iterator.current;
        let end = self.saved_start_offset + self.iterator.end;
        let text = self.subword().to_vec();
        let concatenation = self.concatenation_mut(which);
        if concatenation.is_empty() {
            concatenation.start_offset = start;
        }
        concatenation.append(&text);
        concatenation.end_offset = end;
    }

    fn generate_part(
        &mut self,
        is_single_word: bool,
        attributes: &mut Attributes,
    ) -> AnalysisResult<()> {
        attributes.clear();
        attributes.term.extend_from_slice(self.subword());
        let start_offset = self.saved_start_offset + self.iterator.current;
        let end_offset = self.saved_start_offset + self.iterator.end;
        if self.has_illegal_offsets {
            if is_single_word && start_offset <= self.saved_end_offset {
                attributes.set_offset(start_offset, self.saved_end_offset)?;
            } else {
                attributes.set_offset(self.saved_start_offset, self.saved_end_offset)?;
            }
        } else {
            attributes.set_offset(start_offset, end_offset)?;
        }
        let increment = self.position(false);
        attributes.set_position_increment(increment)?;
        attributes.set_type(&self.saved_type);
        Ok(())
    }

    /// `WordDelimiterConcatenation.writeAndClear()`.
    fn write_and_clear(&mut self, which: Which, attributes: &mut Attributes) -> AnalysisResult<()> {
        attributes.clear();
        let (start, end) = {
            let concatenation = self.concatenation_mut(which);
            attributes.term.extend_from_slice(&concatenation.buffer);
            (concatenation.start_offset, concatenation.end_offset)
        };
        if self.has_illegal_offsets {
            attributes.set_offset(self.saved_start_offset, self.saved_end_offset)?;
        } else {
            attributes.set_offset(start, end)?;
        }
        let increment = self.position(true);
        attributes.set_position_increment(increment)?;
        attributes.set_type(&self.saved_type);
        self.accumulated_position_increment = 0;
        self.concatenation_mut(which).clear();
        Ok(())
    }

    fn position(&mut self, inject: bool) -> i32 {
        let increment = self.accumulated_position_increment;
        if self.has_output_token {
            self.accumulated_position_increment = 0;
            return if inject { 0 } else { increment.max(1) };
        }
        self.has_output_token = true;
        if !self.has_output_following_original {
            self.has_output_following_original = true;
            return 0;
        }
        self.accumulated_position_increment = 0;
        increment.max(1)
    }
}

impl TokenStream for WordDelimiterFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        loop {
            if !self.has_saved_state {
                if let Some(result) = self.next_input(attributes)? {
                    return Ok(result);
                }
                if !self.has_saved_state {
                    continue;
                }
            }
            if let Some(result) = self.next_part(attributes)? {
                return Ok(result);
            }
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.has_saved_state = false;
        self.concatenation.clear();
        self.concatenation_all.clear();
        self.accumulated_position_increment = 0;
        Ok(())
    }

    delegate_to_input_except_reset!();
}
