//! Oak's `ValuePattern` as the property index planner builds it from a
//! definition node (QI §2.2.3 step 6), ported from Oak 1.90.0 `oak-core`
//! `plugins/index/property/ValuePattern.java` (Apache-2.0), over Java's
//! UTF-16 units.
//!
//! The index side's [`crate::index::value_pattern::ValuePattern`] refuses
//! a prefix property stored as a single non-`STRING` value, which Oak's
//! editor would fail on; the planner meets such a definition all the same
//! (one no value ever reached), and Oak then throws only when a value or
//! a prefix reaches the `null` it holds. This type keeps that `null`.
//!
//! `PropertyIndexLookup` builds the same `new ValuePattern(indexMeta)` for
//! the node-type index (`super::super::super::node_type`), so it shares
//! this type. The image throws the texts below from both
//! (`tests/fixtures/query-exact/out/cases.tsv`, `pattern/*`).

use crate::content::NodeState;
use crate::content::node::PropertyValues;
use crate::index::{strict_string, strict_strings};
use crate::query::QueryError;
use crate::query::indexes::property::{NULL_POINTER_EXCEPTION, unreadable};
use crate::regex::{Pattern, RegexError};

/// `java.util.regex.PatternSyntaxException`.
const PATTERN_SYNTAX_EXCEPTION: &str = "java.util.regex.PatternSyntaxException";

/// The helpful `NullPointerException` of `String.startsWith(null)`, which
/// `ValuePattern` hits on a prefix property stored as a single
/// non-`STRING` value (`getStrings` answers `singleton(getString(…))`, a
/// `null`). Probed in the pinned image's JDK (Temurin 21.0.10+7):
/// `"abc".startsWith(null)` and `"".startsWith(null)` both say this.
const STARTS_WITH_NULL: &str = "Cannot invoke \"String.length()\" because \"prefix\" is null";

/// Oak's `ValuePattern(NodeState)` as the planner builds it: the regular
/// expression compiled in the constructor (its exception raised there),
/// and each prefix list as `getStrings` reads it — `None` when absent, a
/// strict `STRINGS` array (empty for any other array type), or a single
/// value read strictly as a `STRING`, which is Java's `null` for any other
/// type and throws only when a value or a prefix reaches it.
pub(crate) struct PlannerPattern {
    pattern: Option<Pattern>,
    includes: Option<Vec<Option<Vec<u16>>>>,
    excludes: Option<Vec<Option<Vec<u16>>>>,
}

impl PlannerPattern {
    pub(crate) fn read(definition: &NodeState<'_>) -> Result<Self, QueryError> {
        let read = |name: &str| definition.property(name).map_err(|e| unreadable(&e));
        let source = read("valuePattern")?;
        let source = strict_string(source.as_ref()).map(str::to_owned);
        let prefixes = |name: &str| -> Result<Option<Vec<Option<Vec<u16>>>>, QueryError> {
            let Some(property) = read(name)? else {
                return Ok(None);
            };
            let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
            Ok(Some(match property.values {
                PropertyValues::Multiple(_) => strict_strings(Some(&property))
                    .unwrap_or_default()
                    .iter()
                    .map(|text| Some(units(text)))
                    .collect(),
                PropertyValues::Single(_) => vec![strict_string(Some(&property)).map(units)],
            }))
        };
        let includes = prefixes("valueIncludedPrefixes")?;
        let excludes = prefixes("valueExcludedPrefixes")?;
        let pattern = source
            .map(|source| Pattern::compile(&source).map_err(compile_error))
            .transpose()?;
        Ok(Self {
            pattern,
            includes,
            excludes,
        })
    }

    /// `matchesAll()`.
    pub(super) fn matches_all(&self) -> bool {
        self.includes.is_none() && self.excludes.is_none() && self.pattern.is_none()
    }

    /// `matches(v)`.
    pub(crate) fn matches(&self, value: &[u16]) -> Result<bool, QueryError> {
        if self.matches_all() {
            return Ok(true);
        }
        if let Some(includes) = &self.includes {
            for include in includes {
                if value.starts_with(non_null(include.as_deref())?) {
                    return Ok(true);
                }
            }
        }
        if let Some(excludes) = &self.excludes {
            for exclude in excludes {
                let exclude = non_null(exclude.as_deref())?;
                if value.starts_with(exclude) || exclude.starts_with(value) {
                    return Ok(false);
                }
            }
        }
        match &self.pattern {
            None => Ok(self.includes.is_none()),
            Some(pattern) => pattern.matcher(value).matches().map_err(match_error),
        }
    }

    /// `matchesAll(values)` over a non-null set, in its iteration order.
    pub(super) fn matches_all_values<'v>(
        &self,
        values: impl Iterator<Item = &'v Vec<u16>>,
    ) -> Result<bool, QueryError> {
        for value in values {
            if !self.matches(value)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `matchesPrefix(prefix)`.
    pub(super) fn matches_prefix(&self, prefix: Option<&[u16]>) -> Result<bool, QueryError> {
        if self.pattern.is_some() {
            return Ok(false);
        }
        if self.includes.is_none() && self.excludes.is_none() {
            return Ok(true);
        }
        let Some(prefix) = prefix.filter(|prefix| !prefix.is_empty()) else {
            return Ok(false);
        };
        if let Some(includes) = &self.includes {
            for include in includes {
                if prefix.starts_with(non_null(include.as_deref())?) {
                    return Ok(true);
                }
            }
            return Ok(false);
        }
        if let Some(excludes) = &self.excludes {
            for exclude in excludes {
                let exclude = non_null(exclude.as_deref())?;
                if prefix.starts_with(exclude) || exclude.starts_with(prefix) {
                    return Ok(false);
                }
            }
        }
        Ok(true)
    }
}

/// A prefix `String.startsWith` is handed: Java's `null` throws.
fn non_null(prefix: Option<&[u16]>) -> Result<&[u16], QueryError> {
    prefix.ok_or_else(|| QueryError::new(NULL_POINTER_EXCEPTION, STARTS_WITH_NULL))
}

/// `Pattern.compile`'s exception: `PatternSyntaxException`, or the
/// `ArrayIndexOutOfBoundsException` of a few malformed patterns
/// (`spec-java-regex.md` §1.1).
fn compile_error(error: RegexError) -> QueryError {
    match error {
        RegexError::Syntax(syntax) => QueryError::new(PATTERN_SYNTAX_EXCEPTION, syntax.to_string()),
        RegexError::IndexOutOfBounds(read) => QueryError::new(
            "java.lang.ArrayIndexOutOfBoundsException",
            read.string_message(),
        ),
        other => regex_failure(other),
    }
}

/// `matcher(v).matches()`'s exception: the `String`'s own `charAt`
/// exception (`spec-java-regex.md` §6.9).
fn match_error(error: RegexError) -> QueryError {
    match error {
        RegexError::IndexOutOfBounds(read) => QueryError::new(
            "java.lang.StringIndexOutOfBoundsException",
            read.string_message(),
        ),
        other => regex_failure(other),
    }
}

/// A `Matcher` exception as Java raises it, and froe's refusal where the
/// outcome depends on the JVM's stack.
fn regex_failure(error: RegexError) -> QueryError {
    match error {
        RegexError::Exception(exception) => {
            QueryError::new(exception.class_name(), exception.message())
        }
        other => QueryError::refused("R-query-stack-depth", other.to_string()),
    }
}
