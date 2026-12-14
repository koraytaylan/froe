//! `Query.toString(String field)` of every Lucene 4.7.2 query class Oak
//! builds (QI §4.7), ported from the Apache-licensed sources `oak-lucene`
//! vendors under `org/apache/lucene/` at `jackrabbit-oak-1.90.0`:
//! `search/{TermQuery,BooleanQuery,PhraseQuery,MultiPhraseQuery,PrefixQuery,
//! WildcardQuery,FuzzyQuery,TermRangeQuery,NumericRangeQuery,
//! MatchAllDocsQuery,ConstantScoreQuery,MultiTermQueryWrapperFilter}.java`,
//! `util/ToStringUtils.java`, `index/Term.java` and `util/BytesRef.java`.
//!
//! A query omits its field prefix when its field equals the `field`
//! argument; `Query.toString()` passes `""`, so Oak's EXPLAIN prints every
//! field except the classic parser's default field `""` (QI §6.7).
//!
//! **A `null` clause.** `BooleanQuery.toString` prints `null` for a clause
//! whose query is `null`, and `BooleanClause` accepts one. The classic
//! parser builds one over an analyzer whose first token has position
//! increment 0; it is
//! [`Query::Null`](crate::index::lucene::search::api::Query::Null), printed
//! `null`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// Maximum `"?"` gap placeholders emitted by [`write_phrase`] and [`write_multi_phrase`].
const MAX_POSITION_GAP_PLACEHOLDERS: usize = 65_536;

use crate::index::lucene::search::api::{ConstantScoreInner, NumericBounds, Occur, Query, Term};
use crate::java_number::{double_to_string, float_to_string};
use crate::java_text::JavaText;

/// `Query.toString()`, each unpaired surrogate of a field name as U+FFFD:
/// [`query_to_text`] as Rust text.
pub(crate) fn query_to_string(query: &Query) -> String {
    query_to_text(query).into_lossy()
}

/// `Query.toString()` exactly: [`to_text`] with the field `""`. A field
/// name may hold an unpaired surrogate (the classic parser's
/// `x\ud800:a`); a term's text cannot, its bytes being UTF-8.
pub(crate) fn query_to_text(query: &Query) -> JavaText {
    to_text(query, "")
}

/// `Query.toString(field)`.
///
/// [`Query::MoreLikeThis`] is froe's placeholder for a query Oak builds
/// against the reader; it is resolved before anything prints it, and with
/// no reader Oak builds nothing for it (QI §4.7). Rendered on its own it
/// prints nothing.
#[cfg(test)]
pub(crate) fn to_string(query: &Query, field: &str) -> String {
    to_text(query, field).into_lossy()
}

/// `Query.toString(field)` exactly, as [`to_string`].
pub(crate) fn to_text(query: &Query, field: &str) -> JavaText {
    let mut out = JavaText::new();
    write_query(&mut out, query, field);
    out
}

/// `ToStringUtils.boost`: `""` for a boost of `1.0f`, else `^` and the
/// boost's `Float.toString`.
#[expect(
    clippy::float_cmp,
    reason = "Lucene compares the boost with 1.0f exactly"
)]
pub(crate) fn boost_suffix(boost: f32) -> String {
    if boost == 1.0 {
        String::new()
    } else {
        format!("^{}", float_to_string(boost))
    }
}

/// `Term.toString(BytesRef)`, which `Term.text()` returns: the bytes
/// decoded as strict UTF-8 (`CodingErrorAction.REPORT`), or, when they are
/// not well-formed, `BytesRef.toString()` — `[`, each byte as lower-case
/// hex without leading zeros (`Integer.toHexString(b & 0xff)`) separated by
/// spaces, `]`.
///
/// Java's UTF-8 decoder follows RFC 3629 (public `Charset` Javadoc), as
/// Rust's [`std::str::from_utf8`] does: overlong forms, encoded surrogates
/// and code points above U+10FFFF are malformed in both.
pub(crate) fn term_text(bytes: &[u8]) -> String {
    if let Ok(text) = std::str::from_utf8(bytes) {
        return text.to_owned();
    }
    let mut out = String::from("[");
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:x}");
    }
    out.push(']');
    out
}

/// The `field:` prefix every single-field class prints when its field is
/// not the argument.
fn write_field(out: &mut JavaText, own: &JavaText, field: &str) {
    if *own != *field {
        out.push_text(own);
        out.push(':');
    }
}

/// `RegexpQuery.toString(field)`: the expression between slashes.
fn write_regexp(out: &mut JavaText, term: &Term, boost: f32, field: &str) {
    write_field(out, &term.field, field);
    out.push('/');
    out.push_str(&term_text(&term.bytes));
    out.push('/');
    out.push_str(&boost_suffix(boost));
}

fn write_query(out: &mut JavaText, query: &Query, field: &str) {
    match query {
        // `BooleanQuery.toString`'s `buffer.append("null")`.
        Query::Null => out.push_str("null"),
        // `TermQuery` and `WildcardQuery` (whose term is the pattern).
        Query::Term { term, boost } | Query::Wildcard { term, boost } => {
            write_field(out, &term.field, field);
            out.push_str(&term_text(&term.bytes));
            out.push_str(&boost_suffix(*boost));
        }
        Query::Boolean {
            clauses,
            minimum_should_match,
            boost,
            ..
        } => write_boolean(out, clauses, *minimum_should_match, *boost, field),
        Query::Phrase {
            terms,
            positions,
            slop,
            boost,
        } => write_phrase(out, terms, positions, *slop, *boost, field),
        Query::MultiPhrase {
            field: own,
            term_arrays,
            positions,
            slop,
            boost,
        } => write_multi_phrase(
            out,
            own.as_ref(),
            term_arrays,
            positions,
            *slop,
            *boost,
            field,
        ),
        Query::Prefix { prefix, boost } => {
            write_field(out, &prefix.field, field);
            out.push_str(&term_text(&prefix.bytes));
            out.push('*');
            out.push_str(&boost_suffix(*boost));
        }
        Query::TermRange {
            field: own,
            lower,
            upper,
            include_lower,
            include_upper,
            boost,
        } => {
            write_field(out, own, field);
            let bounds = (range_bound(lower.as_deref()), range_bound(upper.as_deref()));
            write_range(out, bounds, *include_lower, *include_upper, *boost);
        }
        Query::NumericRange {
            field: own,
            bounds,
            min_inclusive,
            max_inclusive,
            boost,
            ..
        } => {
            write_field(out, &JavaText::from(own), field);
            write_range(
                out,
                numeric_bounds(bounds),
                *min_inclusive,
                *max_inclusive,
                *boost,
            );
        }
        Query::Fuzzy {
            term,
            max_edits,
            boost,
            ..
        } => {
            write_field(out, &term.field, field);
            out.push_str(&term_text(&term.bytes));
            out.push('~');
            let _ = write!(out, "{max_edits}");
            out.push_str(&boost_suffix(*boost));
        }
        Query::Regexp { term, boost } => write_regexp(out, term, *boost, field),
        Query::MatchAll { boost } => {
            out.push_str("*:*");
            out.push_str(&boost_suffix(*boost));
        }
        Query::ConstantScore { inner, boost } => {
            out.push_str("ConstantScore(");
            match inner {
                ConstantScoreInner::Query(query) => write_query(out, query, field),
                // `MultiTermQueryWrapperFilter.toString()` is the wrapped
                // query's `toString()`: the field `""`, whatever `field` is.
                ConstantScoreInner::MultiTermFilter(query) => write_query(out, query, ""),
            }
            out.push(')');
            out.push_str(&boost_suffix(*boost));
        }
        Query::MoreLikeThis { .. } => {}
    }
}

/// The bracketed bounds and boost both range classes print after the
/// field.
fn write_range(
    out: &mut JavaText,
    (lower, upper): (String, String),
    include_lower: bool,
    include_upper: bool,
    boost: f32,
) {
    out.push(if include_lower { '[' } else { '{' });
    out.push_str(&lower);
    out.push_str(" TO ");
    out.push_str(&upper);
    out.push(if include_upper { ']' } else { '}' });
    out.push_str(&boost_suffix(boost));
}

/// `BooleanQuery.toString(field)`.
#[expect(
    clippy::float_cmp,
    reason = "Lucene compares the boost with 1.0 exactly"
)]
fn write_boolean(
    out: &mut JavaText,
    clauses: &[(Query, Occur)],
    minimum_should_match: i32,
    boost: f32,
    field: &str,
) {
    let parens = boost != 1.0 || minimum_should_match > 0;
    if parens {
        out.push('(');
    }
    for (index, (query, occur)) in clauses.iter().enumerate() {
        match occur {
            Occur::MustNot => out.push('-'),
            Occur::Must => out.push('+'),
            Occur::Should => {}
        }
        if matches!(query, Query::Boolean { .. }) {
            out.push('(');
            write_query(out, query, field);
            out.push(')');
        } else {
            write_query(out, query, field);
        }
        if index + 1 != clauses.len() {
            out.push(' ');
        }
    }
    if parens {
        out.push(')');
    }
    if minimum_should_match > 0 {
        let _ = write!(out, "~{minimum_should_match}");
    }
    out.push_str(&boost_suffix(boost));
}

/// `PhraseQuery.toString(f)`: the field is the first term's (`null`, so
/// unprinted, with no terms); one piece per position `0..=maxPosition`,
/// several terms at one position joined by `|`, `?` for an empty position.
fn write_phrase(
    out: &mut JavaText,
    terms: &[Term],
    positions: &[i32],
    slop: i32,
    boost: f32,
    field: &str,
) {
    if let Some(first) = terms.first() {
        write_field(out, &first.field, field);
    }
    out.push('"');
    let mut by_position: BTreeMap<i32, String> = BTreeMap::new();
    for (term, position) in terms.iter().zip(positions) {
        let pos = (*position).max(0);
        let text = term_text(&term.bytes);
        by_position
            .entry(pos)
            .and_modify(|earlier| {
                earlier.push('|');
                earlier.push_str(&text);
            })
            .or_insert(text);
    }
    if by_position.is_empty() {
        out.push('?');
    } else {
        let mut expected = 0_i32;
        let mut first = true;
        let mut remaining_gaps = MAX_POSITION_GAP_PLACEHOLDERS;
        for (pos, text) in by_position {
            let gap = usize::try_from(pos.saturating_sub(expected))
                .unwrap_or(0)
                .min(remaining_gaps);
            remaining_gaps -= gap;
            for _ in 0..gap {
                if !first {
                    out.push(' ');
                }
                first = false;
                out.push('?');
            }
            if !first {
                out.push(' ');
            }
            first = false;
            out.push_str(&text);
            expected = pos.saturating_add(1);
        }
    }
    out.push('"');
    if slop != 0 {
        let _ = write!(out, "~{slop}");
    }
    out.push_str(&boost_suffix(boost));
}

/// `MultiPhraseQuery.toString(f)`: a `null` field prints as `null:`; one
/// entry per array, `(t1 t2)` for several terms, and `? ` for each position
/// skipped since the previous array.
fn write_multi_phrase(
    out: &mut JavaText,
    own: Option<&JavaText>,
    term_arrays: &[Vec<Term>],
    positions: &[i32],
    slop: i32,
    boost: f32,
    field: &str,
) {
    match own {
        Some(own) => write_field(out, own, field),
        None => out.push_str("null:"),
    }
    out.push('"');
    let mut last_position = -1_i32;
    let mut remaining_gaps = MAX_POSITION_GAP_PLACEHOLDERS;
    for (index, (terms, position)) in term_arrays.iter().zip(positions).enumerate() {
        if index > 0 {
            out.push(' ');
            let gap = usize::try_from(position.saturating_sub(last_position).saturating_sub(1))
                .unwrap_or(0)
                .min(remaining_gaps);
            remaining_gaps -= gap;
            for _ in 0..gap {
                out.push_str("? ");
            }
        }
        if terms.len() > 1 {
            out.push('(');
            for (term_index, term) in terms.iter().enumerate() {
                out.push_str(&term_text(&term.bytes));
                if term_index + 1 < terms.len() {
                    out.push(' ');
                }
            }
            out.push(')');
        } else if let Some(term) = terms.first() {
            out.push_str(&term_text(&term.bytes));
        }
        last_position = *position;
    }
    out.push('"');
    if slop != 0 {
        let _ = write!(out, "~{slop}");
    }
    out.push_str(&boost_suffix(boost));
}

/// A `TermRangeQuery` bound: `*` for `null`, `\*` for the literal term
/// `*`, else `Term.toString(bound)`.
fn range_bound(bound: Option<&[u8]>) -> String {
    match bound {
        None => "*".to_owned(),
        Some(bytes) => {
            let text = term_text(bytes);
            if text == "*" { "\\*".to_owned() } else { text }
        }
    }
}

/// A `NumericRangeQuery`'s bounds: `*` for `null`, else the boxed type's
/// `toString` (`Integer`, `Long`, `Double`).
fn numeric_bounds(bounds: &NumericBounds) -> (String, String) {
    fn show<T>(bound: Option<T>, render: impl Fn(T) -> String) -> String {
        bound.map_or_else(|| "*".to_owned(), render)
    }
    match *bounds {
        NumericBounds::Int { min, max } => (
            show(min, |value| value.to_string()),
            show(max, |value| value.to_string()),
        ),
        NumericBounds::Long { min, max } => (
            show(min, |value| value.to_string()),
            show(max, |value| value.to_string()),
        ),
        NumericBounds::Double { min, max } => {
            (show(min, double_to_string), show(max, double_to_string))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(field: &str, text: &str) -> Term {
        Term {
            field: field.into(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    fn tq(field: &str, text: &str) -> Query {
        Query::Term {
            term: term(field, text),
            boost: 1.0,
        }
    }

    fn boosted(mut query: Query, value: f32) -> Query {
        match &mut query {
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
            Query::Null => {}
        }
        query
    }

    fn bool_of(clauses: Vec<(Query, Occur)>) -> Query {
        Query::Boolean {
            clauses,
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        }
    }

    fn phrase(field: &str, words: &[(&str, i32)], slop: i32) -> Query {
        Query::Phrase {
            terms: words.iter().map(|(word, _)| term(field, word)).collect(),
            positions: words.iter().map(|(_, position)| *position).collect(),
            slop,
            boost: 1.0,
        }
    }

    /// A field name with an unpaired surrogate prints exactly in
    /// `query_to_text` (the classic parser's vector `x\ud800:a`), and as
    /// U+FFFD only in the Rust-text `query_to_string`.
    #[test]
    fn a_lone_surrogate_field_prints_exactly() {
        let field = JavaText::from_units(&[u16::from(b'x'), 0xD800]);
        let query = bool_of(vec![
            (
                Query::Term {
                    term: Term {
                        field: field.clone(),
                        bytes: b"a".to_vec(),
                    },
                    boost: 1.0,
                },
                Occur::Must,
            ),
            (
                Query::TermRange {
                    field,
                    lower: Some(b"a".to_vec()),
                    upper: None,
                    include_lower: true,
                    include_upper: false,
                    boost: 1.0,
                },
                Occur::Should,
            ),
        ]);
        let units: Vec<u16> = "+x\u{D7FF}:a x\u{D7FF}:[a TO *}"
            .encode_utf16()
            .map(|unit| if unit == 0xD7FF { 0xD800 } else { unit })
            .collect();
        assert_eq!(&*query_to_text(&query).units(), &units[..]);
        assert_eq!(query_to_string(&query), "+x\u{FFFD}:a x\u{FFFD}:[a TO *}");
    }

    #[test]
    fn boosts_print_with_java_float_to_string() {
        assert_eq!(boost_suffix(1.0), "");
        assert_eq!(boost_suffix(2.0), "^2.0");
        assert_eq!(boost_suffix(0.5), "^0.5");
        assert_eq!(boost_suffix(1.0e-4), "^1.0E-4");
        assert_eq!(boost_suffix(f32::NAN), "^NaN");
    }

    #[test]
    fn term_text_decodes_utf8_or_prints_the_bytes() {
        assert_eq!(term_text("héllo".as_bytes()), "héllo");
        assert_eq!(term_text(&[0x20, 0x08, 0x00, 0xff]), "[20 8 0 ff]");
        // An encoded surrogate is malformed for Java's decoder too.
        assert_eq!(term_text(&[0xed, 0xa0, 0x80]), "[ed a0 80]");
        assert_eq!(term_text(&[]), "");
    }

    #[test]
    fn term_query_prints_field_text_and_boost() {
        assert_eq!(
            query_to_string(&tq(":fulltext", "hello")),
            ":fulltext:hello"
        );
        assert_eq!(
            query_to_string(&boosted(tq("full:title", "hello"), 2.0)),
            "full:title:hello^2.0"
        );
        // The classic parser's default field `""` is not printed.
        assert_eq!(query_to_string(&tq("", "foo")), "foo");
        assert_eq!(to_string(&tq("title", "foo"), "title"), "foo");
        // The reference-constraint placeholder (QI §3.5.4).
        assert_eq!(query_to_string(&tq("*", "uuid")), "*:uuid");
    }

    #[test]
    fn boolean_query_prints_occurs_nesting_and_parens() {
        // QI §4.8 example 1.
        let and = bool_of(vec![
            (tq(":fulltext", "hello"), Occur::Must),
            (tq(":fulltext", "world"), Occur::Must),
        ]);
        assert_eq!(query_to_string(&and), "+:fulltext:hello +:fulltext:world");
        // Example 3.
        let or = bool_of(vec![
            (tq(":fulltext", "hello"), Occur::Should),
            (tq(":fulltext", "world"), Occur::Should),
        ]);
        assert_eq!(query_to_string(&or), ":fulltext:hello :fulltext:world");
        // Example 4, and its unwrapped form with a node-type clause.
        let not = bool_of(vec![
            (tq(":fulltext", "hello"), Occur::MustNot),
            (tq(":fulltext", "world"), Occur::Must),
        ]);
        assert_eq!(query_to_string(&not), "-:fulltext:hello +:fulltext:world");
        let types = bool_of(vec![
            (tq("jcr:primaryType", "nt:file"), Occur::Should),
            (tq("jcr:mixinTypes", "nt:file"), Occur::Should),
        ]);
        let outer = bool_of(vec![
            (tq(":fulltext", "hello"), Occur::MustNot),
            (tq(":fulltext", "world"), Occur::Must),
            (types, Occur::Must),
        ]);
        assert_eq!(
            query_to_string(&outer),
            "-:fulltext:hello +:fulltext:world +(jcr:primaryType:nt:file jcr:mixinTypes:nt:file)"
        );
        // Example 5.
        let only_not = bool_of(vec![
            (tq(":fulltext", "hello"), Occur::MustNot),
            (Query::MatchAll { boost: 1.0 }, Occur::Should),
        ]);
        assert_eq!(query_to_string(&only_not), "-:fulltext:hello *:*");
        // Example 11.
        let sql = bool_of(vec![
            (tq("full:a", "x"), Occur::Must),
            (tq("full:b", "y"), Occur::MustNot),
        ]);
        assert_eq!(query_to_string(&sql), "+full:a:x -full:b:y");
    }

    #[test]
    fn boosted_sub_boolean_gets_both_sets_of_parens() {
        // QI §4.8 example 9.
        let title = boosted(
            bool_of(vec![
                (tq("full:title", "hello"), Occur::Must),
                (tq("full:title", "world"), Occur::Must),
            ]),
            2.0,
        );
        let fulltext = bool_of(vec![
            (tq(":fulltext", "hello"), Occur::Must),
            (tq(":fulltext", "world"), Occur::Must),
        ]);
        let expanded = bool_of(vec![(title, Occur::Should), (fulltext, Occur::Should)]);
        assert_eq!(
            query_to_string(&expanded),
            "((+full:title:hello +full:title:world)^2.0) (+:fulltext:hello +:fulltext:world)"
        );
        // Its single-word form.
        let single = bool_of(vec![
            (boosted(tq("full:title", "hello"), 2.0), Occur::Should),
            (tq(":fulltext", "hello"), Occur::Should),
        ]);
        assert_eq!(
            query_to_string(&single),
            "full:title:hello^2.0 :fulltext:hello"
        );
        // Example 10, the dynamic-boost weight.
        let dynamic = bool_of(vec![
            (tq(":fulltext", "hello"), Occur::Should),
            (boosted(tq("simtags", "hello"), 1.0e-4), Occur::Should),
        ]);
        assert_eq!(
            query_to_string(&dynamic),
            ":fulltext:hello simtags:hello^1.0E-4"
        );
    }

    #[test]
    fn boolean_minimum_should_match_and_empty_forms() {
        let mut query = bool_of(vec![
            (tq("f", "a"), Occur::Should),
            (tq("f", "b"), Occur::Should),
        ]);
        if let Query::Boolean {
            minimum_should_match,
            ..
        } = &mut query
        {
            *minimum_should_match = 2;
        }
        assert_eq!(query_to_string(&query), "(f:a f:b)~2");
        assert_eq!(query_to_string(&boosted(query, 0.5)), "(f:a f:b)~2^0.5");
        // QI §4.5.9: a token-less text builds an empty BooleanQuery.
        assert_eq!(query_to_string(&bool_of(Vec::new())), "");
        assert_eq!(
            query_to_string(&boosted(bool_of(Vec::new()), 2.0)),
            "()^2.0"
        );
        // An empty sub-boolean still gets its parens.
        let nested = bool_of(vec![
            (bool_of(Vec::new()), Occur::Must),
            (tq("f", "a"), Occur::Must),
        ]);
        assert_eq!(query_to_string(&nested), "+() +f:a");
        // Sub-queries are printed against the same field.
        assert_eq!(to_string(&nested, "f"), "+() +a");
    }

    #[test]
    fn phrase_query_prints_positions_gaps_and_slop() {
        // QI §4.8 example 2.
        let two = phrase(":fulltext", &[("hello", 0), ("world", 1)], 0);
        assert_eq!(query_to_string(&two), ":fulltext:\"hello world\"");
        let gap = phrase("f", &[("a", 0), ("c", 2)], 0);
        assert_eq!(query_to_string(&gap), "f:\"a ? c\"");
        let stacked = phrase("f", &[("a", 0), ("b", 0), ("c", 1)], 3);
        assert_eq!(query_to_string(&stacked), "f:\"a|b c\"~3");
        assert_eq!(to_string(&boosted(stacked, 2.0), "f"), "\"a|b c\"~3^2.0");
        let leading = phrase("f", &[("b", 1)], 0);
        assert_eq!(query_to_string(&leading), "f:\"? b\"");
        // No terms: `field` is null and `maxPosition` 0.
        assert_eq!(query_to_string(&phrase("f", &[], 0)), "\"?\"");
    }

    #[test]
    fn multi_phrase_query_prints_arrays_and_skipped_positions() {
        let query = Query::MultiPhrase {
            field: Some("f".into()),
            term_arrays: vec![
                vec![term("f", "a"), term("f", "b")],
                vec![term("f", "c")],
                vec![term("f", "d")],
            ],
            positions: vec![0, 1, 3],
            slop: 1,
            boost: 1.0,
        };
        assert_eq!(query_to_string(&query), "f:\"(a b) c ? d\"~1");
        assert_eq!(
            to_string(&boosted(query, 3.0), "f"),
            "\"(a b) c ? d\"~1^3.0"
        );
        let empty = Query::MultiPhrase {
            field: None,
            term_arrays: Vec::new(),
            positions: Vec::new(),
            slop: 0,
            boost: 1.0,
        };
        assert_eq!(query_to_string(&empty), "null:\"\"");
    }

    #[test]
    fn phrase_and_multi_phrase_cap_huge_position_gaps() {
        let expected = format!("f:\"a{} b\"", " ?".repeat(MAX_POSITION_GAP_PLACEHOLDERS));

        let huge_phrase = phrase("f", &[("a", 0), ("b", 1_000_000_000)], 0);
        assert_eq!(query_to_string(&huge_phrase), expected);

        let huge_multi = Query::MultiPhrase {
            field: Some("f".into()),
            term_arrays: vec![vec![term("f", "a")], vec![term("f", "b")]],
            positions: vec![0, 1_000_000_000],
            slop: 0,
            boost: 1.0,
        };
        assert_eq!(query_to_string(&huge_multi), expected);
    }

    #[test]
    fn multi_term_queries_print_their_patterns() {
        // QI §4.8 example 6.
        let prefix = Query::Prefix {
            prefix: term("full:title", "foo"),
            boost: 1.0,
        };
        assert_eq!(query_to_string(&prefix), "full:title:foo*");
        let wildcard = Query::Wildcard {
            term: term("f", "fo?o*"),
            boost: 2.0,
        };
        assert_eq!(query_to_string(&wildcard), "f:fo?o*^2.0");
        let fuzzy = Query::Fuzzy {
            term: term("f", "abc"),
            max_edits: 2,
            prefix_length: 0,
            max_expansions: 50,
            transpositions: true,
            boost: 1.0,
        };
        assert_eq!(query_to_string(&fuzzy), "f:abc~2");
        assert_eq!(to_string(&fuzzy, "f"), "abc~2");
        // `RegexpQuery.toString`, as the image prints the classic and
        // standard parsers' `/ab\/c/`.
        let regexp = Query::Regexp {
            term: term(":fulltext", "ab\\/c"),
            boost: 1.0,
        };
        assert_eq!(query_to_string(&regexp), ":fulltext:/ab\\/c/");
        assert_eq!(
            to_string(&boosted(regexp, 2.0), ":fulltext"),
            "/ab\\/c/^2.0"
        );
    }

    #[test]
    fn term_range_query_prints_bounds_and_stars() {
        let range = |lower: Option<&str>, upper: Option<&str>, include_lower, include_upper| {
            Query::TermRange {
                field: "x".into(),
                lower: lower.map(|text| text.as_bytes().to_vec()),
                upper: upper.map(|text| text.as_bytes().to_vec()),
                include_lower,
                include_upper,
                boost: 1.0,
            }
        };
        // QI §4.6: `x<5`.
        assert_eq!(
            query_to_string(&range(None, Some("5"), true, false)),
            "x:[* TO 5}"
        );
        assert_eq!(
            query_to_string(&range(Some("a"), Some("b"), false, true)),
            "x:{a TO b]"
        );
        assert_eq!(
            query_to_string(&range(Some("*"), None, true, true)),
            "x:[\\* TO *]"
        );
        assert_eq!(
            to_string(&boosted(range(Some("a"), Some("*"), true, true), 2.0), "x"),
            "[a TO \\*]^2.0"
        );
    }

    #[test]
    fn numeric_range_query_prints_java_number_texts() {
        let range = |bounds, min_inclusive, max_inclusive| Query::NumericRange {
            field: ":depth".to_owned(),
            precision_step: 4,
            bounds,
            min_inclusive,
            max_inclusive,
            boost: 1.0,
        };
        let depth = range(
            NumericBounds::Int {
                min: Some(3),
                max: Some(3),
            },
            true,
            true,
        );
        assert_eq!(query_to_string(&depth), ":depth:[3 TO 3]");
        let long = range(
            NumericBounds::Long {
                min: Some(-5),
                max: None,
            },
            false,
            true,
        );
        assert_eq!(query_to_string(&long), ":depth:{-5 TO *]");
        let double = range(
            NumericBounds::Double {
                min: Some(1.0e-4),
                max: Some(1.5e10),
            },
            true,
            false,
        );
        assert_eq!(query_to_string(&double), ":depth:[1.0E-4 TO 1.5E10}");
        let whole = range(
            NumericBounds::Double {
                min: None,
                max: Some(2.0),
            },
            true,
            true,
        );
        assert_eq!(
            to_string(&boosted(whole, 0.25), ":depth"),
            "[* TO 2.0]^0.25"
        );
    }

    #[test]
    fn match_all_and_constant_score_forms() {
        assert_eq!(query_to_string(&Query::MatchAll { boost: 1.0 }), "*:*");
        assert_eq!(query_to_string(&Query::MatchAll { boost: 2.0 }), "*:*^2.0");
        // The field never applies to `*:*`.
        assert_eq!(to_string(&Query::MatchAll { boost: 1.0 }, "*"), "*:*");
        let lsh = Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(tq("simf", "abc"))),
            boost: 1.0,
        };
        assert_eq!(query_to_string(&lsh), "ConstantScore(simf:abc)");
        assert_eq!(to_string(&lsh, "simf"), "ConstantScore(abc)");
        let filter = Query::ConstantScore {
            inner: ConstantScoreInner::MultiTermFilter(Box::new(Query::Prefix {
                prefix: term("f", "foo"),
                boost: 1.0,
            })),
            boost: 0.5,
        };
        assert_eq!(query_to_string(&filter), "ConstantScore(f:foo*)^0.5");
        // A filter's `toString()` ignores the field argument.
        assert_eq!(to_string(&filter, "f"), "ConstantScore(f:foo*)^0.5");
        let in_boolean = bool_of(vec![(lsh, Occur::Should), (filter, Occur::Should)]);
        assert_eq!(
            query_to_string(&in_boolean),
            "ConstantScore(simf:abc) ConstantScore(f:foo*)^0.5"
        );
    }
}
