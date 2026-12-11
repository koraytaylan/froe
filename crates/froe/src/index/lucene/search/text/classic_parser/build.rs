//! What the classic grammar's actions build: `QueryParserBase`'s methods
//! under the `LUCENE_47` defaults Oak leaves in place (QI §6.7), and the
//! `QueryBuilder.createFieldQuery` they analyze terms through.
//!
//! Ported from the Apache-licensed `queryparser/classic/QueryParserBase.java`
//! and `util/QueryBuilder.java` of Lucene 4.7.2, as the image's `oak-lucene`
//! 1.90.0 embeds them. The defaults: the `OR` operator,
//! `lowercaseExpandedTerms`, no leading wildcard, phrase slop 0, fuzzy
//! minimum similarity 2 and prefix length 0, no range-term analysis, no
//! automatic phrases, and no date resolution — so a range endpoint that
//! parses as a date is still never converted: `DateTools.dateToString` with
//! a `null` resolution throws, and `getRangeQuery` swallows it.

use super::{ClassicParseError, Failure};
use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException};
use crate::index::lucene::search::api::{Occur, Query, Term};
use crate::index::lucene::search::scoring::multi_term::regexp::{self, RegexpError};
use crate::java::to_lower_case;
use crate::java_number::parse_float;

/// `QueryParserBase.CONJ_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Conjunction {
    /// `CONJ_NONE`.
    None,
    /// `CONJ_AND`.
    And,
    /// `CONJ_OR`.
    Or,
}

/// `QueryParserBase.MOD_*`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Modifier {
    /// `MOD_NONE`.
    None,
    /// `MOD_NOT`.
    Not,
    /// `MOD_REQ`.
    Req,
}

/// The `BooleanClause`s one `Query` production collects.
pub(super) type Clauses = Vec<(Query, Occur)>;

/// `FuzzyQuery.defaultMinSimilarity`: `MAXIMUM_SUPPORTED_DISTANCE`, 2.
const DEFAULT_MIN_SIMILARITY: f32 = 2.0;

/// `FuzzyQuery.defaultMaxExpansions`.
const DEFAULT_MAX_EXPANSIONS: i32 = 50;

/// The parser's configuration: the analyzer and the clause limit.
pub(super) struct Builder<'a> {
    /// `getAnalyzer()`.
    pub(super) analyzer: &'a Analyzer,
    /// `BooleanQuery.getMaxClauseCount()`.
    pub(super) max_clause_count: usize,
}

/// A `ParseException` with `message`, as the actions throw it.
fn parse_exception(message: &str) -> Failure {
    Failure::Parse(message.encode_utf16().collect())
}

/// `new Term(field, text)`: the text's UTF-8, an unpaired surrogate
/// written as U+FFFD.
fn term(field: &[u16], text: &[u16]) -> Term {
    Term {
        field: String::from_utf16_lossy(field),
        bytes: String::from_utf16_lossy(text).into_bytes(),
    }
}

/// `BooleanQuery.add`: `TooManyClauses` once the query holds
/// `maxClauseCount` clauses.
fn push_clause(
    clauses: &mut Clauses,
    query: Query,
    occur: Occur,
    max_clause_count: usize,
) -> Result<(), Failure> {
    if clauses.len() >= max_clause_count {
        return Err(Failure::TooManyClauses);
    }
    clauses.push((query, occur));
    Ok(())
}

/// A `BooleanQuery` over `clauses`.
const fn boolean(clauses: Clauses, disable_coord: bool) -> Query {
    Query::Boolean {
        clauses,
        disable_coord,
        minimum_should_match: 0,
        boost: 1.0,
    }
}

/// `new BooleanQuery(false)` with no clause: what `parse` returns for a
/// text that builds nothing.
pub(super) const fn empty_boolean() -> Query {
    boolean(Vec::new(), false)
}

/// `Query.setBoost`.
fn set_boost(query: &mut Query, value: f32) {
    match query {
        Query::Term { boost, .. }
        | Query::Boolean { boost, .. }
        | Query::Phrase { boost, .. }
        | Query::MultiPhrase { boost, .. }
        | Query::Prefix { boost, .. }
        | Query::Wildcard { boost, .. }
        | Query::TermRange { boost, .. }
        | Query::NumericRange { boost, .. }
        | Query::Fuzzy { boost, .. }
        | Query::Regexp { boost, .. }
        | Query::MatchAll { boost }
        | Query::ConstantScore { boost, .. }
        | Query::MoreLikeThis { boost, .. } => *boost = value,
    }
}

/// `Float.valueOf(text).floatValue()`, `None` where it throws.
fn float_value(text: &[u16]) -> Option<f32> {
    parse_float(&String::from_utf16_lossy(text)).ok()
}

/// `addClause(clauses, conj, mods, q)` under the `OR` operator.
pub(super) fn add_clause(
    clauses: &mut Clauses,
    conjunction: Conjunction,
    modifier: Modifier,
    query: Option<Query>,
) {
    // Introduced by AND: the preceding clause becomes required unless it
    // is prohibited. (The `OR` rewrite is the `AND` operator's.)
    if conjunction == Conjunction::And
        && let Some((_, occur)) = clauses.last_mut()
        && *occur != Occur::MustNot
    {
        *occur = Occur::Must;
    }
    // A query the analyzer filtered away adds nothing.
    let Some(query) = query else {
        return;
    };
    let prohibited = modifier == Modifier::Not;
    let required = modifier == Modifier::Req || (conjunction == Conjunction::And && !prohibited);
    // Required and prohibited together ("Clause cannot be both required and
    // prohibited") cannot arise: `required` excludes `prohibited`.
    let occur = if prohibited {
        Occur::MustNot
    } else if required {
        Occur::Must
    } else {
        Occur::Should
    };
    clauses.push((query, occur));
}

/// `getBooleanQuery(clauses)`: `null` without a clause, else a
/// `BooleanQuery` with coord.
pub(super) fn boolean_query(
    clauses: Clauses,
    max_clause_count: usize,
) -> Result<Option<Query>, Failure> {
    if clauses.is_empty() {
        return Ok(None);
    }
    if clauses.len() > max_clause_count {
        return Err(Failure::TooManyClauses);
    }
    Ok(Some(boolean(clauses, false)))
}

/// `handleBoost(q, boost)`: a `null` query stays `null`; an unparsable
/// boost (none reaches here: `NUMBER` is digits) leaves 1.
pub(super) fn handle_boost(mut query: Option<Query>, boost: Option<&[u16]>) -> Option<Query> {
    if let (Some(image), Some(query)) = (boost, query.as_mut()) {
        set_boost(query, float_value(image).unwrap_or(1.0));
    }
    query
}

/// `discardEscapeChar(input)`: a backslash keeps the next character, and
/// `\uXXXX` is the unit it names.
pub(super) fn discard_escape_char(input: &[u16]) -> Result<Vec<u16>, Failure> {
    let mut output = Vec::with_capacity(input.len());
    let mut last_was_escape = false;
    let mut multiplier: u32 = 0;
    let mut code_point: u32 = 0;
    for &unit in input {
        if multiplier > 0 {
            code_point += hex_to_int(unit)? * multiplier;
            multiplier >>= 4;
            if multiplier == 0 {
                // Four hex digits: at most 0xffff.
                output.push(u16::try_from(code_point).unwrap_or(u16::MAX));
                code_point = 0;
            }
        } else if last_was_escape {
            if unit == u16::from(b'u') {
                multiplier = 16 * 16 * 16;
            } else {
                output.push(unit);
            }
            last_was_escape = false;
        } else if unit == u16::from(b'\\') {
            last_was_escape = true;
        } else {
            output.push(unit);
        }
    }
    if multiplier > 0 {
        return Err(parse_exception("Truncated unicode escape sequence."));
    }
    if last_was_escape {
        return Err(parse_exception("Term can not end with escape character."));
    }
    Ok(output)
}

/// `hexToInt(c)`.
fn hex_to_int(unit: u16) -> Result<u32, Failure> {
    match unit {
        0x30..=0x39 => Ok(u32::from(unit - 0x30)),
        0x61..=0x66 => Ok(u32::from(unit - 0x61 + 10)),
        0x41..=0x46 => Ok(u32::from(unit - 0x41 + 10)),
        _ => {
            let mut message: Vec<u16> = "Non-hex character in Unicode escape sequence: "
                .encode_utf16()
                .collect();
            message.push(unit);
            Err(Failure::Parse(message))
        }
    }
}

/// The token kinds a bare term can be, as the grammar flags them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Bare {
    /// `TERM`, `NUMBER` or `BAREOPER`.
    Plain,
    /// `STAR` or `WILDTERM`.
    Wildcard,
    /// `PREFIXTERM`.
    Prefix,
    /// `REGEXPTERM`.
    Regexp,
}

impl Builder<'_> {
    /// `handleBareTokenQuery(field, term, fuzzySlop, prefix, wildcard,
    /// fuzzy, regexp)`. The unescaped image is computed first, whatever the
    /// kind, so a bad escape fails even a wildcard or a regexp.
    pub(super) fn bare_token(
        &self,
        field: &[u16],
        image: &[u16],
        bare: Bare,
        fuzzy_slop: Option<&[u16]>,
    ) -> Result<Option<Query>, Failure> {
        let term_image = discard_escape_char(image)?;
        match bare {
            Bare::Wildcard => wildcard_query(field, image).map(Some),
            Bare::Prefix => {
                let prefix = discard_escape_char(&image[..image.len() - 1])?;
                prefix_query(field, &prefix).map(Some)
            }
            Bare::Regexp => regexp_query(field, &image[1..image.len() - 1]).map(Some),
            Bare::Plain => match fuzzy_slop {
                Some(slop) => bare_fuzzy(field, slop, &term_image).map(Some),
                None => self.field_query(field, &term_image, false),
            },
        }
    }

    /// `handleQuotedTerm(field, term, fuzzySlop)`: the slop is the slop
    /// token's `Float.intValue()`, 0 where it does not parse.
    pub(super) fn quoted_term(
        &self,
        field: &[u16],
        image: &[u16],
        fuzzy_slop: Option<&[u16]>,
    ) -> Result<Option<Query>, Failure> {
        // `(int)` of a float: saturating, NaN to 0, as Rust's `as`.
        #[expect(clippy::cast_possible_truncation, reason = "Java's float-to-int")]
        let slop = fuzzy_slop
            .and_then(|slop| float_value(&slop[1..]))
            .map_or(0, |value| value as i32);
        let text = discard_escape_char(&image[1..image.len() - 1])?;
        let mut query = self.field_query(field, &text, true)?;
        if let Some(Query::Phrase { slop: set, .. } | Query::MultiPhrase { slop: set, .. }) =
            query.as_mut()
        {
            // `setSlop` throws, and `parse` does not catch it.
            if slop < 0 {
                return Err(Failure::Escaped(ClassicParseError::Java(
                    JavaException::illegal_argument("slop value cannot be negative"),
                )));
            }
            *set = slop;
        }
        Ok(query)
    }

    /// `getRangeQuery(field, part1, part2, startInclusive, endInclusive)`:
    /// the endpoints lower-cased under `en_US` (which lower-cases as
    /// `Locale.ROOT` does), never converted as dates (module docs), and
    /// kept as bytes (`analyzeRangeTerms` is off).
    pub(super) fn range_query(
        field: &[u16],
        lower: Option<&[u16]>,
        upper: Option<&[u16]>,
        include_lower: bool,
        include_upper: bool,
    ) -> Query {
        let bytes = |part: Option<&[u16]>| {
            part.map(|units| String::from_utf16_lossy(&to_lower_case(units)).into_bytes())
        };
        Query::TermRange {
            field: String::from_utf16_lossy(field),
            lower: bytes(lower),
            upper: bytes(upper),
            include_lower,
            include_upper,
            boost: 1.0,
        }
    }

    /// `getFieldQuery(field, text, quoted)`: `createFieldQuery(analyzer,
    /// SHOULD, field, text, quoted, phraseSlop = 0)`.
    fn field_query(
        &self,
        field: &[u16],
        text: &[u16],
        quoted: bool,
    ) -> Result<Option<Query>, Failure> {
        let field_name = String::from_utf16_lossy(field);
        let stream = self.analyzer.tokens_units(&field_name, text);
        if let Some(failure) = stream.failure {
            return match failure {
                // `CachingTokenFilter` fills its whole cache in the first
                // `incrementToken`, and `createFieldQuery` ignores the
                // `IOException` that ends it: no token is counted, so the
                // query is `null`. One from `reset` would be rethrown
                // wrapped instead; which one it was is unknown when no
                // token came first.
                AnalysisError::Java(exception) if exception.is_io_exception() => {
                    if stream.tokens.is_empty() {
                        Err(Failure::Escaped(ClassicParseError::Refused(
                            AnalysisError::Unsupported(format!(
                                "a query analyzer whose stream throws {exception} before its \
                                 first token, which Lucene's parser answers differently from \
                                 reset and from the first token"
                            )),
                        )))
                    } else {
                        Ok(None)
                    }
                }
                AnalysisError::Java(exception) => {
                    Err(Failure::Escaped(ClassicParseError::Java(exception)))
                }
                refusal => Err(Failure::Escaped(ClassicParseError::Refused(refusal))),
            };
        }
        let tokens = stream.tokens;
        let term_of = |index: usize| Term {
            field: field_name.clone(),
            bytes: tokens[index].term.as_bytes().to_vec(),
        };
        let term_query = |index: usize| Query::Term {
            term: term_of(index),
            boost: 1.0,
        };
        let increments: Vec<i32> = tokens
            .iter()
            .map(|token| token.position_increment)
            .collect();
        let several_at_same_position = increments.contains(&0);
        let position_count = increments
            .iter()
            .filter(|&&increment| increment != 0)
            .fold(0i32, |sum, &increment| sum.wrapping_add(increment));
        let max = self.max_clause_count;
        match tokens.len() {
            0 => return Ok(None),
            1 => return Ok(Some(term_query(0))),
            _ => {}
        }
        if several_at_same_position || !quoted {
            if position_count == 1 {
                // One position, with synonyms.
                let mut clauses = Vec::new();
                for index in 0..tokens.len() {
                    push_clause(&mut clauses, term_query(index), Occur::Should, max)?;
                }
                return Ok(Some(boolean(clauses, true)));
            }
            if !quoted {
                return self.several_positions(&increments, term_query).map(Some);
            }
            return Ok(Some(multi_phrase(&field_name, &increments, term_of)));
        }
        let mut terms = Vec::with_capacity(tokens.len());
        let mut positions = Vec::with_capacity(tokens.len());
        let mut position = -1i32;
        for (index, &increment) in increments.iter().enumerate() {
            position = position.wrapping_add(increment);
            terms.push(term_of(index));
            positions.push(position);
        }
        Ok(Some(Query::Phrase {
            terms,
            positions,
            slop: 0,
            boost: 1.0,
        }))
    }

    /// The unquoted text of several positions: one `SHOULD` clause per
    /// position, the terms of one position in a coord-less group.
    fn several_positions(
        &self,
        increments: &[i32],
        term_query: impl Fn(usize) -> Query,
    ) -> Result<Query, Failure> {
        let max = self.max_clause_count;
        let mut clauses = Vec::new();
        let mut current: Option<Query> = None;
        for (index, &increment) in increments.iter().enumerate() {
            if increment == 0 {
                let mut group = match current.take() {
                    Some(Query::Boolean { clauses, .. }) => clauses,
                    Some(previous) => vec![(previous, Occur::Should)],
                    None => {
                        // `add(null, SHOULD)`: a clause without a query,
                        // which no Lucene query over it survives.
                        return Err(Failure::Escaped(ClassicParseError::Refused(
                            AnalysisError::Unsupported(
                                "a query analyzer whose first token has position increment 0"
                                    .to_owned(),
                            ),
                        )));
                    }
                };
                push_clause(&mut group, term_query(index), Occur::Should, max)?;
                current = Some(boolean(group, true));
            } else {
                if let Some(previous) = current.take() {
                    push_clause(&mut clauses, previous, Occur::Should, max)?;
                }
                current = Some(term_query(index));
            }
        }
        if let Some(last) = current {
            push_clause(&mut clauses, last, Occur::Should, max)?;
        }
        Ok(boolean(clauses, false))
    }
}

/// A quoted text with several terms at one of several positions: a
/// `MultiPhraseQuery`, position increments on.
fn multi_phrase(field: &str, increments: &[i32], term_of: impl Fn(usize) -> Term) -> Query {
    let mut term_arrays = Vec::new();
    let mut positions = Vec::new();
    let mut pending: Vec<Term> = Vec::new();
    let mut position = -1i32;
    for (index, &increment) in increments.iter().enumerate() {
        if increment > 0 && !pending.is_empty() {
            term_arrays.push(std::mem::take(&mut pending));
            positions.push(position);
        }
        position = position.wrapping_add(increment);
        pending.push(term_of(index));
    }
    term_arrays.push(pending);
    positions.push(position);
    Query::MultiPhrase {
        field: Some(field.to_owned()),
        term_arrays,
        positions,
        slop: 0,
        boost: 1.0,
    }
}

/// `getWildcardQuery(field, termStr)`: `*:*` matches everything; a leading
/// `*` or `?` is refused (`allowLeadingWildcard` is off).
fn wildcard_query(field: &[u16], text: &[u16]) -> Result<Query, Failure> {
    let star = [u16::from(b'*')];
    if field == star && text == star {
        return Ok(Query::MatchAll { boost: 1.0 });
    }
    if matches!(text.first(), Some(&unit) if unit == u16::from(b'*') || unit == u16::from(b'?')) {
        return Err(parse_exception(
            "'*' or '?' not allowed as first character in WildcardQuery",
        ));
    }
    Ok(Query::Wildcard {
        term: term(field, &to_lower_case(text)),
        boost: 1.0,
    })
}

/// `getPrefixQuery(field, termStr)`.
fn prefix_query(field: &[u16], text: &[u16]) -> Result<Query, Failure> {
    if text.first() == Some(&u16::from(b'*')) {
        return Err(parse_exception(
            "'*' not allowed as first character in PrefixQuery",
        ));
    }
    Ok(Query::Prefix {
        prefix: term(field, &to_lower_case(text)),
        boost: 1.0,
    })
}

/// `getRegexpQuery(field, termStr)`: `new RegexpQuery(term)` parses the
/// term's text as a `RegExp` with `RegExp.ALL` and builds its automaton in
/// the constructor, so a bad expression throws out of the parse unwrapped.
fn regexp_query(field: &[u16], text: &[u16]) -> Result<Query, Failure> {
    let term = term(field, &to_lower_case(text));
    // `term.text()`: the bytes back as a string.
    let units: Vec<u16> = String::from_utf8_lossy(&term.bytes)
        .encode_utf16()
        .collect();
    if let Err(error) = regexp::parse(&units).and_then(|expression| expression.to_automaton()) {
        let exception = match error {
            RegexpError::IllegalArgument(Some(message)) => JavaException::illegal_argument(message),
            RegexpError::IllegalArgument(None) => {
                JavaException::without_message("java.lang.IllegalArgumentException")
            }
            RegexpError::NumberFormat(message) => {
                JavaException::new("java.lang.NumberFormatException", message)
            }
            RegexpError::TooDeep => {
                return Err(Failure::Escaped(ClassicParseError::Bound {
                    rule: "R-query-stack-depth",
                    message: error.to_string(),
                }));
            }
            RegexpError::TooComplex => {
                return Err(Failure::Escaped(ClassicParseError::Bound {
                    rule: "R-query-heap",
                    message: error.to_string(),
                }));
            }
        };
        return Err(Failure::Escaped(ClassicParseError::Java(exception)));
    }
    Ok(Query::Regexp { term, boost: 1.0 })
}

/// `handleBareFuzzy(field, fuzzySlop, termImage)`: the minimum similarity
/// is the slop token's float, 2 where it does not parse.
fn bare_fuzzy(field: &[u16], slop: &[u16], text: &[u16]) -> Result<Query, Failure> {
    let similarity = float_value(&slop[1..]).unwrap_or(DEFAULT_MIN_SIMILARITY);
    if similarity < 0.0 {
        return Err(parse_exception(
            "Minimum similarity for a FuzzyQuery has to be between 0.0f and 1.0f !",
        ));
    }
    // `fms != (int) fms`: the int widened back to float.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_precision_loss,
        clippy::float_cmp,
        reason = "Java's float-to-int and int-to-float"
    )]
    let fractional = similarity >= 1.0 && similarity != (similarity as i32) as f32;
    if fractional {
        return Err(parse_exception(
            "Fractional edit distances are not allowed!",
        ));
    }
    // `getFuzzyQuery` lower-cases, then `newFuzzyQuery` counts the code
    // points of `term.text()`.
    let term = term(field, &to_lower_case(text));
    let length = String::from_utf8_lossy(&term.bytes).chars().count();
    Ok(Query::Fuzzy {
        term,
        max_edits: float_to_edits(similarity, length),
        prefix_length: 0,
        max_expansions: DEFAULT_MAX_EXPANSIONS,
        transpositions: true,
        boost: 1.0,
    })
}

/// `FuzzyQuery.floatToEdits(minimumSimilarity, termLen)`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "Java's casts"
)]
fn float_to_edits(similarity: f32, length: usize) -> i32 {
    if similarity >= 1.0 {
        similarity.min(2.0) as i32
    } else if similarity == 0.0 {
        0
    } else {
        // `(int) ((1D - minimumSimilarity) * termLen)`, NaN to 0.
        (((1.0 - f64::from(similarity)) * length as f64) as i32).min(2)
    }
}
