//! Oak's `ValuePattern`: the three value restrictions an index definition
//! may carry, and the composed rule that decides whether a value is indexed.
//!
//! All three — `valueIncludedPrefixes`, `valueExcludedPrefixes` and
//! `valuePattern` — can coexist on one definition, and the rule consults them
//! in a fixed order, so the model carries all three rather than collapsing
//! them. `docs/analysis/index-property-storage.md` §4.1 quotes
//! `ValuePattern.matches` and states the order.
//!
//! The regular expression is `Pattern.compile(valuePattern)` and
//! `matcher(value).matches()`, evaluated by [`crate::regex`], the exact
//! `java.util.regex` engine (`docs/clean-room/spec-java-regex.md` §1).
//! Oak compiles the pattern in `ValuePattern`'s constructor, unguarded, so an
//! invalid pattern is a `PatternSyntaxException` the moment an editor is
//! built for the definition: [`ValuePattern::compile_error`] answers that
//! question for the commit, and [`ValuePattern::matches`] fails with the
//! same error if a value reaches the pattern anyway. A match Java would not
//! finish within froe's bounds (`RegexError::TooComplex`) is a failure too,
//! never a verdict.

use crate::content::node::{NodeState, PropertyState};
use crate::index::{IndexError, IndexResult, IndexWarning, strict_string, strict_strings};
use crate::regex::{Pattern, RegexError};

/// A stored `valuePattern`, compiled once.
#[derive(Clone, Debug)]
struct CompiledPattern {
    /// The text as stored.
    source: String,
    /// `Pattern.compile(source)`.
    compiled: Result<Pattern, RegexError>,
}

impl CompiledPattern {
    fn new(source: String) -> Self {
        let compiled = Pattern::compile(&source);
        Self { source, compiled }
    }
}

impl PartialEq for CompiledPattern {
    fn eq(&self, other: &Self) -> bool {
        self.source == other.source
    }
}

impl Eq for CompiledPattern {}

/// The value restriction on an index definition.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct ValuePattern {
    included_prefixes: Option<Vec<String>>,
    excluded_prefixes: Option<Vec<String>>,
    regular_expression: Option<CompiledPattern>,
}

impl ValuePattern {
    /// Reads the pattern from a definition node the way Oak's *editor* reads
    /// it — an array converting to strings, a single value strictly as a
    /// `STRING` — and reports, through `warnings`, where the query side would
    /// read it differently.
    ///
    /// A single non-`STRING` prefix value is a typed error rather than a
    /// warning, because Oak reads it as `null` and then throws inside
    /// `matches` on the first value it tests: the definition cannot be
    /// indexed at all.
    pub fn from_definition(
        definition: &NodeState<'_>,
        definition_path: &str,
        warnings: &mut Vec<IndexWarning>,
    ) -> IndexResult<Self> {
        let included = read_prefixes(
            definition,
            "valueIncludedPrefixes",
            definition_path,
            warnings,
        )?;
        let excluded = read_prefixes(
            definition,
            "valueExcludedPrefixes",
            definition_path,
            warnings,
        )?;
        let regular_expression = definition
            .property("valuePattern")?
            .as_ref()
            .and_then(|property| strict_string(Some(property)).map(str::to_owned))
            .map(CompiledPattern::new);
        Ok(Self {
            included_prefixes: included,
            excluded_prefixes: excluded,
            regular_expression,
        })
    }

    /// Reads the pattern the way the property index *planner* reads it,
    /// `ValuePattern(NodeState)` (`docs/analysis/index-property-storage.md`
    /// §6, `docs/analysis/query-indexes.md` §2.2.3): `valuePattern` strictly
    /// as a `STRING`, and each prefix property, when present, as an array
    /// read strictly as `STRINGS` — so a `NAMES` array is an *empty* list,
    /// not an absent one — or a single value read strictly as a `STRING`.
    ///
    /// A single non-`STRING` prefix value is the [`IndexError::NonStringPrefixValue`]
    /// refusal [`ValuePattern::from_definition`] raises. Oak holds
    /// `singleton(null)` there and fails only when a value or a prefix
    /// reaches it; [`crate::index::definition::IndexDefinition::read`]
    /// already refuses such a definition through the editor's read, so the
    /// planner never meets one.
    pub fn from_definition_for_query(
        definition: &NodeState<'_>,
        definition_path: &str,
    ) -> IndexResult<Self> {
        let included =
            read_prefixes_strictly(definition, "valueIncludedPrefixes", definition_path)?;
        let excluded =
            read_prefixes_strictly(definition, "valueExcludedPrefixes", definition_path)?;
        let regular_expression = strict_string(definition.property("valuePattern")?.as_ref())
            .map(|source| CompiledPattern::new(source.to_owned()));
        Ok(Self {
            included_prefixes: included,
            excluded_prefixes: excluded,
            regular_expression,
        })
    }

    /// Constructs a pattern from its three parts, for tests and for callers
    /// that already hold them.
    #[must_use]
    pub fn new(
        included_prefixes: Option<Vec<String>>,
        excluded_prefixes: Option<Vec<String>>,
        regular_expression: Option<String>,
    ) -> Self {
        Self {
            included_prefixes,
            excluded_prefixes,
            regular_expression: regular_expression.map(CompiledPattern::new),
        }
    }

    /// Whether the pattern admits everything, which is `ValuePattern.matchesAll`:
    /// all three parts absent.
    #[must_use]
    pub fn matches_all(&self) -> bool {
        self.included_prefixes.is_none()
            && self.excluded_prefixes.is_none()
            && self.regular_expression.is_none()
    }

    /// The stored regular expression, when there is one.
    #[must_use]
    pub fn regular_expression(&self) -> Option<&str> {
        self.regular_expression
            .as_ref()
            .map(|pattern| pattern.source.as_str())
    }

    /// Why the stored regular expression does not compile, when it does
    /// not: Java's `PatternSyntaxException` (or froe's bound on a pattern
    /// too deeply nested to compile on Oak's stack), which Oak's
    /// `ValuePattern` constructor raises unguarded — `write-index-lifecycle.md`
    /// §8, F-7.
    #[must_use]
    pub fn compile_error(&self) -> Option<&RegexError> {
        self.regular_expression
            .as_ref()
            .and_then(|pattern| pattern.compiled.as_ref().err())
    }

    /// Whether `value` is indexed, following `ValuePattern.matches` exactly:
    /// an include prefix wins outright; an exclude prefix matches in either
    /// direction; a regular expression applies only when no include prefix
    /// matched; and with include prefixes and no regular expression, a value
    /// matching none of them is rejected.
    ///
    /// The `Unsupported` error is raised only on the one path that reaches
    /// the regular expression.
    pub fn matches(&self, value: &str, definition_path: &str) -> IndexResult<bool> {
        if self.matches_all() {
            return Ok(true);
        }
        if let Some(included) = &self.included_prefixes
            && included.iter().any(|prefix| value.starts_with(prefix))
        {
            return Ok(true);
        }
        if let Some(excluded) = &self.excluded_prefixes
            && excluded
                .iter()
                .any(|prefix| value.starts_with(prefix.as_str()) || prefix.starts_with(value))
        {
            return Ok(false);
        }
        match &self.regular_expression {
            None if self.included_prefixes.is_some() => Ok(false),
            None => Ok(true),
            Some(pattern) => pattern
                .compiled
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|compiled| compiled.matches(value))
                .map_err(|error| IndexError::ValuePatternFailed {
                    definition_path: definition_path.to_owned(),
                    pattern: pattern.source.clone(),
                    reason: error.to_string(),
                }),
        }
    }

    /// `ValuePattern.matchesAll(Set<String> values)`: true when the pattern
    /// admits everything or `values` is `None` (Oak's `null`, "every value in
    /// the index"); otherwise whether [`ValuePattern::matches`] admits every
    /// value, stopping at the first it rejects.
    ///
    /// `values` must arrive in the set's Java iteration order: only the
    /// first failure of the regular expression is reported, as Oak throws
    /// at the first value that reaches it.
    pub fn matches_all_values<I, S>(
        &self,
        values: Option<I>,
        definition_path: &str,
    ) -> IndexResult<bool>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let Some(values) = values else {
            return Ok(true);
        };
        if self.matches_all() {
            return Ok(true);
        }
        for value in values {
            if !self.matches(value.as_ref(), definition_path)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `ValuePattern.matchesPrefix(prefix)`, with `prefix` in Java's UTF-16
    /// units as [`longest_prefix`] produces it: a regular expression answers
    /// **false** whatever the prefix; no prefixes answer true; a `None` or
    /// empty prefix answers false; include prefixes answer whether the prefix
    /// starts with one of them (the excludes are then never consulted);
    /// otherwise an exclude that the prefix starts with, or that starts with
    /// the prefix, answers false.
    #[must_use]
    pub fn matches_prefix(&self, prefix: Option<&[u16]>) -> bool {
        if self.regular_expression.is_some() {
            return false;
        }
        if self.included_prefixes.is_none() && self.excluded_prefixes.is_none() {
            return true;
        }
        let Some(prefix) = prefix.filter(|prefix| !prefix.is_empty()) else {
            return false;
        };
        if let Some(included) = &self.included_prefixes {
            return included
                .iter()
                .any(|include| prefix.starts_with(&utf16(include)));
        }
        if let Some(excluded) = &self.excluded_prefixes {
            for exclude in excluded {
                let exclude = utf16(exclude);
                if prefix.starts_with(&exclude) || exclude.starts_with(prefix) {
                    return false;
                }
            }
        }
        true
    }
}

/// One `PropertyRestriction` on the property, as
/// `ValuePatternUtil.getLongestPrefix` sees it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PrefixRestriction<'a> {
    /// A `LIKE` restriction (`isLike`), carrying `first.getValue(STRING)`:
    /// the pattern text.
    Like(&'a str),
    /// Any other restriction, carrying its `first` and `last` bounds.
    Bounds {
        /// The lower bound, `first`, when there is one.
        first: Option<RestrictionBound<'a>>,
        /// The upper bound, `last`, when there is one.
        last: Option<RestrictionBound<'a>>,
    },
}

/// One bound of a [`PrefixRestriction::Bounds`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RestrictionBound<'a> {
    /// A single value, as `getValue(Type.STRING)` renders it.
    Value(&'a str),
    /// A multi-valued literal (`isArray()`), which makes the whole answer
    /// `null`.
    Array,
}

/// `ValuePatternUtil.getLongestPrefix(filter, property)`, over that
/// property's restrictions in `filter.getPropertyRestrictions(property)`
/// order (`docs/analysis/query-indexes.md` §2.2.3, step 6).
///
/// A `LIKE` contributes [`prefix_for_like`] (when it has one) and counts as
/// both a lower and an upper bound; any other restriction contributes its
/// `first` and then its `last`, and an array bound answers `None` at once.
/// Unless both a lower and an upper bound were seen the answer is `None`;
/// otherwise the first collected string is shortened one UTF-16 unit at a
/// time until every collected string starts with it, and an empty result
/// is `None`.
///
/// The answer is in UTF-16 units because Java's `substring` can stop inside
/// a surrogate pair, and [`ValuePattern::matches_prefix`] compares such a
/// prefix unit by unit.
#[must_use]
pub fn longest_prefix<'a>(
    restrictions: impl IntoIterator<Item = PrefixRestriction<'a>>,
) -> Option<Vec<u16>> {
    let mut saw_first = false;
    let mut saw_last = false;
    let mut collected: Vec<Vec<u16>> = Vec::new();
    for restriction in restrictions {
        match restriction {
            PrefixRestriction::Like(pattern) => {
                if let Some(prefix) = prefix_for_like(pattern) {
                    collected.push(prefix);
                    saw_first = true;
                    saw_last = true;
                }
            }
            PrefixRestriction::Bounds { first, last } => {
                if let Some(first) = first {
                    let RestrictionBound::Value(value) = first else {
                        return None;
                    };
                    collected.push(utf16(value));
                    saw_first = true;
                }
                if let Some(last) = last {
                    let RestrictionBound::Value(value) = last else {
                        return None;
                    };
                    collected.push(utf16(value));
                    saw_last = true;
                }
            }
        }
    }
    if !saw_first || !saw_last {
        return None;
    }
    let mut prefix = collected.first()?.clone();
    for value in &collected {
        while !value.starts_with(&prefix) {
            prefix.pop();
            if prefix.is_empty() {
                return None;
            }
        }
    }
    Some(prefix)
}

/// `ValuePatternUtil.getPrefixForLikeRestriction`: `None` when the pattern
/// starts with `%` or `_`; otherwise the units up to the first unescaped
/// `%` or `_`, with `\` escaping the unit after it (and a trailing `\`
/// contributing nothing).
#[must_use]
pub fn prefix_for_like(pattern: &str) -> Option<Vec<u16>> {
    if pattern.starts_with('%') || pattern.starts_with('_') {
        return None;
    }
    let mut prefix = Vec::new();
    let mut escape = false;
    for unit in pattern.encode_utf16() {
        if unit == u16::from(b'\\') && !escape {
            escape = true;
        } else {
            if !escape && (unit == u16::from(b'%') || unit == u16::from(b'_')) {
                break;
            }
            prefix.push(unit);
            escape = false;
        }
    }
    Some(prefix)
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

/// `ValuePattern.getStrings(NodeState, …)`: absent is `None`, an array is
/// read strictly as `STRINGS` (any other array type is an empty list), and a
/// single value strictly as a `STRING`.
fn read_prefixes_strictly(
    definition: &NodeState<'_>,
    property_name: &str,
    definition_path: &str,
) -> IndexResult<Option<Vec<String>>> {
    let Some(property) = definition.property(property_name)? else {
        return Ok(None);
    };
    if is_array(&property) {
        return Ok(Some(strict_strings(Some(&property)).unwrap_or_default()));
    }
    match strict_string(Some(&property)) {
        Some(text) => Ok(Some(vec![text.to_owned()])),
        None => Err(IndexError::NonStringPrefixValue {
            definition_path: definition_path.to_owned(),
            property_name: property_name.to_owned(),
        }),
    }
}

/// `ValuePattern.getStrings` over a builder: an array converts to strings, a
/// single value is read strictly as a `STRING`, and an absent property is
/// `None` — which is what makes `matchesAll` distinguish "no restriction"
/// from "an empty one".
fn read_prefixes(
    definition: &NodeState<'_>,
    property_name: &str,
    definition_path: &str,
    warnings: &mut Vec<IndexWarning>,
) -> IndexResult<Option<Vec<String>>> {
    let Some(property) = definition.property(property_name)? else {
        return Ok(None);
    };
    if is_array(&property) {
        note_query_side_disagreement(&property, property_name, warnings);
        return Ok(Some(crate::index::converting_strings(Some(&property))));
    }
    match strict_string(Some(&property)) {
        Some(text) => Ok(Some(vec![text.to_owned()])),
        None => Err(IndexError::NonStringPrefixValue {
            definition_path: definition_path.to_owned(),
            property_name: property_name.to_owned(),
        }),
    }
}

fn is_array(property: &PropertyState) -> bool {
    matches!(
        property.values,
        crate::content::node::PropertyValues::Multiple(_)
    )
}

/// The editor converts an array; the query side reads it strictly as
/// `STRINGS`. Where those disagree the consequence differs by property, and
/// the exclusion's is the one that loses data.
fn note_query_side_disagreement(
    property: &PropertyState,
    property_name: &str,
    warnings: &mut Vec<IndexWarning>,
) {
    if strict_strings(Some(property)).is_some() {
        return;
    }
    let stored_type = crate::index::stored_type_name(property);
    if property_name == "valueExcludedPrefixes" {
        warnings.push(IndexWarning::ExcludedPrefixesIgnoredByQueries { stored_type });
    } else {
        warnings.push(IndexWarning::IndexedButNeverSelected {
            property_name: property_name.to_owned(),
            stored_type,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{
        PrefixRestriction, RestrictionBound, ValuePattern, longest_prefix, prefix_for_like,
    };
    use crate::content::property::PropertyType;
    use crate::writer::content_edit::fixture::{self, Node};

    const PATH: &str = "/oak:index/test";

    fn prefixes(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn an_absent_pattern_admits_everything() {
        let pattern = ValuePattern::default();
        assert!(pattern.matches_all());
        assert!(pattern.matches("anything", PATH).expect("no refusal"));
    }

    #[test]
    fn an_include_prefix_wins_over_an_exclude_prefix() {
        let pattern = ValuePattern::new(Some(prefixes(&["ab"])), Some(prefixes(&["a"])), None);
        assert!(pattern.matches("abc", PATH).expect("no refusal"));
    }

    #[test]
    fn an_exclude_prefix_matches_in_either_direction() {
        let pattern = ValuePattern::new(None, Some(prefixes(&["abc"])), None);
        assert!(!pattern.matches("abcdef", PATH).expect("no refusal"));
        assert!(!pattern.matches("ab", PATH).expect("no refusal"));
        assert!(pattern.matches("b", PATH).expect("no refusal"));
    }

    #[test]
    fn include_prefixes_without_a_pattern_reject_everything_else() {
        let pattern = ValuePattern::new(Some(prefixes(&["ab"])), None, None);
        assert!(!pattern.matches("xy", PATH).expect("no refusal"));
    }

    #[test]
    fn a_regular_expression_is_evaluated_only_where_the_rule_reaches_it() {
        let pattern = ValuePattern::new(Some(prefixes(&["ab"])), None, Some("x.*".to_owned()));
        assert!(
            pattern
                .matches("abc", PATH)
                .expect("the include prefix short-circuits"),
            "an include prefix must win before the pattern is consulted"
        );
        assert!(pattern.matches("xy", PATH).expect("x.* matches xy"));
        assert!(
            !pattern
                .matches("yx", PATH)
                .expect("matches() is whole-input")
        );
    }

    #[test]
    fn an_invalid_regular_expression_fails_as_java_does() {
        let pattern = ValuePattern::new(None, None, Some("a(".to_owned()));
        assert!(matches!(
            pattern.compile_error(),
            Some(crate::regex::RegexError::Syntax(_))
        ));
        let error = pattern
            .matches("a", PATH)
            .expect_err("an invalid pattern cannot answer");
        assert!(
            matches!(error, crate::index::IndexError::ValuePatternFailed { .. }),
            "{error}"
        );
    }

    #[test]
    fn an_exclude_prefix_answers_before_the_pattern_is_reached() {
        let pattern = ValuePattern::new(None, Some(prefixes(&["x"])), Some("x.*".to_owned()));
        assert!(!pattern.matches("xy", PATH).expect("the exclusion answers"));
    }

    fn units(text: &str) -> Vec<u16> {
        text.encode_utf16().collect()
    }

    #[test]
    fn every_value_of_a_set_must_match_and_no_set_means_all_values() {
        // QI §8.1 #10: `valuePattern='a.*'` serves `[p]='abc'`, not `[p]='zzz'`.
        let pattern = ValuePattern::new(None, None, Some("a.*".to_owned()));
        assert!(
            pattern
                .matches_all_values(Some(["abc"]), PATH)
                .expect("no refusal")
        );
        assert!(
            !pattern
                .matches_all_values(Some(["zzz"]), PATH)
                .expect("no refusal")
        );
        assert!(
            !pattern
                .matches_all_values(Some(["abc", "zzz"]), PATH)
                .expect("no refusal")
        );
        assert!(
            pattern
                .matches_all_values(Some(Vec::<String>::new()), PATH)
                .expect("no refusal")
        );
        assert!(
            pattern
                .matches_all_values(None::<Vec<&str>>, PATH)
                .expect("null set")
        );
    }

    #[test]
    fn a_match_all_pattern_never_reaches_a_value() {
        assert!(
            ValuePattern::default()
                .matches_all_values(Some(["anything"]), PATH)
                .expect("no refusal")
        );
    }

    #[test]
    fn an_invalid_pattern_fails_at_the_first_value_that_reaches_it() {
        let pattern = ValuePattern::new(None, None, Some("a(".to_owned()));
        assert!(pattern.matches_all_values(Some(["a"]), PATH).is_err());
        assert!(
            pattern
                .matches_all_values(None::<Vec<&str>>, PATH)
                .expect("null set")
        );
    }

    #[test]
    fn a_regular_expression_never_admits_a_prefix() {
        // QI §8.1 #10: `[p] is not null` is not served by a regex index.
        let pattern = ValuePattern::new(None, None, Some("a.*".to_owned()));
        assert!(!pattern.matches_prefix(Some(&units("abc"))));
        assert!(!pattern.matches_prefix(None));
    }

    #[test]
    fn without_prefixes_any_prefix_is_admitted_even_none() {
        assert!(ValuePattern::default().matches_prefix(None));
        assert!(ValuePattern::default().matches_prefix(Some(&[])));
    }

    #[test]
    fn an_include_prefix_admits_only_prefixes_starting_with_it() {
        // QI §8.1 #10: `valueIncludedPrefixes=['ab']` serves `like 'abc%'`
        // but not `like 'a%'`.
        let pattern = ValuePattern::new(Some(prefixes(&["ab"])), None, None);
        assert!(pattern.matches_prefix(Some(&units("abc"))));
        assert!(!pattern.matches_prefix(Some(&units("a"))));
        assert!(!pattern.matches_prefix(None));
        assert!(!pattern.matches_prefix(Some(&[])));
    }

    #[test]
    fn include_prefixes_answer_without_consulting_the_excludes() {
        let pattern = ValuePattern::new(Some(prefixes(&["ab"])), Some(prefixes(&["abc"])), None);
        assert!(pattern.matches_prefix(Some(&units("abcd"))));
        let empty = ValuePattern::new(Some(Vec::new()), Some(prefixes(&["x"])), None);
        assert!(!empty.matches_prefix(Some(&units("abc"))));
    }

    #[test]
    fn an_exclude_prefix_rejects_a_prefix_in_either_direction() {
        let pattern = ValuePattern::new(None, Some(prefixes(&["abc"])), None);
        assert!(!pattern.matches_prefix(Some(&units("abcd"))));
        assert!(!pattern.matches_prefix(Some(&units("ab"))));
        assert!(pattern.matches_prefix(Some(&units("b"))));
    }

    #[test]
    fn the_like_prefix_stops_at_the_first_unescaped_wildcard() {
        assert_eq!(prefix_for_like("abc%"), Some(units("abc")));
        assert_eq!(prefix_for_like("abcdef"), Some(units("abcdef")));
        assert_eq!(prefix_for_like("abc_def"), Some(units("abc")));
        assert_eq!(prefix_for_like("%abc"), None);
        assert_eq!(prefix_for_like("_abc"), None);
        assert_eq!(prefix_for_like("abc\\%"), Some(units("abc%")));
        assert_eq!(prefix_for_like("abc\\_def%"), Some(units("abc_def")));
        assert_eq!(prefix_for_like("a\\\\b%"), Some(units("a\\b")));
        assert_eq!(prefix_for_like("ab\\"), Some(units("ab")));
        assert_eq!(prefix_for_like(""), Some(Vec::new()));
    }

    #[test]
    fn a_single_like_is_both_bounds() {
        assert_eq!(
            longest_prefix([PrefixRestriction::Like("abc%")]),
            Some(units("abc"))
        );
        assert_eq!(longest_prefix([PrefixRestriction::Like("%abc")]), None);
    }

    #[test]
    fn a_one_sided_range_has_no_prefix() {
        let lower = PrefixRestriction::Bounds {
            first: Some(RestrictionBound::Value("abc")),
            last: None,
        };
        assert_eq!(longest_prefix([lower]), None);
        assert_eq!(longest_prefix([]), None);
    }

    #[test]
    fn a_two_sided_range_answers_the_common_prefix() {
        let range = PrefixRestriction::Bounds {
            first: Some(RestrictionBound::Value("abcd")),
            last: Some(RestrictionBound::Value("abxy")),
        };
        assert_eq!(longest_prefix([range]), Some(units("ab")));
        let disjoint = PrefixRestriction::Bounds {
            first: Some(RestrictionBound::Value("a")),
            last: Some(RestrictionBound::Value("b")),
        };
        assert_eq!(longest_prefix([disjoint]), None);
    }

    #[test]
    fn bounds_from_separate_restrictions_combine() {
        let lower = PrefixRestriction::Bounds {
            first: Some(RestrictionBound::Value("abc")),
            last: None,
        };
        let upper = PrefixRestriction::Bounds {
            first: None,
            last: Some(RestrictionBound::Value("abd")),
        };
        assert_eq!(longest_prefix([lower, upper]), Some(units("ab")));
    }

    #[test]
    fn an_array_bound_answers_none_at_once() {
        let like = PrefixRestriction::Like("abc%");
        let array = PrefixRestriction::Bounds {
            first: Some(RestrictionBound::Array),
            last: None,
        };
        assert_eq!(longest_prefix([like, array]), None);
    }

    #[test]
    fn an_empty_first_value_is_an_empty_prefix_not_none() {
        // `prefix` starts as "" and every string starts with it, so Oak
        // returns "" — which `matchesPrefix` then treats as no prefix.
        let range = PrefixRestriction::Bounds {
            first: Some(RestrictionBound::Value("")),
            last: Some(RestrictionBound::Value("abc")),
        };
        assert_eq!(longest_prefix([range]), Some(Vec::new()));
    }

    #[test]
    fn the_prefix_is_shortened_by_utf16_units_and_may_split_a_surrogate_pair() {
        let range = PrefixRestriction::Bounds {
            first: Some(RestrictionBound::Value("a\u{1F600}")),
            last: Some(RestrictionBound::Value("a\u{1F601}")),
        };
        let prefix = longest_prefix([range]).expect("a common prefix");
        assert_eq!(prefix, vec![u16::from(b'a'), 0xD83D]);
        let include = ValuePattern::new(Some(vec!["a\u{1F600}".to_owned()]), None, None);
        assert!(!include.matches_prefix(Some(&prefix)));
        let exclude = ValuePattern::new(None, Some(vec!["a\u{1F600}".to_owned()]), None);
        assert!(!exclude.matches_prefix(Some(&prefix)));
    }

    fn definition_node(
        build: impl FnOnce(Node) -> Node,
        check: impl FnOnce(&crate::content::node::NodeState<'_>),
    ) {
        let mut writer = fixture::writer();
        let record = fixture::write(&mut writer, &build(Node::typed("oak:QueryIndexDefinition")));
        let store = writer.finish().expect("segments");
        check(&crate::content::node::NodeState::new(&store, record));
    }

    #[test]
    fn the_planner_reads_a_names_array_of_prefixes_as_empty_not_absent() {
        definition_node(
            |node| node.names("valueExcludedPrefixes", &["ab"]),
            |node| {
                let query = ValuePattern::from_definition_for_query(node, PATH).expect("readable");
                assert_eq!(query, ValuePattern::new(None, Some(Vec::new()), None));
                assert!(!query.matches_all());
                let mut warnings = Vec::new();
                let editor =
                    ValuePattern::from_definition(node, PATH, &mut warnings).expect("readable");
                assert_eq!(
                    editor,
                    ValuePattern::new(None, Some(prefixes(&["ab"])), None)
                );
            },
        );
    }

    #[test]
    fn the_planner_reads_strings_and_a_single_string_as_stored() {
        definition_node(
            |node| {
                node.multiple("valueIncludedPrefixes", PropertyType::String, &["a", "b"])
                    .string("valueExcludedPrefixes", "c")
                    .string("valuePattern", "x.*")
            },
            |node| {
                let query = ValuePattern::from_definition_for_query(node, PATH).expect("readable");
                assert_eq!(
                    query,
                    ValuePattern::new(
                        Some(prefixes(&["a", "b"])),
                        Some(prefixes(&["c"])),
                        Some("x.*".to_owned())
                    )
                );
            },
        );
    }

    #[test]
    fn the_planner_ignores_a_non_string_value_pattern_and_refuses_a_non_string_single_prefix() {
        definition_node(
            |node| node.prop("valuePattern", PropertyType::Name, "a"),
            |node| {
                let query = ValuePattern::from_definition_for_query(node, PATH).expect("readable");
                assert!(query.matches_all());
            },
        );
        definition_node(
            |node| node.prop("valueIncludedPrefixes", PropertyType::Name, "a"),
            |node| {
                let error = ValuePattern::from_definition_for_query(node, PATH)
                    .expect_err("Oak's singleton(null)");
                assert!(
                    matches!(error, crate::index::IndexError::NonStringPrefixValue { .. }),
                    "{error}"
                );
            },
        );
    }
}
