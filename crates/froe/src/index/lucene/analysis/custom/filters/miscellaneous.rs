//! The length, count and keyword filters of `analysis/miscellaneous/`
//! (Lucene 4.7.2): code point count, length, keep words, trim, hyphenated
//! words, keyword marker and repeat, token count and position limits and
//! duplicate removal.

use std::collections::HashSet;
use std::sync::Arc;

use super::super::arguments::Arguments;
use super::super::char_array_set::CharArraySet;
use super::super::error::{AnalysisResult, JavaException};
use super::super::factory::TokenFilterFactory;
use super::super::jdk_character::{char_count, code_point_at, is_whitespace};
use super::super::resources::ResourceLoader;
use super::super::stream::{
    Attributes, TokenStream, delegate_to_input, delegate_to_input_except_reset,
};
use super::super::version::Version;
use super::super::word_lists::get_word_set;
use super::filtering::{Accept, FilteringTokenFilter};
use super::java_pattern::KeywordPattern;

/// `Character.codePointCount` over a term.
pub(crate) fn code_point_count(units: &[u16]) -> usize {
    let mut count = 0;
    let mut at = 0;
    while at < units.len() {
        at += char_count(code_point_at(units, at, units.len()));
        count += 1;
    }
    count
}

/// `CodepointCountFilter`'s rule.
pub(crate) struct CodePointCount {
    pub(crate) minimum: i32,
    pub(crate) maximum: i32,
}

impl Accept for CodePointCount {
    fn accept(&mut self, attributes: &Attributes) -> AnalysisResult<bool> {
        let most = attributes.term.len() as i64;
        let least = most >> 1;
        let (minimum, maximum) = (i64::from(self.minimum), i64::from(self.maximum));
        if least >= minimum && most <= maximum {
            return Ok(true);
        }
        if least > maximum || most < minimum {
            return Ok(false);
        }
        let length = code_point_count(&attributes.term) as i64;
        Ok(length >= minimum && length <= maximum)
    }
}

/// `CodepointCountFilterFactory` and `LengthFilterFactory`.
pub(crate) struct LengthFilterFactory {
    version: Version,
    minimum: i32,
    maximum: i32,
    /// `None` for the code point filter, which has no such argument.
    enable_position_increments: Option<bool>,
}

impl LengthFilterFactory {
    /// `CodepointCountFilterFactory(args)`.
    pub(crate) fn construct_code_point_count(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let minimum = arguments.require_int("min")?;
        let maximum = arguments.require_int("max")?;
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            minimum,
            maximum,
            enable_position_increments: None,
        }))
    }

    /// `LengthFilterFactory(args)`.
    pub(crate) fn construct_length(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let minimum = arguments.require_int("min")?;
        let maximum = arguments.require_int("max")?;
        let enabled = arguments.get_boolean("enablePositionIncrements", true);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            minimum,
            maximum,
            enable_position_increments: Some(enabled),
        }))
    }
}

/// `LengthFilter`'s rule: the length in units.
struct UnitLength {
    minimum: i32,
    maximum: i32,
}

impl Accept for UnitLength {
    fn accept(&mut self, attributes: &Attributes) -> AnalysisResult<bool> {
        let length = attributes.term.len() as i64;
        Ok(length >= i64::from(self.minimum) && length <= i64::from(self.maximum))
    }
}

impl TokenFilterFactory for LengthFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(match self.enable_position_increments {
            None => Box::new(FilteringTokenFilter::new(
                input,
                CodePointCount {
                    minimum: self.minimum,
                    maximum: self.maximum,
                },
            )),
            Some(enabled) => Box::new(
                FilteringTokenFilter::new(
                    input,
                    UnitLength {
                        minimum: self.minimum,
                        maximum: self.maximum,
                    },
                )
                .with_position_increments(self.version, enabled)?,
            ),
        })
    }
}

/// `KeepWordFilter`'s rule.
struct KeepWords(Arc<CharArraySet>);

impl Accept for KeepWords {
    fn accept(&mut self, attributes: &Attributes) -> AnalysisResult<bool> {
        Ok(self.0.contains(&attributes.term))
    }
}

/// `KeepWordFilterFactory`: without a `words` file it passes its input on.
pub(crate) struct KeepWordFilterFactory {
    version: Version,
    files: Option<String>,
    ignore_case: bool,
    enable_position_increments: bool,
    words: Option<Arc<CharArraySet>>,
}

impl KeepWordFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let files = arguments.get("words");
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        let enable_position_increments = arguments.get_boolean("enablePositionIncrements", true);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            files,
            ignore_case,
            enable_position_increments,
            words: None,
        }))
    }
}

impl TokenFilterFactory for KeepWordFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let Some(words) = &self.words else {
            return Ok(input);
        };
        Ok(Box::new(
            FilteringTokenFilter::new(input, KeepWords(Arc::clone(words)))
                .with_position_increments(self.version, self.enable_position_increments)?,
        ))
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        if let Some(files) = &self.files {
            self.words = get_word_set(loader, self.version, files, self.ignore_case)?.map(Arc::new);
        }
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

/// `TrimFilter`.
pub(crate) struct TrimFilter {
    input: Box<dyn TokenStream>,
    update_offsets: bool,
}

impl TokenStream for TrimFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let length = attributes.term.len();
        if length == 0 {
            return Ok(true);
        }
        let term = &attributes.term;
        let start = term
            .iter()
            .position(|&unit| !is_whitespace(u32::from(unit)))
            .unwrap_or(length);
        let mut end = length;
        let mut end_trimmed = 0;
        while end >= start && end > 0 && is_whitespace(u32::from(term[end - 1])) {
            end -= 1;
            end_trimmed += 1;
        }
        if start > 0 || end < length {
            let kept = start < end;
            if kept {
                *attributes.term = attributes.term[start..end].to_vec();
            } else {
                attributes.term.clear();
            }
            let span = attributes.end_offset.wrapping_sub(attributes.start_offset);
            if self.update_offsets && length as i32 == span {
                let new_start = attributes.start_offset.wrapping_add(start as i32);
                let new_end =
                    attributes
                        .end_offset
                        .wrapping_sub(if kept { end_trimmed } else { 0 });
                attributes.set_offset(new_start, new_end)?;
            }
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// `TrimFilterFactory`.
pub(crate) struct TrimFilterFactory {
    version: Version,
    update_offsets: bool,
}

impl TrimFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let update_offsets = arguments.get_boolean("updateOffsets", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            update_offsets,
        }))
    }
}

impl TokenFilterFactory for TrimFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        if self.update_offsets && self.version.on_or_after(Version::Lucene44) {
            return Err(JavaException::illegal_argument(
                "updateOffsets=true is not supported anymore as of Lucene 4.4",
            )
            .into());
        }
        Ok(Box::new(TrimFilter {
            input,
            update_offsets: self.update_offsets,
        }))
    }
}

/// `HyphenatedWordsFilter`: a term ending in `-` is joined to the next.
pub(crate) struct HyphenatedWordsFilter {
    input: Box<dyn TokenStream>,
    hyphenated: Vec<u16>,
    saved_state: Option<Attributes>,
    exhausted: bool,
    last_end_offset: i32,
}

impl HyphenatedWordsFilter {
    pub(crate) fn new(input: Box<dyn TokenStream>) -> Self {
        Self {
            input,
            hyphenated: Vec::new(),
            saved_state: None,
            exhausted: false,
            last_end_offset: 0,
        }
    }

    /// `unhyphenate()`.
    fn unhyphenate(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        if let Some(saved) = self.saved_state.take() {
            attributes.restore(saved);
        }
        *attributes.term = std::mem::take(&mut self.hyphenated);
        let start = attributes.start_offset;
        attributes.set_offset(start, self.last_end_offset)
    }
}

impl TokenStream for HyphenatedWordsFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        while !self.exhausted && self.input.increment_token(attributes)? {
            self.last_end_offset = attributes.end_offset;
            let term = &attributes.term;
            if term.last() == Some(&u16::from(b'-')) {
                if self.saved_state.is_none() {
                    self.saved_state = Some(attributes.clone());
                }
                self.hyphenated.extend_from_slice(&term[..term.len() - 1]);
            } else if self.saved_state.is_none() {
                return Ok(true);
            } else {
                self.hyphenated.extend_from_slice(term);
                self.unhyphenate(attributes)?;
                return Ok(true);
            }
        }
        self.exhausted = true;
        if self.saved_state.is_some() {
            self.hyphenated.push(u16::from(b'-'));
            self.unhyphenate(attributes)?;
            return Ok(true);
        }
        Ok(false)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.hyphenated.clear();
        self.saved_state = None;
        self.exhausted = false;
        self.last_end_offset = 0;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// What marks a token as a keyword.
enum KeywordRule {
    Set(Arc<CharArraySet>),
    Pattern(Arc<KeywordPattern>),
}

/// `SetKeywordMarkerFilter` or `PatternKeywordMarkerFilter`.
struct KeywordMarkerFilter {
    input: Box<dyn TokenStream>,
    rule: KeywordRule,
}

impl TokenStream for KeywordMarkerFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        let keyword = match &self.rule {
            KeywordRule::Set(words) => words.contains(&attributes.term),
            KeywordRule::Pattern(pattern) => pattern.matches(&attributes.term)?,
        };
        if keyword {
            attributes.keyword = true;
        }
        Ok(true)
    }

    delegate_to_input!();
}

/// `KeywordMarkerFilterFactory`: the pattern filter first, then the set
/// filter, each only when configured.
pub(crate) struct KeywordMarkerFilterFactory {
    version: Version,
    files: Option<String>,
    pattern_text: Option<String>,
    ignore_case: bool,
    pattern: Option<Arc<KeywordPattern>>,
    words: Option<Arc<CharArraySet>>,
}

impl KeywordMarkerFilterFactory {
    pub(crate) fn construct(
        arguments: &mut Arguments,
        version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let files = arguments.get("protected");
        let pattern_text = arguments.get("pattern");
        let ignore_case = arguments.get_boolean("ignoreCase", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            version,
            files,
            pattern_text,
            ignore_case,
            pattern: None,
            words: None,
        }))
    }
}

impl TokenFilterFactory for KeywordMarkerFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let mut stream = input;
        if let Some(pattern) = &self.pattern {
            stream = Box::new(KeywordMarkerFilter {
                input: stream,
                rule: KeywordRule::Pattern(Arc::clone(pattern)),
            });
        }
        if let Some(words) = &self.words {
            stream = Box::new(KeywordMarkerFilter {
                input: stream,
                rule: KeywordRule::Set(Arc::clone(words)),
            });
        }
        Ok(stream)
    }

    fn inform(&mut self, loader: &ResourceLoader<'_>) -> AnalysisResult<()> {
        if let Some(files) = &self.files {
            self.words = get_word_set(loader, self.version, files, self.ignore_case)?.map(Arc::new);
        }
        if let Some(text) = &self.pattern_text {
            self.pattern = Some(Arc::new(KeywordPattern::compile(text, self.ignore_case)?));
        }
        Ok(())
    }

    fn is_resource_loader_aware(&self) -> bool {
        true
    }
}

/// `KeywordRepeatFilter`: each token twice, as a keyword and then not.
pub(crate) struct KeywordRepeatFilter {
    input: Box<dyn TokenStream>,
    state: Option<Attributes>,
}

impl KeywordRepeatFilter {
    pub(crate) fn new(input: Box<dyn TokenStream>) -> Self {
        Self { input, state: None }
    }
}

impl TokenStream for KeywordRepeatFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if let Some(state) = self.state.take() {
            attributes.restore(state);
            attributes.position_increment = 0;
            attributes.keyword = false;
            return Ok(true);
        }
        if self.input.increment_token(attributes)? {
            self.state = Some(attributes.clone());
            attributes.keyword = true;
            return Ok(true);
        }
        Ok(false)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.state = None;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `LimitTokenCountFilter` and `LimitTokenPositionFilter`.
pub(crate) struct LimitFilter {
    input: Box<dyn TokenStream>,
    limit: i32,
    consume_all_tokens: bool,
    by_position: bool,
    seen: i32,
    exhausted: bool,
}

impl LimitFilter {
    /// `LimitTokenCountFilter(in, maxTokenCount, consumeAllTokens)`.
    pub(crate) fn count(input: Box<dyn TokenStream>, limit: i32, consume_all_tokens: bool) -> Self {
        Self {
            input,
            limit,
            consume_all_tokens,
            by_position: false,
            seen: 0,
            exhausted: false,
        }
    }

    /// Drains the input when asked to.
    fn drain(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        while self.consume_all_tokens && self.input.increment_token(attributes)? {}
        Ok(())
    }

    fn next_by_count(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.seen < self.limit {
            if self.input.increment_token(attributes)? {
                self.seen += 1;
                return Ok(true);
            }
            self.exhausted = true;
            return Ok(false);
        }
        self.drain(attributes)?;
        Ok(false)
    }

    fn next_by_position(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.input.increment_token(attributes)? {
            self.seen = self.seen.wrapping_add(attributes.position_increment);
            if self.seen <= self.limit {
                return Ok(true);
            }
            self.drain(attributes)?;
        }
        self.exhausted = true;
        Ok(false)
    }
}

impl TokenStream for LimitFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.exhausted {
            return Ok(false);
        }
        if self.by_position {
            self.next_by_position(attributes)
        } else {
            self.next_by_count(attributes)
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.seen = 0;
        self.exhausted = false;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// `LimitTokenCountFilterFactory` and `LimitTokenPositionFilterFactory`.
pub(crate) struct LimitFilterFactory {
    limit: i32,
    consume_all_tokens: bool,
    by_position: bool,
}

impl LimitFilterFactory {
    /// `LimitTokenCountFilterFactory(args)`.
    pub(crate) fn construct_count(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Self::construct(arguments, "maxTokenCount", false)
    }

    /// `LimitTokenPositionFilterFactory(args)`.
    pub(crate) fn construct_position(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Self::construct(arguments, "maxTokenPosition", true)
    }

    fn construct(
        arguments: &mut Arguments,
        key: &str,
        by_position: bool,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let limit = arguments.require_int(key)?;
        let consume_all_tokens = arguments.get_boolean("consumeAllTokens", false);
        arguments.ensure_consumed()?;
        Ok(Box::new(Self {
            limit,
            consume_all_tokens,
            by_position,
        }))
    }
}

impl TokenFilterFactory for LimitFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        let mut filter = LimitFilter::count(input, self.limit, self.consume_all_tokens);
        filter.by_position = self.by_position;
        Ok(Box::new(filter))
    }
}

/// `RemoveDuplicatesTokenFilter`: drops a term already seen at the same
/// position.
pub(crate) struct RemoveDuplicatesTokenFilter {
    input: Box<dyn TokenStream>,
    previous: HashSet<Vec<u16>>,
}

impl TokenStream for RemoveDuplicatesTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        while self.input.increment_token(attributes)? {
            if attributes.position_increment > 0 {
                self.previous.clear();
            }
            let duplicate =
                attributes.position_increment == 0 && self.previous.contains(&*attributes.term);
            self.previous.insert(attributes.term.to_vec());
            if !duplicate {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.previous.clear();
        Ok(())
    }

    delegate_to_input_except_reset!();
}

/// A factory without arguments whose filter needs nothing but its input.
pub(crate) struct PlainFilterFactory {
    build: fn(Box<dyn TokenStream>) -> Box<dyn TokenStream>,
}

impl PlainFilterFactory {
    /// `HyphenatedWordsFilterFactory(args)`.
    pub(crate) fn construct_hyphenated_words(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Self::construct(arguments, |input| {
            Box::new(HyphenatedWordsFilter::new(input))
        })
    }

    /// `KeywordRepeatFilterFactory(args)`.
    pub(crate) fn construct_keyword_repeat(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Self::construct(arguments, |input| Box::new(KeywordRepeatFilter::new(input)))
    }

    /// `RemoveDuplicatesTokenFilterFactory(args)`.
    pub(crate) fn construct_remove_duplicates(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        Self::construct(arguments, |input| {
            Box::new(RemoveDuplicatesTokenFilter {
                input,
                previous: HashSet::new(),
            })
        })
    }

    /// A factory building `build`'s filter, after the arguments check.
    pub(crate) fn construct(
        arguments: &mut Arguments,
        build: fn(Box<dyn TokenStream>) -> Box<dyn TokenStream>,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        arguments.ensure_consumed()?;
        Ok(Box::new(Self { build }))
    }
}

impl TokenFilterFactory for PlainFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok((self.build)(input))
    }
}
