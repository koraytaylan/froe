//! The `java.util.regex` patterns the factories compile, through froe's
//! port of the JDK matcher (`crate::regex`).
//!
//! That port compiles with flags `0` only, so `CASE_INSENSITIVE |
//! UNICODE_CASE` is spelled as the leading inline group `(?iu)`, which
//! Java's parser treats as the same flags for the whole pattern; a syntax
//! error's index is moved back over the five units of that prefix.

use crate::regex::{Pattern, RegexError};

use super::super::arguments::Arguments;
use super::super::error::{AnalysisError, AnalysisResult, JavaException};

/// The prefix that stands for `CASE_INSENSITIVE | UNICODE_CASE`.
const CASE_INSENSITIVE_PREFIX: &str = "(?iu)";

/// `PatternSyntaxException.getMessage()` on the image's JVM (line
/// separator `\n`).
pub(crate) fn syntax_message(description: &str, index: i64, pattern: &str) -> String {
    let mut message = description.to_owned();
    if index >= 0 {
        message.push_str(" near index ");
        message.push_str(&index.to_string());
    }
    message.push('\n');
    message.push_str(pattern);
    let length = pattern.encode_utf16().count() as i64;
    if index >= 0 && index < length {
        message.push('\n');
        message.push_str(&" ".repeat(index as usize));
        message.push('^');
    }
    message
}

/// A decided refusal (`R-analysis-undecidable`): a pattern past the
/// port's nesting or depth bound, where Java's outcome depends on the
/// consumer JVM's thread stack (`docs/clean-room/spec-java-regex.md` §9).
fn matching_failure(error: &RegexError) -> AnalysisError {
    AnalysisError::Unsupported(format!(
        "a pattern whose outcome in Java depends on the consumer JVM's thread stack: {error}"
    ))
}

/// What Lucene hands the matcher. A read past its end (`\b{g}` after a
/// lookahead reached the end, `spec-java-regex.md` §6.9) throws what that
/// `CharSequence`'s `charAt` throws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MatchedText {
    /// A `StringBuilder` (the pattern tokenizer and char filter):
    /// `StringIndexOutOfBoundsException("Index i out of bounds for length
    /// n")`.
    Builder,
    /// The term attribute (`CharTermAttributeImpl`) or a `CharsRef`: a
    /// bare `IndexOutOfBoundsException` without a message.
    Term,
}

/// A matcher's failure over `text`: Java's exception for the accessors,
/// the replacement methods and a read past the end; a refusal past the
/// port's bounds.
pub(crate) fn matcher_failure(error: RegexError, text: MatchedText) -> AnalysisError {
    match error {
        RegexError::Exception(exception) => {
            JavaException::new(exception.class_name(), exception.message()).into()
        }
        RegexError::IndexOutOfBounds(read) => match text {
            MatchedText::Builder => {
                JavaException::string_index_out_of_bounds(read.string_message())
            }
            MatchedText::Term => {
                JavaException::without_message("java.lang.IndexOutOfBoundsException")
            }
        }
        .into(),
        other => matching_failure(&other),
    }
}

/// `Pattern.compile(text)` or `Pattern.compile(text, CASE_INSENSITIVE |
/// UNICODE_CASE)`, a syntax error as Java's `PatternSyntaxException`.
fn compile(text: &str, ignore_case: bool) -> AnalysisResult<Pattern> {
    let (source, shift) = if ignore_case {
        (
            format!("{CASE_INSENSITIVE_PREFIX}{text}"),
            CASE_INSENSITIVE_PREFIX.len() as i64,
        )
    } else {
        (text.to_owned(), 0)
    };
    match Pattern::compile(&source) {
        Ok(pattern) => Ok(pattern),
        Err(RegexError::Syntax(error)) => {
            let index = if error.index() >= 0 {
                (error.index() - shift).max(0)
            } else {
                error.index()
            };
            Err(JavaException::new(
                "java.util.regex.PatternSyntaxException",
                syntax_message(error.description(), index, text),
            )
            .into())
        }
        // `Pattern.compile` reading past its array throws, and no
        // `getPattern` catches it.
        Err(RegexError::IndexOutOfBounds(read)) => Err(JavaException::new(
            "java.lang.ArrayIndexOutOfBoundsException",
            read.string_message(),
        )
        .into()),
        Err(error) => Err(matching_failure(&error)),
    }
}

/// `AbstractAnalysisFactory.getPattern(args, name)`: the required argument
/// compiled, a syntax error wrapped as Lucene wraps it.
pub(crate) fn factory_pattern(
    arguments: &mut Arguments,
    name: &str,
    factory_simple_name: &str,
) -> AnalysisResult<Pattern> {
    let text = arguments.require(name)?;
    match compile(&text, false) {
        Err(AnalysisError::Java(cause)) => Err(JavaException::illegal_argument(format!(
            "Configuration Error: '{name}' can not be parsed in {factory_simple_name}"
        ))
        .caused_by(cause)
        .into()),
        other => other,
    }
}

/// `Pattern.compile(text)` or `Pattern.compile(text, CASE_INSENSITIVE |
/// UNICODE_CASE)`, as `KeywordMarkerFilterFactory` compiles it.
pub(crate) struct KeywordPattern {
    pattern: Pattern,
}

impl KeywordPattern {
    /// Compiles `text`, case-insensitively when `ignore_case`.
    pub(crate) fn compile(text: &str, ignore_case: bool) -> AnalysisResult<Self> {
        Ok(Self {
            pattern: compile(text, ignore_case)?,
        })
    }

    /// `matcher.reset(term).matches()`, over the term's UTF-16 units
    /// (unpaired surrogates included).
    pub(crate) fn matches(&self, term: &[u16]) -> AnalysisResult<bool> {
        self.pattern
            .matcher(term)
            .matches()
            .map_err(|error| matcher_failure(error, MatchedText::Term))
    }
}
