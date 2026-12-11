//! `java.util.regex` as the pinned image's Java SE 21 (Temurin 21.0.10)
//! answers it: the dialect Oak uses for value constraints, property-index
//! `valuePattern`s and Lucene `isRegexp` names and `valueRegex`es, and the
//! one the Lucene pattern analysis components and Tika's MIME registry
//! compile.
//!
//! Spec: `docs/clean-room/spec-java-regex.md`. Public references: the Java
//! SE 21 Javadoc of `java.util.regex.Pattern`, `Matcher` and
//! `PatternSyntaxException`, and of `java.lang.Character`; Unicode 15.0
//! (UAX #29, UAX #15, UTS #18, UAX #44). Probe corpus:
//! `tests/fixtures/clean-room/wp7-regex/` (the data the engine is built
//! from, and the differential vectors it is proved against), plus the
//! black-box `corpus.tsv` here and `tests/fixtures/java-regex-matcher/`.
//!
//! Written clean-room; no JDK or prior-port source consulted.
//!
//! Text is UTF-16 code units, as a Java `String` is: every index the API
//! reports is a unit index, and unpaired surrogates are ordinary input.
//!
//! The engine is a backtracking interpreter over the parsed pattern. Java's
//! own matcher recurses, so where its outcome depends on the thread stack
//! (a pattern nested deeper than [`Limit::Nesting`] allows, or a match whose
//! backtracking path grows past [`Limit::Depth`]) froe refuses with
//! [`RegexError::TooComplex`] instead of guessing; it never refuses because
//! a match is merely slow (spec §9).

mod charset;
mod engine;
mod grapheme;
mod matcher;
mod properties;
mod substitution;
mod syntax;
mod unicode_names;

#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;

pub use matcher::Matcher;
/// `String.toUpperCase(Locale.ENGLISH)`, which the query's `UPPER()` also
/// applies (the image's default locale is `en-US`).
pub(crate) use unicode_names::to_upper_case_full;

use syntax::Program;

/// Where Java's outcome would depend on its thread stack, so froe refuses
/// (spec §9). The bounds are decisions, documented on each variant; every
/// one sits below the depth at which the pinned image's JVM overflows on
/// the shapes the spec measured.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// The backtracking path of one match grew past
    /// `DEPTH_LIMIT` (1000) units: one per pattern element
    /// entered and not yet left, one per iteration of a repeated group
    /// whose body has choices. Repeated single atoms and repeated groups
    /// with one fixed path iterate without growing it.
    Depth,
    /// An input longer than a Java `String` can be (2³¹−1 units).
    Length,
    /// Groups and classes nested deeper than `NESTING_LIMIT`
    /// (100) in the pattern text.
    Nesting,
}

impl fmt::Display for Limit {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Depth => "the match recurses deeper than froe's bound of 1000",
            Self::Length => "the input is longer than a Java string can be",
            Self::Nesting => "the pattern nests groups or classes deeper than froe's bound of 100",
        })
    }
}

/// `java.util.regex.PatternSyntaxException`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyntaxError {
    description: String,
    index: i64,
    pattern: String,
}

impl SyntaxError {
    pub(crate) fn new(description: impl Into<String>, index: i64, pattern: &str) -> Self {
        Self {
            description: description.into(),
            index,
            pattern: pattern.to_owned(),
        }
    }

    /// `getDescription()`.
    #[must_use]
    pub fn description(&self) -> &str {
        &self.description
    }

    /// `getIndex()`: a code-point position in the pattern after `\Q…\E`
    /// removal, or −1.
    #[must_use]
    pub fn index(&self) -> i64 {
        self.index
    }

    /// `getPattern()`.
    #[must_use]
    pub fn pattern(&self) -> &str {
        &self.pattern
    }
}

/// `getMessage()` on the image's JVM (line separator `\n`).
impl fmt::Display for SyntaxError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.description)?;
        if self.index >= 0 {
            write!(formatter, " near index {}", self.index)?;
        }
        write!(formatter, "\n{}", self.pattern)?;
        let length = self.pattern.encode_utf16().count() as i64;
        if self.index >= 0 && self.index < length {
            // The caret line keeps the pattern's tabs, so it lines up.
            let padding: String = self
                .pattern
                .encode_utf16()
                .take(self.index as usize)
                .map(|unit| if unit == 0x09 { '\t' } else { ' ' })
                .collect();
            write!(formatter, "\n{padding}^")?;
        }
        Ok(())
    }
}

/// A read past the end of an array or a `CharSequence`: the index and the
/// length the JDK reports. The caller raises the exception of its own text
/// type (spec §6.9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IndexRead {
    index: i64,
    length: i64,
}

impl IndexRead {
    pub(crate) const fn new(index: i64, length: i64) -> Self {
        Self { index, length }
    }

    /// The index read.
    #[must_use]
    pub const fn index(&self) -> i64 {
        self.index
    }

    /// The length of what was read.
    #[must_use]
    pub const fn length(&self) -> i64 {
        self.length
    }

    /// The message `String.charAt` and an array read give:
    /// `Index i out of bounds for length n`.
    #[must_use]
    pub fn string_message(&self) -> String {
        format!(
            "Index {} out of bounds for length {}",
            self.index, self.length
        )
    }
}

/// A Java exception the `Matcher` API throws: its class and message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JavaException {
    class_name: &'static str,
    message: String,
}

impl JavaException {
    pub(crate) fn new(class_name: &'static str, message: impl Into<String>) -> Self {
        Self {
            class_name,
            message: message.into(),
        }
    }

    pub(crate) fn illegal_state(message: &str) -> Self {
        Self::new("java.lang.IllegalStateException", message)
    }

    pub(crate) fn illegal_argument(message: impl Into<String>) -> Self {
        Self::new("java.lang.IllegalArgumentException", message)
    }

    pub(crate) fn index_out_of_bounds(message: impl Into<String>) -> Self {
        Self::new("java.lang.IndexOutOfBoundsException", message)
    }

    /// The exception's fully qualified class name.
    #[must_use]
    pub const fn class_name(&self) -> &'static str {
        self.class_name
    }

    /// `getMessage()`.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

/// What compiling or matching can end in, other than a verdict.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegexError {
    /// `PatternSyntaxException` at compile time.
    Syntax(SyntaxError),
    /// A read past the end: at compile time Java's
    /// `ArrayIndexOutOfBoundsException`, at match time the input's own
    /// `charAt` exception (spec §1.1).
    IndexOutOfBounds(IndexRead),
    /// froe's decided refusal where Java's outcome depends on its stack.
    TooComplex(Limit),
    /// An exception of the `Matcher` API (spec §10).
    Exception(JavaException),
}

impl fmt::Display for RegexError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Syntax(error) => write!(formatter, "{error}"),
            Self::IndexOutOfBounds(read) => write!(
                formatter,
                "java.lang.IndexOutOfBoundsException: {}",
                read.string_message()
            ),
            Self::TooComplex(limit) => write!(
                formatter,
                "a regular expression whose outcome in Java depends on its thread stack: {limit}"
            ),
            Self::Exception(exception) => {
                write!(formatter, "{}: {}", exception.class_name, exception.message)
            }
        }
    }
}

impl std::error::Error for RegexError {}

/// A compiled `java.util.regex.Pattern` (flags 0; other flags are written
/// inline).
#[derive(Clone)]
pub struct Pattern {
    program: Arc<Program>,
}

impl fmt::Debug for Pattern {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Pattern")
            .field(&self.program.source)
            .finish()
    }
}

impl Pattern {
    /// `Pattern.compile(source)`.
    ///
    /// # Errors
    ///
    /// [`RegexError::Syntax`] where Java throws `PatternSyntaxException`,
    /// [`RegexError::IndexOutOfBounds`] where its parser reads past its
    /// array, [`RegexError::TooComplex`] past froe's nesting bound.
    pub fn compile(source: &str) -> Result<Self, RegexError> {
        Ok(Self {
            program: Arc::new(syntax::compile(source)?),
        })
    }

    /// `Pattern.compile(source)` for a Java string given as UTF-16 units,
    /// which may hold lone surrogates (each then a code point of its own).
    /// [`Pattern::as_str`] and error messages show those as U+FFFD.
    ///
    /// # Errors
    ///
    /// As [`Pattern::compile`].
    pub fn compile_utf16(source: &[u16]) -> Result<Self, RegexError> {
        Ok(Self {
            program: Arc::new(syntax::compile_utf16(source)?),
        })
    }

    /// The source text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.program.source
    }

    /// `matcher(input).groupCount()`.
    #[must_use]
    pub fn group_count(&self) -> usize {
        self.program.group_count
    }

    /// A fresh `Matcher` over UTF-16 text.
    #[must_use]
    pub fn matcher(&self, input: &[u16]) -> Matcher {
        Matcher::new(self.clone(), input)
    }

    /// `matcher(input).matches()`.
    ///
    /// # Errors
    ///
    /// [`RegexError::IndexOutOfBounds`] where Java's matcher reads past the
    /// input; [`RegexError::TooComplex`] past froe's bounds.
    pub fn matches(&self, input: &str) -> Result<bool, RegexError> {
        let units: Vec<u16> = input.encode_utf16().collect();
        self.matcher(&units).matches()
    }

    /// `matcher(input).find()`.
    ///
    /// # Errors
    ///
    /// As [`Pattern::matches`].
    pub fn find(&self, input: &str) -> Result<bool, RegexError> {
        let units: Vec<u16> = input.encode_utf16().collect();
        self.matcher(&units).find()
    }

    /// `matcher(input).matches()`, for callers whose inputs are bounded and
    /// who want the verdict however long it takes. froe never refuses on
    /// work alone, so this is [`Pattern::matches`].
    ///
    /// # Errors
    ///
    /// As [`Pattern::matches`].
    pub fn matches_to_completion(&self, input: &str) -> Result<bool, RegexError> {
        self.matches(input)
    }

    /// `namedGroups()`: each group name and its number, by name.
    #[must_use]
    pub fn named_groups(&self) -> Vec<(String, usize)> {
        let mut names = self.program.names.clone();
        names.sort();
        names
    }

    fn program(&self) -> &Program {
        &self.program
    }
}
