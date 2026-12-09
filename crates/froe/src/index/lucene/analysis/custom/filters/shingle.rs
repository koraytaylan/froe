//! `analysis/shingle`: `ShingleFilter` and its factory.
//!
//! The filter keeps a window of up to `maxShingleSize` input tokens and
//! walks a "circular sequence" of gram sizes over it: the unigram (when
//! wanted), then `minShingleSize` up to `maxShingleSize`, before the window
//! shifts by one token. A position increment above one becomes filler
//! tokens (at most `maxShingleSize - 1` of them), and so does the end
//! state's increment, so a removed stop word still separates shingles.

use std::collections::VecDeque;

use super::super::arguments::Arguments;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::reader::CharStream;
use super::super::stream::{Attributes, TokenStream};
use super::super::version::Version;

/// `ShingleFilter.DEFAULT_TOKEN_TYPE`.
const SHINGLE_TYPE: &str = "shingle";

/// Everything a `ShingleFilter` is configured with, after the setters ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShingleSettings {
    /// `minShingleSize`, at least 2.
    pub(crate) min_shingle_size: i32,
    /// `maxShingleSize`, at least `min_shingle_size`.
    pub(crate) max_shingle_size: i32,
    /// `outputUnigrams`.
    pub(crate) output_unigrams: bool,
    /// `outputUnigramsIfNoShingles`.
    pub(crate) output_unigrams_if_no_shingles: bool,
    /// `tokenSeparator`.
    pub(crate) token_separator: Vec<u16>,
    /// `fillerToken`.
    pub(crate) filler_token: Vec<u16>,
}

impl Default for ShingleSettings {
    /// The constants `ShingleFilter`'s defaults and the plain
    /// `ShingleAnalyzerWrapper(Version)` share: bigrams only, unigrams
    /// kept, a space between words and `_` for a gap.
    fn default() -> Self {
        Self {
            min_shingle_size: 2,
            max_shingle_size: 2,
            output_unigrams: true,
            output_unigrams_if_no_shingles: false,
            token_separator: vec![u16::from(b' ')],
            filler_token: vec![u16::from(b'_')],
        }
    }
}

/// `ShingleFilter.CircularSequence`: the gram size being emitted.
#[derive(Clone, Copy, Debug)]
struct CircularSequence {
    value: i32,
    previous_value: i32,
    min_value: i32,
    min_shingle_size: i32,
    max_shingle_size: i32,
}

impl CircularSequence {
    /// The Java constructor.
    fn new(settings: &ShingleSettings) -> Self {
        let min_value = if settings.output_unigrams {
            1
        } else {
            settings.min_shingle_size
        };
        Self {
            value: min_value,
            previous_value: min_value,
            min_value,
            min_shingle_size: settings.min_shingle_size,
            max_shingle_size: settings.max_shingle_size,
        }
    }

    /// `advance()`.
    fn advance(&mut self) {
        self.previous_value = self.value;
        if self.value == 1 {
            self.value = self.min_shingle_size;
        } else if self.value == self.max_shingle_size {
            self.reset();
        } else {
            self.value += 1;
        }
    }

    /// `reset()`.
    fn reset(&mut self) {
        self.value = self.min_value;
        self.previous_value = self.min_value;
    }

    /// `atMinValue()`.
    fn at_min_value(&self) -> bool {
        self.value == self.min_value
    }
}

/// `ShingleFilter.InputWindowToken`.
struct WindowToken {
    attributes: Attributes,
    is_filler: bool,
}

/// `ShingleFilter`.
pub(crate) struct ShingleFilter {
    input: Box<dyn TokenStream>,
    settings: ShingleSettings,
    input_window: VecDeque<WindowToken>,
    gram_size: CircularSequence,
    gram_builder: Vec<u16>,
    filler_tokens_to_insert: i32,
    next_input_stream_token: Option<Attributes>,
    is_next_input_stream_token: bool,
    is_output_here: bool,
    no_shingle_output: bool,
    /// The end state captured when the input ran out; `Some` is Java's
    /// `exhausted`.
    end_state: Option<Attributes>,
}

impl ShingleFilter {
    /// The filter as its constructor and setters leave it.
    pub(crate) fn new(input: Box<dyn TokenStream>, settings: ShingleSettings) -> Self {
        Self {
            input,
            gram_size: CircularSequence::new(&settings),
            settings,
            input_window: VecDeque::new(),
            gram_builder: Vec::new(),
            filler_tokens_to_insert: 0,
            next_input_stream_token: None,
            is_next_input_stream_token: false,
            is_output_here: false,
            no_shingle_output: true,
            end_state: None,
        }
    }

    /// `getNextToken(target)`: the next window token — a pending filler,
    /// the input token held back behind fillers, or a new input token —
    /// recycling `target` when one is given.
    fn next_token(
        &mut self,
        target: Option<WindowToken>,
        attributes: &mut Attributes,
    ) -> AnalysisResult<Option<WindowToken>> {
        if self.filler_tokens_to_insert > 0 {
            let source = self.next_input_stream_token.clone().unwrap_or_default();
            let mut token = recycle(target, source);
            let start = token.attributes.start_offset;
            token.attributes.set_offset(start, start)?;
            (*token.attributes.term).clone_from(&self.settings.filler_token);
            token.is_filler = true;
            self.filler_tokens_to_insert -= 1;
            return Ok(Some(token));
        }
        if self.is_next_input_stream_token {
            let source = self.next_input_stream_token.clone().unwrap_or_default();
            let mut token = recycle(target, source);
            self.is_next_input_stream_token = false;
            token.is_filler = false;
            return Ok(Some(token));
        }
        if self.end_state.is_some() {
            return Ok(None);
        }
        if self.input.increment_token(attributes)? {
            let mut token = recycle(target, attributes.clone());
            if attributes.position_increment > 1 {
                self.filler_tokens_to_insert =
                    (attributes.position_increment - 1).min(self.settings.max_shingle_size - 1);
                self.next_input_stream_token = Some(attributes.clone());
                self.is_next_input_stream_token = true;
                let start = attributes.start_offset;
                token.attributes.set_offset(start, start)?;
                (*token.attributes.term).clone_from(&self.settings.filler_token);
                token.is_filler = true;
                self.filler_tokens_to_insert -= 1;
            } else {
                token.is_filler = false;
            }
            return Ok(Some(token));
        }
        self.input.end(attributes)?;
        self.end_state = Some(attributes.clone());
        self.filler_tokens_to_insert = attributes
            .position_increment
            .min(self.settings.max_shingle_size - 1);
        if self.filler_tokens_to_insert > 0 {
            // A fresh source with only a term and an offset: whatever else a
            // recycled target holds stays, and a filler is never a gram's
            // first token, whose attributes are the only ones copied out.
            let mut source = Attributes::default();
            let end = attributes.end_offset;
            source.set_offset(end, end)?;
            self.next_input_stream_token = Some(source);
            return self.next_token(target, attributes);
        }
        Ok(None)
    }

    /// `shiftInputWindow()`.
    fn shift_input_window(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        let mut first_token = self.input_window.pop_front();
        let max = usize::try_from(self.settings.max_shingle_size).unwrap_or(usize::MAX);
        while self.input_window.len() < max {
            match self.next_token(first_token.take(), attributes)? {
                Some(token) => self.input_window.push_back(token),
                None => break,
            }
        }
        if self.settings.output_unigrams_if_no_shingles
            && self.no_shingle_output
            && self.gram_size.min_value > 1
            && (self.input_window.len() as i64) < i64::from(self.settings.min_shingle_size)
        {
            self.gram_size.min_value = 1;
        }
        self.gram_size.reset();
        self.is_output_here = false;
        Ok(())
    }

    /// The gram-building half of `incrementToken()`, once the window holds
    /// enough tokens: appends what the previous call did not, and emits.
    fn emit_gram(
        &mut self,
        mut built_gram_size: i32,
        attributes: &mut Attributes,
    ) -> AnalysisResult<bool> {
        let mut is_all_filler = true;
        let mut last_end_offset = 0;
        let mut gram_number = 1;
        let mut index = 0;
        while index < self.input_window.len() && built_gram_size < self.gram_size.value {
            let token = &self.input_window[index];
            if built_gram_size < gram_number {
                if built_gram_size > 0 {
                    self.gram_builder
                        .extend_from_slice(&self.settings.token_separator);
                }
                self.gram_builder.extend_from_slice(&token.attributes.term);
                built_gram_size += 1;
            }
            if is_all_filler && token.is_filler {
                if gram_number == self.gram_size.value {
                    self.gram_size.advance();
                }
            } else {
                is_all_filler = false;
            }
            last_end_offset = token.attributes.end_offset;
            index += 1;
            gram_number += 1;
        }
        if is_all_filler || built_gram_size != self.gram_size.value {
            return Ok(false);
        }
        if let Some(first) = self.input_window.front() {
            attributes.restore(first.attributes.clone());
        }
        attributes.set_position_increment(i32::from(!self.is_output_here))?;
        (*attributes.term).clone_from(&self.gram_builder);
        if self.gram_size.value > 1 {
            attributes.set_type(SHINGLE_TYPE);
            self.no_shingle_output = false;
        }
        let start = attributes.start_offset;
        attributes.set_offset(start, last_end_offset)?;
        attributes.set_position_length(built_gram_size)?;
        self.is_output_here = true;
        self.gram_size.advance();
        Ok(true)
    }
}

/// A window token holding `source`'s attributes: `target` recycled through
/// `copyTo`, or a new one from `cloneAttributes()`.
fn recycle(target: Option<WindowToken>, source: Attributes) -> WindowToken {
    match target {
        Some(mut token) => {
            token.attributes = source;
            token
        }
        None => WindowToken {
            attributes: source,
            is_filler: false,
        },
    }
}

impl TokenStream for ShingleFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        let mut built_gram_size = 0;
        if self.gram_size.at_min_value()
            || (self.input_window.len() as i64) < i64::from(self.gram_size.value)
        {
            self.shift_input_window(attributes)?;
            self.gram_builder.clear();
        } else {
            built_gram_size = self.gram_size.previous_value;
        }
        if (self.input_window.len() as i64) < i64::from(self.gram_size.value) {
            return Ok(false);
        }
        self.emit_gram(built_gram_size, attributes)
    }

    /// `reset()`.
    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.gram_size.reset();
        self.input_window.clear();
        self.next_input_stream_token = None;
        self.is_next_input_stream_token = false;
        self.filler_tokens_to_insert = 0;
        self.is_output_here = false;
        self.no_shingle_output = true;
        self.end_state = None;
        if self.settings.output_unigrams_if_no_shingles && !self.settings.output_unigrams {
            // After `gramSize.reset()`, as in Java: the value keeps the
            // minimum the previous stream may have lowered to 1.
            self.gram_size.min_value = self.settings.min_shingle_size;
        }
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        match &self.end_state {
            Some(state) => {
                attributes.restore(state.clone());
                Ok(())
            }
            None => self.input.end(attributes),
        }
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

/// `ShingleFilterFactory`.
pub(crate) struct ShingleFilterFactory {
    settings: ShingleSettings,
}

impl ShingleFilterFactory {
    /// The factory's `(Map<String,String>)` constructor.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let max_shingle_size = arguments.get_int("maxShingleSize", 2)?;
        if max_shingle_size < 2 {
            return Err(JavaException::illegal_argument(format!(
                "Invalid maxShingleSize ({max_shingle_size}) - must be at least 2"
            )));
        }
        let min_shingle_size = arguments.get_int("minShingleSize", 2)?;
        if min_shingle_size < 2 {
            return Err(JavaException::illegal_argument(format!(
                "Invalid minShingleSize ({min_shingle_size}) - must be at least 2"
            )));
        }
        if min_shingle_size > max_shingle_size {
            return Err(JavaException::illegal_argument(format!(
                "Invalid minShingleSize ({min_shingle_size}) - must be no greater than maxShingleSize ({max_shingle_size})"
            )));
        }
        let output_unigrams = arguments.get_boolean("outputUnigrams", true);
        let output_unigrams_if_no_shingles =
            arguments.get_boolean("outputUnigramsIfNoShingles", false);
        let token_separator = arguments
            .get_or("tokenSeparator", " ")
            .encode_utf16()
            .collect();
        let filler_token = arguments
            .get_or("fillerToken", "_")
            .encode_utf16()
            .collect();
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            settings: ShingleSettings {
                min_shingle_size,
                max_shingle_size,
                output_unigrams,
                output_unigrams_if_no_shingles,
                token_separator,
                filler_token,
            },
        }))
    }
}

impl TokenFilterFactory for ShingleFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(ShingleFilter::new(input, self.settings.clone())))
    }
}
