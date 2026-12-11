//! `isRegexp` property names: Oak's `IndexDefinition.NamePattern`.
//!
//! `docs/analysis/lucene-oak-documents.md` §2.4. A pattern is **not** a
//! regular expression matched against a property path. Oak splits the
//! pattern text at its last `/` into a parent path and a name expression,
//! compares the parent path for equality, and only then matches the name
//! expression against the property's own name — whole-string, through
//! `Matcher.matches` rather than `find`.
//!
//! The name expression is `Pattern.compile(PathUtils.getName(pattern))`,
//! evaluated by [`crate::regex`], the exact `java.util.regex` engine
//! (`docs/clean-room/spec-java-regex.md`). Oak compiles it in `NamePattern`'s
//! constructor, unguarded, so a pattern Java refuses is a
//! `PatternSyntaxException` the moment the index definition is read —
//! [`IndexError::NamePatternFailed`] — and a match Java would not answer
//! (an `IndexOutOfBoundsException`, or a match past froe's bounds, where
//! Java's outcome depends on its stack) is the same failure, never a
//! verdict.

use crate::index::IndexError;
use crate::regex::{Pattern, RegexError};

/// Oak's own catch-all, `FulltextIndexConstants.REGEX_ALL_PROPS`, which
/// its constructor special-cases: for this one pattern, and only this
/// one, the parent is empty and the whole text is the name expression.
pub const ALL_PROPERTIES: &str = r"^[^\/]*$";

/// One `isRegexp` property name.
#[derive(Clone, Debug)]
pub struct NamePattern {
    /// The definition carrying the pattern, for failures.
    definition_path: String,
    /// The pattern text, as stored.
    text: String,
    /// The parent path the property's own parent must equal.
    parent_path: String,
    /// The compiled name expression.
    expression: Pattern,
}

impl PartialEq for NamePattern {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.definition_path == other.definition_path
    }
}

impl Eq for NamePattern {}

impl NamePattern {
    /// Parses one pattern, compiling its name expression as Java does.
    ///
    /// # Errors
    ///
    /// [`IndexError::NamePatternFailed`] where `Pattern.compile` throws
    /// `PatternSyntaxException`, or the pattern is nested deeper than Java
    /// compiles on any stack froe can vouch for.
    pub fn parse(definition_path: &str, text: &str) -> Result<Self, IndexError> {
        let (parent_path, name) = if text == ALL_PROPERTIES {
            (String::new(), text)
        } else {
            (parent_path_of(text), name_of(text))
        };
        let expression =
            Pattern::compile(name).map_err(|error| failure(definition_path, text, &error))?;
        Ok(Self {
            definition_path: definition_path.to_owned(),
            text: text.to_owned(),
            parent_path,
            expression,
        })
    }

    /// The pattern text, as stored.
    #[must_use]
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the pattern applies to a property path:
    /// `NamePattern.matches`.
    ///
    /// # Errors
    ///
    /// [`IndexError::NamePatternFailed`] where Java's matcher throws, or
    /// the match is past froe's bounds.
    pub fn matches(&self, property_path: &str) -> Result<bool, IndexError> {
        if self.parent_path != parent_path_of(property_path) {
            return Ok(false);
        }
        self.expression
            .matches(name_of(property_path))
            .map_err(|error| failure(&self.definition_path, &self.text, &error))
    }
}

impl NamePattern {
    /// Whether the name expression alone matches a property's own name:
    /// `Aggregate.PropertyInclude.aggregatesProperty`, whose pattern is
    /// `Pattern.compile(PathUtils.getName(pd.name))` with no parent test.
    ///
    /// # Errors
    ///
    /// [`IndexError::NamePatternFailed`] where Java's matcher throws, or
    /// the match is past froe's bounds.
    pub fn matches_name(&self, name: &str) -> Result<bool, IndexError> {
        self.expression
            .matches(name)
            .map_err(|error| failure(&self.definition_path, &self.text, &error))
    }
}

fn failure(definition_path: &str, pattern: &str, error: &RegexError) -> IndexError {
    IndexError::NamePatternFailed {
        definition_path: definition_path.to_owned(),
        pattern: pattern.to_owned(),
        reason: error.to_string(),
    }
}

/// Oak's `PathUtils.getParentPath`: everything before the last `/`, with a
/// leading `/` yielding `/` and no `/` at all yielding the empty string.
fn parent_path_of(path: &str) -> String {
    match path.rfind('/') {
        Some(0) => "/".to_owned(),
        Some(at) => path[..at].to_owned(),
        None => String::new(),
    }
}

/// Oak's `PathUtils.getName`: everything after the last `/`.
fn name_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(at) => &path[at + 1..],
        None => path,
    }
}

/// `PropertyDefinition.isRelativeProperty`: a name holding a `/` that is
/// neither absolute nor the catch-all pattern.
pub(crate) fn is_relative_property(name: &str) -> bool {
    !name.starts_with('/') && name != ALL_PROPERTIES && name.contains('/')
}

/// `PropertyDefinition.computeAncestors`: the path elements above the
/// name, and none at all for the catch-all pattern.
pub(crate) fn ancestors_of(name: &str) -> Vec<String> {
    if name == ALL_PROPERTIES {
        return Vec::new();
    }
    let Some(at) = name.rfind('/') else {
        return Vec::new();
    };
    name[..at]
        .split('/')
        .filter(|element| !element.is_empty())
        .map(str::to_owned)
        .collect()
}
