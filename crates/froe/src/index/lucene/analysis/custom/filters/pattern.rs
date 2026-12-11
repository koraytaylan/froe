//! The four `analysis/pattern/` components of Lucene 4.7.2 and their
//! factories: `PatternTokenizer`, `PatternReplaceFilter`,
//! `PatternCaptureGroupTokenFilter` and `PatternReplaceCharFilter`.
//!
//! Each drives a reused `java.util.regex.Matcher` exactly as the Java
//! class does — successive `find()`, group spans, `replaceAll` /
//! `replaceFirst` and `appendReplacement` / `appendTail` — through froe's
//! port of the JDK matcher (`crate::regex`). A replacement string Java
//! rejects throws the same exception, from the same call.

use crate::regex::{Matcher, Pattern};

use super::super::arguments::{Arguments, equals_ignore_case};
use super::super::error::{AnalysisError, AnalysisResult, JavaException};
use super::super::factory::{CharFilterFactory, TokenFilterFactory, TokenizerFactory};
use super::super::reader::{CharStream, OffsetCorrections, StringReader, chain_correction};
use super::super::stream::{
    Attributes, TokenStream, TokenizerInput, default_end, delegate_to_input,
    delegate_to_input_except_reset,
};
use super::super::version::Version;
use super::java_pattern::{MatchedText, factory_pattern, matcher_failure};

/// A configuration failure as the registry expects it: a refusal passes
/// through the Java-exception channel and comes out as a refusal again.
fn configuration(error: AnalysisError) -> JavaException {
    match error {
        AnalysisError::Java(exception) => exception,
        AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason) => {
            JavaException::refusal(reason)
        }
    }
}

/// `getPattern(args, "pattern")`, a syntax error wrapped as Lucene wraps it.
fn pattern(arguments: &mut Arguments, factory: &str) -> Result<Pattern, JavaException> {
    factory_pattern(arguments, "pattern", factory).map_err(configuration)
}

fn units(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// The constructors the registry calls for the four pattern factories.
pub(crate) struct PatternFactory;

impl PatternFactory {
    /// `PatternTokenizerFactory(args)`.
    pub(crate) fn construct_tokenizer(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenizerFactory>, JavaException> {
        let pattern = pattern(arguments, "PatternTokenizerFactory")?;
        let group = arguments.get_int("group", -1)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(PatternTokenizerFactory { pattern, group }))
    }

    /// `PatternReplaceFilterFactory(args)`.
    pub(crate) fn construct_replace_filter(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let pattern = pattern(arguments, "PatternReplaceFilterFactory")?;
        let replacement = arguments.get("replacement").unwrap_or_default();
        let mode = arguments.get_one_of("replace", &["all", "first"], Some("all"), true)?;
        arguments.ensure_consumed()?;
        Ok(Box::new(PatternReplaceFilterFactory {
            pattern,
            replacement: units(&replacement),
            all: mode.as_deref() == Some("all"),
        }))
    }

    /// `PatternCaptureGroupFilterFactory(args)`, which reads
    /// `preserve_original` (`Boolean.parseBoolean`, default `true`) and
    /// never checks for unknown arguments.
    pub(crate) fn construct_capture_group_filter(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn TokenFilterFactory>, JavaException> {
        let pattern = pattern(arguments, "PatternCaptureGroupFilterFactory")?;
        let preserve_original = arguments
            .get("preserve_original")
            .is_none_or(|value| equals_ignore_case(&value, "true"));
        Ok(Box::new(PatternCaptureGroupFilterFactory {
            pattern,
            preserve_original,
        }))
    }

    /// `PatternReplaceCharFilterFactory(args)`: `maxBlockChars` and
    /// `blockDelimiters` are read and ignored, as the deprecated
    /// constructor they reach ignores them.
    pub(crate) fn construct_char_filter(
        arguments: &mut Arguments,
        _version: Version,
    ) -> Result<Box<dyn CharFilterFactory>, JavaException> {
        let pattern = pattern(arguments, "PatternReplaceCharFilterFactory")?;
        let replacement = arguments.get_or("replacement", "");
        arguments.get_int("maxBlockChars", 10_000)?;
        arguments.remove("blockDelimiters");
        arguments.ensure_consumed()?;
        Ok(Box::new(PatternReplaceCharFilterFactory {
            pattern,
            replacement: units(&replacement),
        }))
    }
}

// ----------------------------------------------------------------------
// PatternTokenizer

/// `PatternTokenizerFactory`.
struct PatternTokenizerFactory {
    pattern: Pattern,
    group: i32,
}

impl TokenizerFactory for PatternTokenizerFactory {
    fn create(&self) -> AnalysisResult<Box<dyn TokenStream>> {
        let group_count = self.pattern.group_count();
        if usize::try_from(self.group).is_ok_and(|group| group > group_count) {
            return Err(JavaException::illegal_argument(format!(
                "invalid group specified: pattern only has: {group_count} capturing groups"
            ))
            .into());
        }
        Ok(Box::new(PatternTokenizer {
            input: TokenizerInput::default(),
            text: Vec::new(),
            index: 0,
            group: i64::from(self.group),
            matcher: self.pattern.matcher(&[]),
        }))
    }
}

/// `PatternTokenizer`: the whole input is read at `reset()`; then each
/// token is either the text between matches (`group < 0`) or a group's
/// capture in each match.
struct PatternTokenizer {
    input: TokenizerInput,
    /// `str`: the input read at `reset()`.
    text: Vec<u16>,
    /// `index`; `i64::from(i32::MAX)` once exhausted.
    index: i64,
    group: i64,
    matcher: Matcher,
}

/// `fillBuffer`'s buffer size.
const FILL_BUFFER: usize = 8192;

/// `Integer.MAX_VALUE`, which marks the tokenizer exhausted.
const EXHAUSTED: i64 = i32::MAX as i64;

impl PatternTokenizer {
    fn length(&self) -> i64 {
        i64::try_from(self.text.len()).unwrap_or(EXHAUSTED)
    }

    fn emit(&self, attributes: &mut Attributes, start: i64, end: i64) -> AnalysisResult<()> {
        let range = usize::try_from(start).unwrap_or(0)..usize::try_from(end).unwrap_or(0);
        *attributes.term = self.text[range].to_vec();
        let start = self
            .input
            .correct_offset(i32::try_from(start).unwrap_or(i32::MAX));
        let end = self
            .input
            .correct_offset(i32::try_from(end).unwrap_or(i32::MAX));
        attributes.set_offset(start, end)
    }

    /// The capture of `group` in each match, empty captures skipped.
    fn next_group(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        while self
            .matcher
            .find()
            .map_err(|error| matcher_failure(error, MatchedText::Builder))?
        {
            self.index = i64::from(
                self.matcher
                    .start(self.group)
                    .map_err(|error| matcher_failure(error, MatchedText::Builder))?,
            );
            let end = i64::from(
                self.matcher
                    .end(self.group)
                    .map_err(|error| matcher_failure(error, MatchedText::Builder))?,
            );
            if self.index == end {
                continue;
            }
            self.emit(attributes, self.index, end)?;
            return Ok(true);
        }
        self.index = EXHAUSTED;
        Ok(false)
    }

    /// The text between matches, empty pieces skipped.
    fn next_split(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        while self
            .matcher
            .find()
            .map_err(|error| matcher_failure(error, MatchedText::Builder))?
        {
            let start = i64::from(
                self.matcher
                    .start(0)
                    .map_err(|error| matcher_failure(error, MatchedText::Builder))?,
            );
            let end = i64::from(
                self.matcher
                    .end(0)
                    .map_err(|error| matcher_failure(error, MatchedText::Builder))?,
            );
            if start - self.index > 0 {
                self.emit(attributes, self.index, start)?;
                self.index = end;
                return Ok(true);
            }
            self.index = end;
        }
        let length = self.length();
        if length - self.index == 0 {
            self.index = EXHAUSTED;
            return Ok(false);
        }
        self.emit(attributes, self.index, length)?;
        self.index = EXHAUSTED;
        Ok(true)
    }
}

impl TokenStream for PatternTokenizer {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.index >= self.length() {
            return Ok(false);
        }
        attributes.clear();
        if self.group >= 0 {
            self.next_group(attributes)
        } else {
            self.next_split(attributes)
        }
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset();
        self.text.clear();
        let mut buffer = vec![0u16; FILL_BUFFER];
        while let Some(count) = self.input.read(&mut buffer)? {
            if count == 0 {
                break;
            }
            self.text.extend_from_slice(&buffer[..count]);
        }
        self.matcher.reset_input(&self.text);
        self.index = 0;
        Ok(())
    }

    fn end(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        default_end(attributes);
        let length = i32::try_from(self.text.len()).unwrap_or(i32::MAX);
        let offset = self.input.correct_offset(length);
        attributes.set_offset(offset, offset)
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }

    fn set_reader(&mut self, reader: Box<dyn CharStream>) -> AnalysisResult<()> {
        self.input.set_reader(reader)
    }
}

// ----------------------------------------------------------------------
// PatternReplaceFilter

/// `PatternReplaceFilterFactory`.
struct PatternReplaceFilterFactory {
    pattern: Pattern,
    replacement: Vec<u16>,
    all: bool,
}

impl TokenFilterFactory for PatternReplaceFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(PatternReplaceFilter {
            input,
            matcher: self.pattern.matcher(&[]),
            replacement: self.replacement.clone(),
            all: self.all,
        }))
    }
}

/// `PatternReplaceFilter`: a term with a match becomes
/// `replaceAll(replacement)` (or `replaceFirst`).
struct PatternReplaceFilter {
    input: Box<dyn TokenStream>,
    matcher: Matcher,
    replacement: Vec<u16>,
    all: bool,
}

impl TokenStream for PatternReplaceFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        self.matcher.reset_input(&attributes.term);
        if self
            .matcher
            .find()
            .map_err(|error| matcher_failure(error, MatchedText::Term))?
        {
            let transformed = if self.all {
                self.matcher.replace_all(&self.replacement)
            } else {
                self.matcher.replace_first(&self.replacement)
            };
            *attributes.term =
                transformed.map_err(|error| matcher_failure(error, MatchedText::Term))?;
        }
        Ok(true)
    }

    delegate_to_input!();
}

// ----------------------------------------------------------------------
// PatternCaptureGroupTokenFilter

/// `PatternCaptureGroupFilterFactory`.
struct PatternCaptureGroupFilterFactory {
    pattern: Pattern,
    preserve_original: bool,
}

impl TokenFilterFactory for PatternCaptureGroupFilterFactory {
    fn create(&self, input: Box<dyn TokenStream>) -> AnalysisResult<Box<dyn TokenStream>> {
        Ok(Box::new(PatternCaptureGroupTokenFilter::new(
            input,
            self.preserve_original,
            std::slice::from_ref(&self.pattern),
        )))
    }
}

/// `PatternCaptureGroupTokenFilter`: every non-empty group capture of
/// every match, as tokens stacked on the original (position increment 0),
/// in order of their start within each round of matches.
struct PatternCaptureGroupTokenFilter {
    input: Box<dyn TokenStream>,
    /// `state`: the original token's attributes.
    state: Option<Attributes>,
    matchers: Vec<Matcher>,
    group_counts: Vec<i64>,
    preserve_original: bool,
    /// `currentGroup`: per matcher, `-1` to find again, `0` exhausted.
    current_group: Vec<i64>,
    /// `currentMatcher`, `-1` for none.
    current_matcher: i64,
    /// `spare`: the original term.
    spare: Vec<u16>,
}

impl PatternCaptureGroupTokenFilter {
    fn new(input: Box<dyn TokenStream>, preserve_original: bool, patterns: &[Pattern]) -> Self {
        Self {
            input,
            state: None,
            matchers: patterns
                .iter()
                .map(|pattern| pattern.matcher(&[]))
                .collect(),
            group_counts: patterns
                .iter()
                .map(|pattern| i64::try_from(pattern.group_count()).unwrap_or(i64::MAX))
                .collect(),
            preserve_original,
            current_group: vec![-1; patterns.len()],
            current_matcher: -1,
            spare: Vec::new(),
        }
    }

    /// `nextCapture()`: the matcher whose next capture starts first.
    fn next_capture(&mut self) -> AnalysisResult<bool> {
        let mut minimum_offset = i64::from(i32::MAX);
        self.current_matcher = -1;
        let mut index = 0;
        while index < self.matchers.len() {
            if self.current_group[index] == -1 {
                let found = self.matchers[index]
                    .find()
                    .map_err(|error| matcher_failure(error, MatchedText::Term))?;
                self.current_group[index] = i64::from(found);
            }
            if self.current_group[index] != 0 {
                if let Some(start) = self.first_capture(index)?
                    && start < minimum_offset
                {
                    minimum_offset = start;
                    self.current_matcher = i64::try_from(index).unwrap_or(-1);
                }
                if self.current_group[index] == self.group_counts[index] + 1 {
                    self.current_group[index] = -1;
                    continue;
                }
            }
            index += 1;
        }
        Ok(self.current_matcher != -1)
    }

    /// Advances `currentGroup[index]` past empty captures (and the whole
    /// original under `preserveOriginal`); the start of the capture it
    /// stops at, if any.
    fn first_capture(&mut self, index: usize) -> AnalysisResult<Option<i64>> {
        let spare_length = i64::try_from(self.spare.len()).unwrap_or(i64::MAX);
        while self.current_group[index] < self.group_counts[index] + 1 {
            let (start, end) = self.span(index)?;
            if start == end || self.preserve_original && start == 0 && spare_length == end {
                self.current_group[index] += 1;
                continue;
            }
            return Ok(Some(start));
        }
        Ok(None)
    }

    /// The span of matcher `index`'s current group.
    fn span(&self, index: usize) -> AnalysisResult<(i64, i64)> {
        let matcher = &self.matchers[index];
        let group = self.current_group[index];
        let start = matcher
            .start(group)
            .map_err(|error| matcher_failure(error, MatchedText::Term))?;
        let end = matcher
            .end(group)
            .map_err(|error| matcher_failure(error, MatchedText::Term))?;
        Ok((i64::from(start), i64::from(end)))
    }

    /// The current capture as the term; the group moves on.
    fn take_capture(&mut self, attributes: &mut Attributes) -> AnalysisResult<()> {
        let index = usize::try_from(self.current_matcher).unwrap_or(0);
        let (start, end) = self.span(index)?;
        let range = usize::try_from(start).unwrap_or(0)..usize::try_from(end).unwrap_or(0);
        *attributes.term = self.spare[range].to_vec();
        self.current_group[index] += 1;
        Ok(())
    }
}

impl TokenStream for PatternCaptureGroupTokenFilter {
    fn increment_token(&mut self, attributes: &mut Attributes) -> AnalysisResult<bool> {
        if self.current_matcher != -1 && self.next_capture()? {
            attributes.restore(self.state.clone().unwrap_or_default());
            attributes.position_increment = 0;
            self.take_capture(attributes)?;
            return Ok(true);
        }
        if !self.input.increment_token(attributes)? {
            return Ok(false);
        }
        self.spare = attributes.term.to_vec();
        self.state = Some(attributes.clone());
        for (matcher, group) in self.matchers.iter_mut().zip(&mut self.current_group) {
            matcher.reset_input(&self.spare);
            *group = -1;
        }
        if self.preserve_original {
            self.current_matcher = 0;
        } else if self.next_capture()? {
            self.take_capture(attributes)?;
        }
        Ok(true)
    }

    fn reset(&mut self) -> AnalysisResult<()> {
        self.input.reset()?;
        self.state = None;
        self.current_matcher = -1;
        Ok(())
    }

    delegate_to_input_except_reset!();
}

// ----------------------------------------------------------------------
// PatternReplaceCharFilter

/// `PatternReplaceCharFilterFactory`.
struct PatternReplaceCharFilterFactory {
    pattern: Pattern,
    replacement: Vec<u16>,
}

impl CharFilterFactory for PatternReplaceCharFilterFactory {
    fn create(&self, input: Box<dyn CharStream>) -> AnalysisResult<Box<dyn CharStream>> {
        Ok(Box::new(PatternReplaceCharFilter {
            input,
            pattern: self.pattern.clone(),
            replacement: self.replacement.clone(),
            transformed: None,
            corrections: OffsetCorrections::default(),
        }))
    }
}

/// `PatternReplaceCharFilter`: at the first read, the whole input with
/// every match replaced, and the offset corrections of each replacement.
struct PatternReplaceCharFilter {
    input: Box<dyn CharStream>,
    pattern: Pattern,
    replacement: Vec<u16>,
    /// `transformedInput`, built by `fill()`.
    transformed: Option<StringReader>,
    corrections: OffsetCorrections,
}

/// `fill()`'s read size.
const FILL_CHUNK: usize = 1024;

impl PatternReplaceCharFilter {
    /// `fill()`: reads the input until a read returns no units.
    fn fill(&mut self) -> AnalysisResult<()> {
        let mut buffered = Vec::new();
        let mut chunk = [0u16; FILL_CHUNK];
        while let Some(count) = self.input.read(&mut chunk)? {
            if count == 0 {
                break;
            }
            buffered.extend_from_slice(&chunk[..count]);
        }
        let output = self.process_pattern(&buffered)?;
        self.transformed = Some(StringReader::new(output));
        Ok(())
    }

    /// `processPattern(input)`.
    fn process_pattern(&mut self, input: &[u16]) -> AnalysisResult<Vec<u16>> {
        let mut matcher = self.pattern.matcher(input);
        let mut output = Vec::new();
        let mut cumulative: i32 = 0;
        let mut last_match_end: i32 = 0;
        while matcher
            .find()
            .map_err(|error| matcher_failure(error, MatchedText::Builder))?
        {
            let start = matcher
                .start(0)
                .map_err(|error| matcher_failure(error, MatchedText::Builder))?;
            let end = matcher
                .end(0)
                .map_err(|error| matcher_failure(error, MatchedText::Builder))?;
            let group_size = end - start;
            let skipped_size = start - last_match_end;
            last_match_end = end;
            let before = i32::try_from(output.len()).unwrap_or(i32::MAX) + skipped_size;
            matcher
                .append_replacement(&mut output, &self.replacement)
                .map_err(|error| matcher_failure(error, MatchedText::Builder))?;
            let replacement_size = i32::try_from(output.len()).unwrap_or(i32::MAX) - before;
            if replacement_size < group_size {
                cumulative += group_size - replacement_size;
                self.corrections.add(before + replacement_size, cumulative);
            } else {
                for offset in group_size..replacement_size {
                    cumulative -= 1;
                    self.corrections.add(before + offset, cumulative);
                }
            }
        }
        matcher.append_tail(&mut output);
        Ok(output)
    }
}

impl CharStream for PatternReplaceCharFilter {
    fn read(&mut self, buffer: &mut [u16]) -> AnalysisResult<Option<usize>> {
        if self.transformed.is_none() {
            self.fill()?;
        }
        match self.transformed.as_mut() {
            Some(transformed) => transformed.read(buffer),
            None => Ok(None),
        }
    }

    fn correct_offset(&self, offset: i32) -> i32 {
        chain_correction(self.corrections.correct(offset).max(0), self.input.as_ref())
    }

    fn close(&mut self) -> AnalysisResult<()> {
        self.input.close()
    }
}
