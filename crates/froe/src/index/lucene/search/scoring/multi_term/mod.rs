//! Lucene 4.7.2's multi-term queries: the terms the prefix, wildcard,
//! regular-expression, fuzzy (Levenshtein automata), term-range and
//! numeric-range queries accept, and their rewrites into boolean or
//! constant-score queries, raising `TooManyClauses` past the boolean
//! clause limit.
//!
//! QI §5.6 and §8.4 specify it; the classes are ported from the
//! Apache-licensed `search/{MultiTermQuery,PrefixQuery,PrefixTermsEnum,
//! WildcardQuery,RegexpQuery,AutomatonQuery,TermRangeQuery,
//! TermRangeTermsEnum,NumericRangeQuery,FuzzyQuery,FuzzyTermsEnum}.java`
//! and `index/{FilteredTermsEnum,SingleTermsEnum}.java` that `oak-lucene`
//! 1.90.0 vendors. Every comparison of terms is on their bytes, unsigned
//! (`BytesRef.getUTF8SortedAsUnicodeComparator`); where a class reads the
//! term as text it reads `Term.text()`, compared and measured in exact
//! UTF-16 units.
//!
//! * [`AcceptedTerms`] — which terms of a leaf one query accepts, in term
//!   order, with each term's `BoostAttribute`; [`WildcardPattern`] — a
//!   wildcard query's pattern, matched directly rather than through an
//!   automaton;
//! * `automaton` — code-point automata and the bytes a compiled automaton
//!   accepts;
//! * `regexp` — `RegExp`'s parser and languages;
//! * `levenshtein` — the fuzzy query's edit distances and boosts;
//! * `numeric_range` — the numeric range's prefix-coded sub-ranges;
//! * `rewrite` — `CONSTANT_SCORE_AUTO_REWRITE_DEFAULT`,
//!   `TopTermsScoringBooleanQueryRewrite` and
//!   `SCORING_BOOLEAN_QUERY_REWRITE`, and the hooks the query rewrite
//!   (`query_text::rewrite`) and the fallback highlighter take.
//!
//! `tests/fixtures/lucene-multi-term` holds the image jar's answers this
//! module is checked against.
#![allow(
    dead_code,
    reason = "the searcher (1348) and the excerpts (1359) are the callers"
)]

mod automaton;
pub(crate) mod levenshtein;
mod numeric_range;
pub(crate) mod regexp;
mod rewrite;

#[allow(
    unused_imports,
    reason = "the searcher (1348) and the excerpts (1359) are the callers"
)]
pub(crate) use rewrite::{DEFAULT_MAX_CLAUSE_COUNT, MultiTermRewriter, scoring_rewrite};

use crate::index::lucene::search::api::{
    LeafReaderView, NumericBounds, Query, SearchError, SeekStatus, TermsEnum,
};
use crate::index::lucene::search::text::query_text::term_text;
use crate::java_text::JavaText;

use automaton::{
    Dfa, PrefixForm, code_points_of_units, decode_code_points, encode_code_points, java_utf8,
};
use levenshtein::{Edits, FuzzyTerms, MAXIMUM_SUPPORTED_DISTANCE};
use numeric_range::{TermRange, term_ranges};

/// Whether a term visitor wants more terms (`TermCollector.collect`'s
/// answer).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Visit {
    /// Go on.
    Continue,
    /// Stop the whole collection, every later leaf included.
    Stop,
}

/// What [`AcceptedTerms::visit`] calls per accepted term: its bytes, its
/// `docFreq` and its `BoostAttribute`.
pub(crate) type TermVisitor<'v> = dyn FnMut(&[u8], i32, f32) -> Result<Visit, SearchError> + 'v;

/// The terms one multi-term query accepts in its field: its
/// `getTermsEnum`, compiled once and run against each leaf.
#[derive(Clone, Debug)]
pub(crate) struct AcceptedTerms {
    /// The field, exactly: one holding an unpaired surrogate names no
    /// field of the index (every field name is valid text), so it has no
    /// terms; the rewritten query's terms keep it.
    field: JavaText,
    acceptance: Acceptance,
}

#[derive(Clone, Debug)]
enum Acceptance {
    /// `TermsEnum.EMPTY` and `CompiledAutomaton`'s `NONE`.
    Nothing,
    /// The field's whole enum: `ALL`, an empty prefix, an open range.
    Every,
    /// `PrefixTermsEnum` and `CompiledAutomaton`'s `PREFIX`: the terms
    /// whose bytes start with these, UTF-8 or not.
    Prefix(Vec<u8>),
    /// `TermRangeTermsEnum`.
    Range {
        lower: Vec<u8>,
        include_lower: bool,
        upper: Option<Vec<u8>>,
        include_upper: bool,
    },
    /// `NumericRangeTermsEnum`: the terms within any sub-range.
    Numeric(Vec<TermRange>),
    /// `CompiledAutomaton`'s `NORMAL` (and `SINGLE`) for a regular
    /// expression: the terms whose code points it accepts, all starting
    /// with `prefix`.
    Automaton { automaton: Dfa, prefix: Vec<u8> },
    /// The same for a wildcard pattern.
    Wildcard {
        pattern: WildcardPattern,
        prefix: Vec<u8>,
    },
    /// `FuzzyTermsEnum` or its `SingleTermsEnum`.
    Fuzzy(FuzzyTerms),
}

/// What the enumeration does with one term.
enum Decision {
    Accept(f32),
    Skip,
    SeekTo(Vec<u8>),
    End,
}

impl AcceptedTerms {
    /// The terms `query` accepts, or `None` when it is not a multi-term
    /// query.
    ///
    /// # Errors
    ///
    /// [`SearchError::Parse`] with Java's message for what the query's
    /// constructor rejects (a malformed regular expression, a fuzzy
    /// distance outside 0–2, a negative prefix or expansion count, a
    /// precision step below 1); [`SearchError::Refused`] for a regular
    /// expression past froe's nesting bound (`R-query-stack-depth`) or
    /// automaton state bound (`R-query-heap`).
    pub(crate) fn of(query: &Query) -> Result<Option<Self>, SearchError> {
        let (field, acceptance) = match query {
            Query::Prefix { prefix, .. } => (
                prefix.field.clone(),
                prefix_acceptance(prefix.bytes.clone()),
            ),
            Query::Wildcard { term, .. } => (term.field.clone(), wildcard_acceptance(&term.bytes)),
            Query::Regexp { term, .. } => (term.field.clone(), regexp_acceptance(&term.bytes)?),
            Query::TermRange {
                field,
                lower,
                upper,
                include_lower,
                include_upper,
                ..
            } => (
                field.clone(),
                range_acceptance(
                    lower.as_deref(),
                    upper.as_deref(),
                    *include_lower,
                    *include_upper,
                ),
            ),
            Query::NumericRange {
                field,
                precision_step,
                bounds,
                min_inclusive,
                max_inclusive,
                ..
            } => (
                JavaText::from(field),
                numeric_acceptance(*bounds, *precision_step, *min_inclusive, *max_inclusive)?,
            ),
            Query::Fuzzy {
                term,
                max_edits,
                prefix_length,
                max_expansions,
                transpositions,
                ..
            } => (
                term.field.clone(),
                fuzzy_acceptance(
                    &term.bytes,
                    *max_edits,
                    *prefix_length,
                    *max_expansions,
                    *transpositions,
                )?,
            ),
            _ => return Ok(None),
        };
        Ok(Some(Self { field, acceptance }))
    }

    /// `TermCollectingRewrite.collectTerms` over one leaf: calls `visitor`
    /// with each accepted term of the field, in term order, its
    /// `docFreq` (deleted documents counted) and its boost, until the
    /// visitor stops.
    ///
    /// # Errors
    ///
    /// What reading the leaf's terms raises, and what the visitor does.
    pub(crate) fn visit(
        &self,
        leaf: &dyn LeafReaderView,
        visitor: &mut TermVisitor<'_>,
    ) -> Result<Visit, SearchError> {
        let start = match self.start() {
            Start::Nothing => return Ok(Visit::Continue),
            start => start,
        };
        let Some(field) = self.field.as_str() else {
            return Ok(Visit::Continue);
        };
        let Some(mut terms) = leaf.terms(field)? else {
            return Ok(Visit::Continue);
        };
        let mut current = match start {
            Start::Seek(target) => seek(terms.as_mut(), &target)?,
            _ => terms.next()?.map(<[u8]>::to_vec),
        };
        let mut numeric_range = 0;
        while let Some(term) = current {
            current = match self.decide(&term, &mut numeric_range) {
                Decision::Accept(boost) => {
                    if visitor(&term, terms.doc_freq(), boost)? == Visit::Stop {
                        return Ok(Visit::Stop);
                    }
                    terms.next()?.map(<[u8]>::to_vec)
                }
                Decision::Skip => terms.next()?.map(<[u8]>::to_vec),
                Decision::SeekTo(target) => seek(terms.as_mut(), &target)?,
                Decision::End => None,
            };
        }
        Ok(Visit::Continue)
    }

    /// `FilteredTermsEnum`'s initial seek term.
    fn start(&self) -> Start {
        match &self.acceptance {
            Acceptance::Nothing => Start::Nothing,
            Acceptance::Numeric(ranges) => ranges
                .first()
                .map_or(Start::Nothing, |(lower, _)| Start::Seek(lower.clone())),
            Acceptance::Every => Start::First,
            Acceptance::Prefix(prefix)
            | Acceptance::Automaton { prefix, .. }
            | Acceptance::Wildcard { prefix, .. } => Start::Seek(prefix.clone()),
            Acceptance::Range { lower, .. } => Start::Seek(lower.clone()),
            Acceptance::Fuzzy(fuzzy) => Start::Seek(fuzzy.seek_prefix()),
        }
    }

    /// `accept(term)`. `numeric_range` is the numeric enum's current
    /// sub-range.
    fn decide(&self, term: &[u8], numeric_range: &mut usize) -> Decision {
        match &self.acceptance {
            Acceptance::Nothing => Decision::End,
            Acceptance::Every => Decision::Accept(1.0),
            Acceptance::Prefix(prefix) => accept_prefixed(term, prefix, || Some(1.0)),
            Acceptance::Range {
                lower,
                include_lower,
                upper,
                include_upper,
            } => decide_range(
                term,
                lower,
                *include_lower,
                upper.as_deref(),
                *include_upper,
            ),
            Acceptance::Numeric(ranges) => decide_numeric(term, ranges, numeric_range),
            Acceptance::Automaton { automaton, prefix } => accept_prefixed(term, prefix, || {
                decode_code_points(term)
                    .filter(|code_points| automaton.accepts(code_points))
                    .map(|_| 1.0)
            }),
            Acceptance::Wildcard { pattern, prefix } => accept_prefixed(term, prefix, || {
                decode_code_points(term)
                    .filter(|code_points| pattern.matches(code_points))
                    .map(|_| 1.0)
            }),
            Acceptance::Fuzzy(fuzzy @ FuzzyTerms::Exact(_)) => {
                fuzzy.boost(term).map_or(Decision::End, Decision::Accept)
            }
            Acceptance::Fuzzy(fuzzy) => {
                accept_prefixed(term, &fuzzy.seek_prefix(), || fuzzy.boost(term))
            }
        }
    }
}

/// Where an enumeration begins.
enum Start {
    Nothing,
    First,
    Seek(Vec<u8>),
}

/// `seekCeil(target)`: the term the enum lands on, if any.
fn seek(terms: &mut dyn TermsEnum, target: &[u8]) -> Result<Option<Vec<u8>>, SearchError> {
    Ok(match terms.seek_ceil(target)? {
        SeekStatus::End => None,
        SeekStatus::Found | SeekStatus::NotFound => Some(terms.term().to_vec()),
    })
}

/// Ends past the terms starting with `prefix`; otherwise accepts with the
/// boost `boost` answers, or skips.
fn accept_prefixed(term: &[u8], prefix: &[u8], boost: impl FnOnce() -> Option<f32>) -> Decision {
    if !term.starts_with(prefix) {
        return Decision::End;
    }
    boost().map_or(Decision::Skip, Decision::Accept)
}

/// `TermRangeTermsEnum.accept`.
fn decide_range(
    term: &[u8],
    lower: &[u8],
    include_lower: bool,
    upper: Option<&[u8]>,
    include_upper: bool,
) -> Decision {
    if !include_lower && term == lower {
        return Decision::Skip;
    }
    if let Some(upper) = upper {
        let past = match upper.cmp(term) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Equal => !include_upper,
            std::cmp::Ordering::Greater => false,
        };
        if past {
            return Decision::End;
        }
    }
    Decision::Accept(1.0)
}

/// `NumericRangeTermsEnum.accept`: moves to the sub-range the term may lie
/// in, seeking to its lower bound when the term falls between two.
fn decide_numeric(term: &[u8], ranges: &[TermRange], current: &mut usize) -> Decision {
    while ranges
        .get(*current)
        .is_some_and(|(_, upper)| term > upper.as_slice())
    {
        *current += 1;
    }
    match ranges.get(*current) {
        None => Decision::End,
        Some((lower, _)) if term < lower.as_slice() => Decision::SeekTo(lower.clone()),
        Some(_) => Decision::Accept(1.0),
    }
}

/// `PrefixQuery.getTermsEnum`.
fn prefix_acceptance(prefix: Vec<u8>) -> Acceptance {
    if prefix.is_empty() {
        Acceptance::Every
    } else {
        Acceptance::Prefix(prefix)
    }
}

/// `WildcardQuery`: the pattern is `term.text()`.
fn wildcard_acceptance(bytes: &[u8]) -> Acceptance {
    let units: Vec<u16> = term_text(bytes).encode_utf16().collect();
    let pattern = WildcardPattern::parse(&units);
    let literals = pattern.literal_prefix();
    match pattern.prefix_form() {
        PrefixForm::PrefixThenAnything => prefix_acceptance(java_utf8(&literals)),
        PrefixForm::Other => Acceptance::Wildcard {
            prefix: encode_code_points(&literals),
            pattern,
        },
    }
}

/// `RegexpQuery`: `new RegExp(term.text(), RegExp.ALL).toAutomaton(provider)`
/// compiled by `CompiledAutomaton`.
fn regexp_acceptance(bytes: &[u8]) -> Result<Acceptance, SearchError> {
    let units: Vec<u16> = term_text(bytes).encode_utf16().collect();
    let automaton = regexp::parse(&units)
        .and_then(|expression| expression.to_automaton())
        .map_err(|error| match error {
            regexp::RegexpError::TooDeep => SearchError::Refused {
                rule: "R-query-stack-depth",
                message: error.to_string(),
            },
            regexp::RegexpError::TooComplex => SearchError::Refused {
                rule: "R-query-heap",
                message: error.to_string(),
            },
            _ => SearchError::Parse(error.to_string()),
        })?;
    if automaton.is_empty() {
        return Ok(Acceptance::Nothing);
    }
    let (prefix, form) = automaton.common_prefix();
    Ok(match form {
        PrefixForm::PrefixThenAnything => prefix_acceptance(java_utf8(&prefix)),
        PrefixForm::Other => Acceptance::Automaton {
            prefix: encode_code_points(&prefix),
            automaton,
        },
    })
}

/// `TermRangeQuery.getTermsEnum`.
fn range_acceptance(
    lower: Option<&[u8]>,
    upper: Option<&[u8]>,
    include_lower: bool,
    include_upper: bool,
) -> Acceptance {
    if let (Some(lower), Some(upper)) = (lower, upper)
        && lower > upper
    {
        return Acceptance::Nothing;
    }
    let open_below = lower.is_none_or(|lower| include_lower && lower.is_empty());
    if open_below && upper.is_none() {
        return Acceptance::Every;
    }
    // A missing lower bound is the empty term, included.
    Acceptance::Range {
        lower: lower.unwrap_or_default().to_vec(),
        include_lower: include_lower || lower.is_none(),
        upper: upper.map(<[u8]>::to_vec),
        include_upper: include_upper || upper.is_none(),
    }
}

/// `NumericRangeQuery`: its constructor's check, then the sub-ranges.
fn numeric_acceptance(
    bounds: NumericBounds,
    precision_step: i32,
    min_inclusive: bool,
    max_inclusive: bool,
) -> Result<Acceptance, SearchError> {
    let precision_step = u32::try_from(precision_step)
        .ok()
        .filter(|&step| step >= 1)
        .ok_or_else(|| SearchError::Parse("precisionStep must be >=1".to_owned()))?;
    let ranges = term_ranges(bounds, precision_step, min_inclusive, max_inclusive);
    Ok(if ranges.is_empty() {
        Acceptance::Nothing
    } else {
        Acceptance::Numeric(ranges)
    })
}

/// `FuzzyQuery`: its constructor's checks, then `getTermsEnum`.
fn fuzzy_acceptance(
    bytes: &[u8],
    max_edits: i32,
    prefix_length: i32,
    max_expansions: i32,
    transpositions: bool,
) -> Result<Acceptance, SearchError> {
    let max_edits = u32::try_from(max_edits)
        .ok()
        .filter(|&edits| edits <= MAXIMUM_SUPPORTED_DISTANCE)
        .ok_or_else(|| {
            SearchError::Parse(format!(
                "maxEdits must be between 0 and {MAXIMUM_SUPPORTED_DISTANCE}"
            ))
        })?;
    let prefix_length = usize::try_from(prefix_length)
        .map_err(|_| SearchError::Parse("prefixLength cannot be negative.".to_owned()))?;
    if max_expansions < 0 {
        return Err(SearchError::Parse(
            "maxExpansions cannot be negative.".to_owned(),
        ));
    }
    let units: Vec<u16> = term_text(bytes).encode_utf16().collect();
    let edits = if transpositions {
        Edits::WithTranspositions
    } else {
        Edits::Levenshtein
    };
    Ok(Acceptance::Fuzzy(FuzzyTerms::new(
        bytes,
        &units,
        max_edits,
        prefix_length,
        edits,
    )))
}

/// One element of a `WildcardQuery` pattern (`WildcardQuery.toAutomaton`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WildcardElement {
    /// A code point matched literally: any but `*` and `?`, or the one a
    /// `\` escapes (a trailing `\` is itself literal).
    Literal(u32),
    /// `?`: any one code point.
    AnyChar,
    /// `*`: any string.
    AnyString,
}

/// A `WildcardQuery` pattern over the code points of `term.text()`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WildcardPattern {
    elements: Vec<WildcardElement>,
}

impl WildcardPattern {
    /// `WildcardQuery.toAutomaton`'s reading of the pattern's UTF-16 units.
    pub(crate) fn parse(units: &[u16]) -> Self {
        let code_points = code_points_of_units(units);
        let mut elements = Vec::with_capacity(code_points.len());
        let mut at = 0;
        while at < code_points.len() {
            let element = match code_points[at] {
                0x2A => WildcardElement::AnyString,
                0x3F => WildcardElement::AnyChar,
                0x5C if at + 1 < code_points.len() => {
                    at += 1;
                    WildcardElement::Literal(code_points[at])
                }
                literal => WildcardElement::Literal(literal),
            };
            elements.push(element);
            at += 1;
        }
        Self { elements }
    }

    /// The leading literals, the common prefix of every match.
    pub(crate) fn literal_prefix(&self) -> Vec<u32> {
        self.elements
            .iter()
            .map_while(|element| match element {
                WildcardElement::Literal(code_point) => Some(*code_point),
                _ => None,
            })
            .collect()
    }

    /// Whether the pattern is its leading literals followed by `*`s only
    /// (at least one): the language `p·Σ*`.
    pub(crate) fn prefix_form(&self) -> PrefixForm {
        let literals = self.literal_prefix().len();
        let tail = &self.elements[literals..];
        if !tail.is_empty()
            && tail
                .iter()
                .all(|element| *element == WildcardElement::AnyString)
        {
            PrefixForm::PrefixThenAnything
        } else {
            PrefixForm::Other
        }
    }

    /// Whether the pattern matches `code_points`: the classic glob match,
    /// resuming after the most recent `*` on a mismatch.
    pub(crate) fn matches(&self, code_points: &[u32]) -> bool {
        let elements = &self.elements;
        let (mut element, mut position) = (0, 0);
        let mut resume: Option<(usize, usize)> = None;
        while position < code_points.len() {
            match elements.get(element) {
                Some(WildcardElement::AnyString) => {
                    resume = Some((element, position));
                    element += 1;
                    continue;
                }
                Some(WildcardElement::AnyChar) => {
                    element += 1;
                    position += 1;
                    continue;
                }
                Some(WildcardElement::Literal(literal)) if *literal == code_points[position] => {
                    element += 1;
                    position += 1;
                    continue;
                }
                _ => {}
            }
            let Some((star, consumed)) = resume else {
                return false;
            };
            resume = Some((star, consumed + 1));
            element = star + 1;
            position = consumed + 1;
        }
        elements[element..]
            .iter()
            .all(|element| *element == WildcardElement::AnyString)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code_points(text: &str) -> Vec<u32> {
        text.chars().map(u32::from).collect()
    }

    #[test]
    fn wildcards_match_code_points_and_escape_with_a_backslash() {
        let pattern = |text: &str| WildcardPattern::parse(&text.encode_utf16().collect::<Vec<_>>());
        assert!(
            pattern("a*c").matches(&code_points("abbc"))
                && !pattern("a*c").matches(&code_points("abcb"))
        );
        assert!(
            pattern("a?").matches(&code_points("a\u{1d538}"))
                && !pattern("a?").matches(&code_points("a"))
        );
        assert!(
            pattern("a\\*").matches(&code_points("a*"))
                && !pattern("a\\*").matches(&code_points("ab"))
        );
        assert!(pattern("a\\").matches(&code_points("a\\")));
        assert!(
            pattern("*a*b").matches(&code_points("xaxab"))
                && !pattern("*a*b").matches(&code_points("ba"))
        );
        assert_eq!(
            pattern("ab**").prefix_form(),
            PrefixForm::PrefixThenAnything
        );
        assert_eq!(pattern("ab*?").prefix_form(), PrefixForm::Other);
        assert_eq!(pattern("ab").prefix_form(), PrefixForm::Other);
        assert_eq!(pattern("ab?*").literal_prefix(), code_points("ab"));
    }
}
