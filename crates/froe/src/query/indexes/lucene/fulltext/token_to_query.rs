//! `LucenePropertyIndex.tokenToQuery`, both overloads (QI §4.5.1–§4.5.3),
//! and `FulltextIndex.rewriteQueryText` (QI §4.5.4).
//!
//! Ported from Oak 1.90.0 `oak-lucene` `LucenePropertyIndex`
//! (`tokenToQuery`) and `oak-search` `FulltextIndex` (`rewriteQueryText`,
//! `QUERY_OPERATORS`) and `FulltextIndexConstants.DYNAMIC_BOOST_WEIGHT`,
//! Apache-2.0, read at the `jackrabbit-oak-1.90.0` tag.
//!
//! The parser itself is task 1350's
//! [`standard_parser`](crate::index::lucene::search::text::standard_parser),
//! called with the image's limits; its outcomes map to Oak's as
//! [`parse_error`] states.

use super::field_names::{FULLTEXT, SIMILARITY_TAGS, analyzed_field_name};
use super::{FullTextPlan, boolean, set_boost, too_many_clauses};
use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException, unsupported_rule};
use crate::index::lucene::search::api::{Occur, Query};
use crate::index::lucene::search::text::standard_parser::{
    ParserLimits, StandardParseError, parse_units_in,
};
use crate::java_text::JavaText;
use crate::query::QueryError;
use crate::query::model::settings::Settings;

/// `FulltextIndexConstants.DYNAMIC_BOOST_WEIGHT`.
const DYNAMIC_BOOST_WEIGHT: f32 = 0.0001;

/// `FulltextIndex.QUERY_OPERATORS`: the characters `rewriteQueryText`
/// escapes.
const QUERY_OPERATORS: [u16; 6] = [
    b':' as u16,
    b'/' as u16,
    b'!' as u16,
    b'&' as u16,
    b'|' as u16,
    b'=' as u16,
];

/// The 5-argument `tokenToQuery(text, fieldName, pr, analyzer, augmentor)`
/// (QI §4.5.1).
///
/// For `:fulltext` with node-scope analyzed properties, a `BooleanQuery`
/// of one `SHOULD` query per property, in rule order, on `full:<name>`
/// with its boost set to the property's, then the unboosted `:fulltext`
/// query; otherwise the field's own query. For `:fulltext` with
/// `dynamicBoostLite`, that is then the first `SHOULD` beside the
/// `simtags` query boosted by `1.0E-4`. The image's augmentor
/// (`FulltextQueryTermsProvider.DEFAULT`, no provider being bound in
/// stock Sling) adds nothing.
pub(super) fn token_to_query_for_plan(
    text: &[u16],
    field: &JavaText,
    plan: &dyn FullTextPlan,
    analyzer: &Analyzer,
    settings: &Settings,
) -> Result<Query, QueryError> {
    let properties = plan.node_scope_analyzed_properties();
    let full_text = field == FULLTEXT;
    let query = if full_text && !properties.is_empty() {
        let mut clauses = Vec::new();
        for property in properties {
            let mut query = token_to_query(
                text,
                &analyzed_field_name(&property.name).into(),
                analyzer,
                settings,
            )?;
            set_boost(&mut query, property.boost);
            add_clause(&mut clauses, query, Occur::Should, settings)?;
        }
        let query = token_to_query(text, field, analyzer, settings)?;
        add_clause(&mut clauses, query, Occur::Should, settings)?;
        boolean(clauses)
    } else {
        token_to_query(text, field, analyzer, settings)?
    };
    if full_text && plan.dynamic_boost_lite() {
        let mut tags = token_to_query(text, &SIMILARITY_TAGS.into(), analyzer, settings)?;
        set_boost(&mut tags, DYNAMIC_BOOST_WEIGHT);
        return Ok(boolean(vec![(query, Occur::Should), (tags, Occur::Should)]));
    }
    Ok(query)
}

/// `BooleanQuery.add(query, occur)`, which throws `TooManyClauses` when
/// the query already holds `maxClauseCount` clauses.
pub(super) fn add_clause(
    clauses: &mut Vec<(Query, Occur)>,
    query: Query,
    occur: Occur,
    settings: &Settings,
) -> Result<(), QueryError> {
    if clauses.len() >= settings.boolean_clause_limit {
        return Err(too_many_clauses(settings));
    }
    clauses.push((query, occur));
    Ok(())
}

/// The 3-argument `tokenToQuery(text, fieldName, analyzer)` (QI §4.5.2):
/// `rewriteQueryText`, then a `StandardQueryParser(analyzer)` allowing a
/// leading wildcard with the default operator `AND`, parsing under the
/// image's nesting and clause limits.
///
/// # Errors
///
/// [`parse_error`]'s.
pub(super) fn token_to_query(
    text: &[u16],
    field: &JavaText,
    analyzer: &Analyzer,
    settings: &Settings,
) -> Result<Query, QueryError> {
    let rewritten = rewrite_query_text(text);
    let limits = ParserLimits {
        nesting_depth: settings.fulltext_nesting_limit,
        max_clause_count: settings.boolean_clause_limit,
    };
    parse_units_in(&rewritten, &field.units(), analyzer, limits).map_err(parse_error)
}

/// What Oak's caller sees of a parser failure: the exception
/// `tokenToQuery` lets escape (a `QueryNodeException` already wrapped in
/// the `RuntimeException` Oak wraps it in, anything else as it is), a
/// custom analyzer's undecidable case refused by its rule, and nesting
/// past the bound refused as `R-query-stack-depth`.
pub(super) fn parse_error(error: StandardParseError) -> QueryError {
    match error {
        StandardParseError::Java(exception)
        | StandardParseError::Refused(AnalysisError::Java(exception)) => java_error(&exception),
        StandardParseError::Refused(
            AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason),
        ) => QueryError::refused(unsupported_rule(&reason), reason),
        StandardParseError::TooDeep { limit } => QueryError::refused(
            "R-query-stack-depth",
            format!("a full-text query nested deeper than {limit}"),
        ),
    }
}

/// A Java exception and its causes as a [`QueryError`] chain, a `null`
/// message kept as [`QueryError::null_message`].
fn java_error(exception: &JavaException) -> QueryError {
    let error = QueryError::java(
        exception.class_name.clone(),
        exception
            .message_units()
            .map(|units| crate::query::model::values::JavaText::from_units(&units)),
    );
    match &exception.cause {
        Some(cause) => error.caused_by(java_error(cause)),
        None => error,
    }
}

/// `FulltextIndex.rewriteQueryText(textsearch)` (QI §4.5.4), over the
/// text's UTF-16 units.
///
/// `replaceAll("AND", "and")`, then `replaceAll("NOT", "not")`, anywhere
/// in the text; then a copy where a `\` is held until the next unit (a
/// second `\` gives `\\`, an `'` drops it, one of `: / ! & | =` is
/// escaped without releasing it, any other unit gets it back), and every
/// query operator is escaped. A trailing lone `\` is dropped.
pub(crate) fn rewrite_query_text(text: &[u16]) -> Vec<u16> {
    let text = replace_all(text, "AND", "and");
    let text = replace_all(&text, "NOT", "not");
    let backslash = u16::from(b'\\');
    let mut out = Vec::with_capacity(text.len() + text.len() / 4);
    let mut escaped = false;
    for &unit in &text {
        if unit == backslash {
            if escaped {
                out.extend([backslash, backslash]);
                escaped = false;
            } else {
                escaped = true;
            }
        } else if unit == u16::from(b'\'') {
            out.push(unit);
            escaped = false;
        } else if QUERY_OPERATORS.contains(&unit) {
            out.extend([backslash, unit]);
        } else {
            if escaped {
                out.push(backslash);
                escaped = false;
            }
            out.push(unit);
        }
    }
    out
}

/// `String.replaceAll(literal, replacement)` for a pattern and replacement
/// with no regular-expression or `$` meaning: each occurrence, left to
/// right, without overlap.
fn replace_all(text: &[u16], pattern: &str, replacement: &str) -> Vec<u16> {
    let pattern: Vec<u16> = pattern.encode_utf16().collect();
    let replacement: Vec<u16> = replacement.encode_utf16().collect();
    let mut out = Vec::with_capacity(text.len());
    let mut index = 0;
    while index < text.len() {
        if text[index..].starts_with(&pattern) {
            out.extend_from_slice(&replacement);
            index += pattern.len();
        } else {
            out.push(text[index]);
            index += 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::rewrite_query_text;

    fn rewrite(text: &str) -> String {
        let units: Vec<u16> = text.encode_utf16().collect();
        String::from_utf16(&rewrite_query_text(&units)).expect("well-formed")
    }

    /// QI §4.5.4's cases.
    #[test]
    fn the_rewrite_escapes_operators_and_lowers_the_keywords() {
        let cases = [
            ("a AND b", "a and b"),
            ("ANDROID NOTE", "andROID notE"),
            ("a NOT b", "a not b"),
            ("a:b", r"a\:b"),
            ("x/y", r"x\/y"),
            ("x=y", r"x\=y"),
            ("!", r"\!"),
            ("a&&b||c", r"a\&\&b\|\|c"),
            (r"a\:b", r"a\:\b"),
            (r"a\\b", r"a\\b"),
            (r"a\'b", "a'b"),
            (r"a\*", r"a\*"),
            ("a\\", "a"),
            (r#"\"a b\""#, r#"\"a b\""#),
            ("?{x}?hello", "?{x}?hello"),
        ];
        for (input, expected) in cases {
            assert_eq!(rewrite(input), expected, "{input}");
        }
    }

    /// A lone surrogate passes through as its unit.
    #[test]
    fn the_rewrite_keeps_every_unit() {
        let input = [u16::from(b'a'), 0xd800, u16::from(b':')];
        assert_eq!(
            rewrite_query_text(&input),
            [u16::from(b'a'), 0xd800, u16::from(b'\\'), u16::from(b':')]
        );
    }
}
