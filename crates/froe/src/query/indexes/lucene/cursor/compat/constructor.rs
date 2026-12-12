//! What `new LuceneIndexDefinition(root, state, path)` throws while
//! `getOldFullTextIndexPath` builds it, which nothing in `getPlans`
//! catches (QI §3.9).
//!
//! Ported from oak-search 1.90.0's `IndexDefinition` constructor and
//! oak-lucene's `LuceneIndexDefinition` constructor (Apache-2.0): the
//! former's body runs in a `try` that rethrows an `IllegalStateException`
//! `e` as `new IllegalStateException(e)` (its message `e.toString()`, `e`
//! its cause); the latter then reads `saveDirectoryListing` and
//! `maxFieldLength`, builds every analyzer under `analyzers` and the codec,
//! all outside that `try`.
//!
//! froe's definition reader reports these as
//! [`IndexError::DefinitionRejected`], the path-filter variants and the
//! pattern variants; this module gives each its Java exception:
//!
//! * a pattern `Pattern.compile` rejects (`valuePattern`, `valueRegex`,
//!   `queryFilterRegex`, an `isRegexp` name) is compiled again with
//!   [`crate::regex`] for the `PatternSyntaxException`'s own message, which
//!   nothing wraps (it is no `IllegalStateException`);
//! * `PathFilter`'s `Validate.checkState(!includeCopy.isEmpty(), "No valid
//!   include provided. Includes %s, Excludes %s", includes, excludes)`
//!   prints the sets as read (`AbstractCollection.toString`, `[/]` for the
//!   default include), wrapped by the constructor's `try`;
//! * a DATE setting `ISO8601` cannot parse, read as a LONG or a DOUBLE, is
//!   the JDK's helpful `NullPointerException` out of `Conversions`'
//!   converter ([`DATE_NULL_POINTER_TEXT`]).
//!
//! What froe still cannot word (a pattern past froe's own bounds) stays
//! refused.

use crate::index::lucene::analysis::custom::{AnalysisError, build_default_analyzer};
use crate::index::lucene::documents::custom_analyzers::read_analyzers;
use crate::index::lucene::documents::name_pattern::ALL_PROPERTIES;
use crate::index::{FilterPathSet, IndexError};
use crate::query::QueryError;
use crate::regex::{Pattern, RegexError};

use super::NOT_BUILT;
use super::request::java_error;

/// `java.lang.IllegalStateException`.
const ILLEGAL_STATE: &str = "java.lang.IllegalStateException";

/// What froe's reader appends to `PropertyDefinition.validate`'s message.
const PROPERTY_DEFINITION_NOTE: &str = " (the property definition ";

/// What froe's reader appends to the aggregate include's
/// `ArrayIndexOutOfBoundsException` message.
const AGGREGATE_NOTE: &str = " (an aggregate include whose path has no element)";

/// The image's `NullPointerException` text for `Conversions.convert(value,
/// DATE).toLong()` (and `toDouble()`) of a date `ISO8601` cannot parse
/// (`CompatVectors.java`, `date_toLong`).
pub(super) const DATE_NULL_POINTER_TEXT: &str = "Cannot invoke \
     \"java.util.Calendar.getTimeInMillis()\" because the return value of \
     \"org.apache.jackrabbit.oak.plugins.value.Conversions$5.toCalendar()\" is null";

/// The messages froe's reader gives unwrapped although Oak throws them
/// inside the constructor's `try`.
const UNWRAPPED_STATE: [&str; 2] = [
    "nt:base based rule cannot have a PropertyDefinition with nullCheckEnabled",
    "nullCheckEnabled can be set to true for property definition using regular expression",
];

/// The exception the constructor of the definition at `path` (the node
/// `state`) lets out for `error`, or `None` when froe does not word it as
/// Java does.
pub(super) fn constructor_exception(
    error: &IndexError,
    state: &crate::content::node::NodeState<'_>,
    path: &str,
) -> Option<QueryError> {
    match error {
        IndexError::RelativeFilterPath {
            path_set, value, ..
        } => {
            let list = match path_set {
                FilterPathSet::Included => "included",
                FilterPathSet::Excluded => "excluded",
            };
            Some(wrapped_state(&format!(
                "Invalid path in {list} paths list: {value}. Paths must be absolute."
            )))
        }
        IndexError::EmptyIncludeSet {
            includes, excludes, ..
        } => Some(wrapped_state(&format!(
            "No valid include provided. Includes [{}], Excludes [{}]",
            includes.join(", "),
            excludes.join(", ")
        ))),
        IndexError::ValuePatternFailed { pattern, .. } => pattern_syntax(pattern),
        // `NamePattern` compiles the name's last element (the whole text
        // for the all-properties pattern), as froe's reader does.
        IndexError::NamePatternFailed { pattern, .. } => {
            let expression = if pattern == ALL_PROPERTIES {
                pattern.as_str()
            } else {
                super::name_of(pattern)
            };
            pattern_syntax(expression)
        }
        IndexError::DefinitionRejected {
            exception, details, ..
        } => rejected(exception, details, state, path),
        _ => None,
    }
}

/// What `Pattern.compile(source)` throws, compiled again; `None` when it
/// compiles or froe refuses it by its own bound.
fn pattern_syntax(source: &str) -> Option<QueryError> {
    match Pattern::compile(source) {
        Err(RegexError::Syntax(error)) => Some(QueryError::new(
            "java.util.regex.PatternSyntaxException",
            error.to_string(),
        )),
        Err(RegexError::IndexOutOfBounds(read)) => Some(QueryError::new(
            "java.lang.ArrayIndexOutOfBoundsException",
            read.string_message(),
        )),
        _ => None,
    }
}

/// A [`IndexError::DefinitionRejected`] as Java throws it.
fn rejected(
    exception: &str,
    details: &str,
    state: &crate::content::node::NodeState<'_>,
    path: &str,
) -> Option<QueryError> {
    // An analyzer's exception, its cause chain included: built again to
    // recover the chain froe's reader flattened into `details`.
    if let Ok(Some(analyzers)) = read_analyzers(state, path)
        && let Err(AnalysisError::Java(thrown)) = build_default_analyzer(&analyzers)
        && thrown.to_string() == details
    {
        return Some(java_error(&thrown));
    }
    let message = if details == "(no message)" {
        ""
    } else {
        details
    };
    match exception {
        "IllegalStateException" => {
            let raw = message
                .split_once(PROPERTY_DEFINITION_NOTE)
                .map_or(message, |(raw, _)| raw);
            if UNWRAPPED_STATE.contains(&raw) {
                return Some(wrapped_state(raw));
            }
            // `config_util` wraps the constructor's own; one read outside
            // the `try` (`Reader::outside`) is raw.
            let Some(cause) = message.strip_prefix(ILLEGAL_STATE) else {
                return Some(QueryError::new(ILLEGAL_STATE, message));
            };
            let cause = match cause.strip_prefix(": ") {
                Some(text) => text,
                None if cause.is_empty() => "",
                None => return None,
            };
            Some(
                QueryError::new(ILLEGAL_STATE, message)
                    .caused_by(QueryError::new(ILLEGAL_STATE, cause)),
            )
        }
        "ArrayIndexOutOfBoundsException" => {
            let raw = message.strip_suffix(AGGREGATE_NOTE)?;
            Some(QueryError::new(
                "java.lang.ArrayIndexOutOfBoundsException",
                raw,
            ))
        }
        "StringIndexOutOfBoundsException" => Some(QueryError::new(
            "java.lang.StringIndexOutOfBoundsException",
            message,
        )),
        "IllegalArgumentException" => Some(QueryError::new(
            "java.lang.IllegalArgumentException",
            message,
        )),
        "NumberFormatException" => {
            Some(QueryError::new("java.lang.NumberFormatException", message))
        }
        "ArithmeticException" => Some(QueryError::new("java.lang.ArithmeticException", message)),
        // Without a message: a date `ConfigUtil` cannot convert, the JDK's
        // helpful text out of `Conversions`; with one, froe's reader worded
        // it (`getPropertyType`'s).
        "NullPointerException" => Some(QueryError::new(
            "java.lang.NullPointerException",
            if details == "(no message)" {
                DATE_NULL_POINTER_TEXT
            } else {
                message
            },
        )),
        _ => None,
    }
}

/// `new IllegalStateException(new IllegalStateException(message))`.
fn wrapped_state(message: &str) -> QueryError {
    QueryError::new(ILLEGAL_STATE, format!("{ILLEGAL_STATE}: {message}"))
        .caused_by(QueryError::new(ILLEGAL_STATE, message))
}

/// The refusal of a constructor failure froe does not word as Java does.
pub(super) fn unworded(error: &IndexError, path: &str) -> QueryError {
    QueryError::refused(
        NOT_BUILT,
        format!("the compatVersion 1 definition {path} fails as froe does not word: {error}"),
    )
}
