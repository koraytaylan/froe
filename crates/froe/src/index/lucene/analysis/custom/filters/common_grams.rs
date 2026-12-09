//! `analysis/commongrams`: `CommonGramsFilter`, `CommonGramsQueryFilter`
//! and their factories.
//!
//! The index-time filter emits every token and, after a common word or
//! before one, a bigram of the two joined by `_` (type `gram`, increment 0,
//! length 2). The query-time filter keeps the bigrams and drops the
//! unigrams they cover.

use std::sync::Arc;

use super::super::arguments::{Arguments, equals_ignore_case};
use super::super::char_array_set::CharArraySet;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::resources::ResourceLoader;
use super::super::stream::{Attributes, TokenStream, delegate_to_input_except_reset};
use super::super::version::Version;
use super::super::word_lists::{ENGLISH_STOP_WORDS, get_snowball_word_set, get_word_set, set_of};

/// `CommonGramsFilter.GRAM_TYPE`.
const GRAM_TYPE: &str = "gram";

/// `CommonGramsFilter.SEPARATOR`.
const SEPARATOR: u16 = b'_' as u16;

/// `CommonGramsFilter`.
pub(crate) struct CommonGramsFilter {
    input: Box<dyn TokenStream>,
    common_words: Option<Arc<CharArraySet>>,
    buffer: Vec<u16>,
    last_start_offset: i32,
    last_was_common: bool,
    saved_state: Option<Attributes>,
}

impl CommonGramsFilter {
    /// The Java constructor.
    pub(crate) fn new(
        input: Box<dyn TokenStream>,
        common_words: Option<Arc<CharArraySet>>,
    ) -> Self {
        Self {
            input,
            common_words,
            buffer: Vec::new(),
            last_start_offset: 0,
            last_was_common: false,
            saved_state: None,
        }
    }

    /// `isCommon()`: a `null` set holds nothing.
    fn is_common(&self, attributes: &Attributes) -> bool {
        self.common_words
            .as_ref()
            .is_some_and(|words| words.contains(&attributes.term))
    }

    /// `saveTermBuffer()`.
    fn save_term_buffer(&mut self, attributes: &Attributes) {
        self.buffer.clear();
        self.buffer.extend_from_slice(&attributes.term);
        self.buffer.push(SEPARATOR);
        self.last_start_offset = attributes.start_offset;
        self.last_was_common = self.is_common(attributes);
    }

    /// `gramToken()`: the buffered word, `_` and this one, over both.
    fn gram_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        self.buffer.extend_from_slice(&attributes.term);
        let end_offset = attributes.end_offset;
        attributes.clear();
        (*attributes.term).clone_from(&self.buffer);
        attributes.set_position_increment(0)?;
        attributes.set_position_length(2)?;
        attributes.set_offset(self.last_start_offset, end_offset)?;
        attributes.set_type(GRAM_TYPE);
        self.buffer.clear();
        Ok(())
    }
}

impl TokenStream for CommonGramsFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if let Some(state) = self.saved_state.take() {
            attributes.restore(state);
            self.save_term_buffer(attributes);
            return Ok(true);
        }
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        if self.last_was_common || (self.is_common(attributes) && !self.buffer.is_empty()) {
            self.saved_state = Some(attributes.clone());
            self.gram_token(attributes)?;
            return Ok(true);
        }
        self.save_term_buffer(attributes);
        Ok(true)
    }

    /// `reset()`.
    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.last_was_common = false;
        self.saved_state = None;
        self.buffer.clear();
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `CommonGramsQueryFilter`.
pub(crate) struct CommonGramsQueryFilter {
    input: Box<dyn TokenStream>,
    previous: Option<Attributes>,
    previous_type: Option<String>,
    exhausted: bool,
}

impl CommonGramsQueryFilter {
    /// The Java constructor.
    pub(crate) fn new(input: Box<dyn TokenStream>) -> Self {
        Self {
            input,
            previous: None,
            previous_type: None,
            exhausted: false,
        }
    }
}

/// `isGramType()`.
fn is_gram_type(attributes: &Attributes) -> bool {
    attributes.token_type == GRAM_TYPE
}

impl TokenStream for CommonGramsQueryFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        while !self.exhausted && self.input.increment_token(attributes)? {
            let current = attributes.clone();
            if self.previous.is_some() && !is_gram_type(attributes) {
                if let Some(previous) = self.previous.replace(current) {
                    attributes.restore(previous);
                }
                self.previous_type = Some(attributes.token_type.clone());
                if is_gram_type(attributes) {
                    attributes.set_position_increment(1)?;
                }
                return Ok(true);
            }
            self.previous = Some(current);
        }
        self.exhausted = true;
        let Some(previous) = self.previous.take() else {
            return Ok(false);
        };
        if self.previous_type.as_deref() == Some(GRAM_TYPE) {
            self.previous = Some(previous);
            return Ok(false);
        }
        attributes.restore(previous);
        if is_gram_type(attributes) {
            attributes.set_position_increment(1)?;
        }
        Ok(true)
    }

    /// `reset()`.
    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.previous = None;
        self.previous_type = None;
        self.exhausted = false;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `CommonGramsFilterFactory`, and `CommonGramsQueryFilterFactory`, which
/// extends it to wrap the filter in the query-time one.
pub(crate) struct CommonGramsFilterFactory {
    version: Version,
    files: Option<String>,
    format: Option<String>,
    ignore_case: bool,
    query: bool,
    common_words: Option<Arc<CharArraySet>>,
}

impl CommonGramsFilterFactory {
    /// The Java constructor.
    fn new(
        arguments: &mut Arguments,
        version: Version,
        query: bool,
    ) -> Result<Self, JavaException> {
        let files = arguments.get("words");
        let format = arguments.get("format");
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        arguments.ensure_consumed()?;
        Ok(Self {
            version,
            files,
            format,
            ignore_case,
            query,
            common_words: None,
        })
    }

    /// The factory's `(Map<String,String>)` constructor.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Ok(Box::new(Self::new(arguments, version, false)?))
    }

    /// `CommonGramsQueryFilterFactory`'s constructor.
    pub(crate) fn construct_query(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Ok(Box::new(Self::new(arguments, version, true)?))
    }
}

impl TokenFilterFactory for CommonGramsFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let grams = CommonGramsFilter::new(input, self.common_words.clone());
        if self.query {
            Ok(Box::new(CommonGramsQueryFilter::new(Box::new(grams))))
        } else {
            Ok(Box::new(grams))
        }
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        let words = match (&self.files, &self.format) {
            (Some(files), Some(format)) if equals_ignore_case("snowball", format) => {
                get_snowball_word_set(loader, self.version, files, self.ignore_case)?
            }
            (Some(files), _) => get_word_set(loader, self.version, files, self.ignore_case)?,
            // `StopAnalyzer.ENGLISH_STOP_WORDS_SET`, case-sensitive whatever
            // `ignoreCase` says.
            (None, _) => Some(set_of(Version::LuceneCurrent, &ENGLISH_STOP_WORDS, false)),
        };
        self.common_words = words.map(Arc::new);
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}
