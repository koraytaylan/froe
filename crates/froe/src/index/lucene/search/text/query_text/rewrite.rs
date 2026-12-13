//! The Lucene 4.7.2 rewrites that change a query's form before it is
//! weighted (QI §5.3.1), ported from the Apache-licensed
//! `search/{BooleanQuery,PhraseQuery,MultiPhraseQuery,ConstantScoreQuery,
//! Query,IndexSearcher}.java` that `oak-lucene` vendors at
//! `jackrabbit-oak-1.90.0`.
//!
//! Lucene's `rewrite(reader)` returns `this` when nothing changes and a new
//! query otherwise; `IndexSearcher.rewrite` repeats it until a step returns
//! `this`. [`rewrite_once`] answers `None` for `this`, and [`rewrite`] loops
//! the same way. The multi-term classes (`Prefix`, `Wildcard`, `TermRange`,
//! `NumericRange`, `Fuzzy`, `Regexp`) rewrite against the reader's terms
//! (QI §5.6);
//! the caller supplies that step as a [`MultiTermRewrite`] hook, and
//! [`keep_multi_term`] is the hook with no reader.

use crate::index::lucene::search::api::{ConstantScoreInner, Occur, Query, SearchError};

/// One `MultiTermQuery.rewrite(reader)` step for a `Prefix`, `Wildcard`,
/// `TermRange`, `NumericRange`, `Fuzzy` or `Regexp` query: `Ok(None)` when
/// it returns the query itself.
pub(crate) type MultiTermRewrite<'a> = dyn FnMut(&Query) -> Result<Option<Query>, SearchError> + 'a;

/// The multi-term hook that leaves every multi-term query as it is.
#[cfg(test)]
#[expect(
    clippy::unnecessary_wraps,
    reason = "a MultiTermRewrite hook answers a Result"
)]
pub(crate) fn keep_multi_term(_query: &Query) -> Result<Option<Query>, SearchError> {
    Ok(None)
}

/// `IndexSearcher.rewrite(query)`: [`rewrite_once`] until a step returns
/// the query unchanged.
pub(crate) fn rewrite(
    query: Query,
    multi_term: &mut MultiTermRewrite<'_>,
) -> Result<Query, SearchError> {
    let mut query = query;
    while let Some(next) = rewrite_once(&query, multi_term)? {
        query = next;
    }
    Ok(query)
}

/// One `query.rewrite(reader)` step: `Ok(None)` when Lucene returns `this`,
/// else the rewritten query.
///
/// * `BooleanQuery` with `minNrShouldMatch == 0` and one clause that is not
///   `MUST_NOT`: the clause's rewritten query, its boost multiplied by the
///   boolean's when that is not `1.0f`. Otherwise each clause is rewritten
///   once, and the query changes only if a clause did.
/// * `PhraseQuery`: no terms → an empty `BooleanQuery` with the phrase's
///   boost; one term → a `TermQuery` with it.
/// * `MultiPhraseQuery`: no arrays → an empty `BooleanQuery` with the
///   boost; one array → a coord-disabled `BooleanQuery` of one `SHOULD`
///   `TermQuery` per term, with the boost.
/// * `ConstantScoreQuery` over a query: re-wrapped with the same boost when
///   the inner query rewrites. Over a filter: unchanged (Oak's filters are
///   `MultiTermQueryWrapperFilter`s, not `QueryWrapperFilter`s).
/// * Multi-term queries: the hook.
/// * `TermQuery`, `MatchAllDocsQuery` and the `mlt?` placeholder: unchanged
///   (`Query.rewrite`'s default).
pub(crate) fn rewrite_once(
    query: &Query,
    multi_term: &mut MultiTermRewrite<'_>,
) -> Result<Option<Query>, SearchError> {
    match query {
        Query::Boolean {
            clauses,
            disable_coord,
            minimum_should_match,
            boost,
        } => rewrite_boolean(
            clauses,
            *disable_coord,
            *minimum_should_match,
            *boost,
            multi_term,
        ),
        Query::Phrase { terms, boost, .. } => Ok(match terms.as_slice() {
            [] => Some(empty_boolean(*boost)),
            [term] => Some(Query::Term {
                term: term.clone(),
                boost: *boost,
            }),
            _ => None,
        }),
        Query::MultiPhrase {
            term_arrays, boost, ..
        } => Ok(match term_arrays.as_slice() {
            [] => Some(empty_boolean(*boost)),
            [terms] => Some(Query::Boolean {
                clauses: terms
                    .iter()
                    .map(|term| {
                        let query = Query::Term {
                            term: term.clone(),
                            boost: 1.0,
                        };
                        (query, Occur::Should)
                    })
                    .collect(),
                disable_coord: true,
                minimum_should_match: 0,
                boost: *boost,
            }),
            _ => None,
        }),
        Query::ConstantScore {
            inner: ConstantScoreInner::Query(inner),
            boost,
        } => Ok(
            rewrite_once(inner, multi_term)?.map(|rewritten| Query::ConstantScore {
                inner: ConstantScoreInner::Query(Box::new(rewritten)),
                boost: *boost,
            }),
        ),
        Query::Prefix { .. }
        | Query::Wildcard { .. }
        | Query::TermRange { .. }
        | Query::NumericRange { .. }
        | Query::Fuzzy { .. }
        | Query::Regexp { .. } => multi_term(query),
        Query::Term { .. }
        | Query::MatchAll { .. }
        | Query::ConstantScore {
            inner: ConstantScoreInner::MultiTermFilter(_),
            ..
        }
        | Query::MoreLikeThis { .. } => Ok(None),
        // `c.getQuery().rewrite(reader)` of a `null` clause query.
        Query::Null => Err(SearchError::NullPointer(
            "BooleanQuery.rewrite of a null clause query",
        )),
    }
}

/// `new BooleanQuery()` with `setBoost(boost)`.
fn empty_boolean(boost: f32) -> Query {
    Query::Boolean {
        clauses: Vec::new(),
        disable_coord: false,
        minimum_should_match: 0,
        boost,
    }
}

/// `query.setBoost(boost)`.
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
        // Never reached: rewriting one throws first.
        Query::Null => {}
    }
}

/// `BooleanQuery.rewrite(reader)`.
#[expect(
    clippy::float_cmp,
    reason = "Lucene compares the boost with 1.0f exactly"
)]
fn rewrite_boolean(
    clauses: &[(Query, Occur)],
    disable_coord: bool,
    minimum_should_match: i32,
    boost: f32,
    multi_term: &mut MultiTermRewrite<'_>,
) -> Result<Option<Query>, SearchError> {
    if let [(clause, occur)] = clauses
        && minimum_should_match == 0
        && *occur != Occur::MustNot
    {
        // The rewritten clause (or a clone of the clause) replaces the
        // query; it always differs from `this`.
        let mut query = rewrite_once(clause, multi_term)?.unwrap_or_else(|| clause.clone());
        if boost != 1.0 {
            let combined = boost * query.boost();
            set_boost(&mut query, combined);
        }
        return Ok(Some(query));
    }
    let mut rewritten: Option<Vec<(Query, Occur)>> = None;
    for (index, (clause, occur)) in clauses.iter().enumerate() {
        if let Some(query) = rewrite_once(clause, multi_term)? {
            rewritten.get_or_insert_with(|| clauses.to_vec())[index] = (query, *occur);
        }
    }
    Ok(rewritten.map(|clauses| Query::Boolean {
        clauses,
        disable_coord,
        minimum_should_match,
        boost,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::lucene::search::api::Term;
    use crate::index::lucene::search::text::query_text::query_to_string;

    fn term(field: &str, text: &str) -> Term {
        Term {
            field: field.into(),
            bytes: text.as_bytes().to_vec(),
        }
    }

    fn tq(text: &str, boost: f32) -> Query {
        Query::Term {
            term: term("f", text),
            boost,
        }
    }

    fn boolean(clauses: Vec<(Query, Occur)>, minimum_should_match: i32, boost: f32) -> Query {
        Query::Boolean {
            clauses,
            disable_coord: false,
            minimum_should_match,
            boost,
        }
    }

    fn phrase(words: &[&str], boost: f32) -> Query {
        Query::Phrase {
            terms: words.iter().map(|word| term("f", word)).collect(),
            positions: (0..).take(words.len()).collect(),
            slop: 0,
            boost,
        }
    }

    fn once(query: &Query) -> Option<Query> {
        rewrite_once(query, &mut keep_multi_term).expect("no reader, no failure")
    }

    fn full(query: Query) -> Query {
        rewrite(query, &mut keep_multi_term).expect("no reader, no failure")
    }

    #[test]
    fn single_clause_boolean_is_replaced_by_its_clause() {
        let must = boolean(vec![(tq("a", 1.0), Occur::Must)], 0, 1.0);
        assert_eq!(once(&must), Some(tq("a", 1.0)));
        let should = boolean(vec![(tq("a", 3.0), Occur::Should)], 0, 2.0);
        assert_eq!(once(&should), Some(tq("a", 6.0)));
        // A boost of 1.0 leaves the clause's boost alone.
        let kept = boolean(vec![(tq("a", 0.5), Occur::Should)], 0, 1.0);
        assert_eq!(once(&kept), Some(tq("a", 0.5)));
    }

    #[test]
    fn single_clause_boolean_rewrites_the_clause_first() {
        let query = boolean(vec![(phrase(&["a"], 3.0), Occur::Must)], 0, 0.5);
        assert_eq!(once(&query), Some(tq("a", 1.5)));
    }

    #[test]
    fn must_not_or_minimum_should_match_keeps_a_single_clause() {
        let not = boolean(vec![(tq("a", 1.0), Occur::MustNot)], 0, 1.0);
        assert_eq!(once(&not), None);
        let minimum = boolean(vec![(tq("a", 1.0), Occur::Should)], 1, 1.0);
        assert_eq!(once(&minimum), None);
        assert_eq!(once(&boolean(Vec::new(), 0, 2.0)), None);
    }

    #[test]
    fn boolean_changes_only_when_a_clause_rewrites() {
        let plain = boolean(
            vec![(tq("a", 1.0), Occur::Must), (tq("b", 1.0), Occur::Should)],
            0,
            2.0,
        );
        assert_eq!(once(&plain), None);
        let mixed = Query::Boolean {
            clauses: vec![
                (tq("a", 1.0), Occur::Must),
                (phrase(&["b"], 2.0), Occur::MustNot),
                (
                    boolean(vec![(tq("c", 1.0), Occur::Must)], 0, 1.0),
                    Occur::Should,
                ),
            ],
            disable_coord: true,
            minimum_should_match: 1,
            boost: 3.0,
        };
        let expected = Query::Boolean {
            clauses: vec![
                (tq("a", 1.0), Occur::Must),
                (tq("b", 2.0), Occur::MustNot),
                (tq("c", 1.0), Occur::Should),
            ],
            disable_coord: true,
            minimum_should_match: 1,
            boost: 3.0,
        };
        assert_eq!(once(&mixed), Some(expected));
    }

    #[test]
    fn phrase_with_no_or_one_term_rewrites() {
        assert_eq!(once(&phrase(&[], 2.0)), Some(boolean(Vec::new(), 0, 2.0)));
        assert_eq!(once(&phrase(&["a"], 2.0)), Some(tq("a", 2.0)));
        assert_eq!(once(&phrase(&["a", "b"], 2.0)), None);
    }

    #[test]
    fn multi_phrase_with_no_or_one_array_rewrites() {
        let multi = |term_arrays: Vec<Vec<Term>>| Query::MultiPhrase {
            field: term_arrays.first().map(|_| "f".into()),
            positions: (0..).take(term_arrays.len()).collect(),
            term_arrays,
            slop: 0,
            boost: 2.0,
        };
        assert_eq!(once(&multi(Vec::new())), Some(boolean(Vec::new(), 0, 2.0)));
        let one = once(&multi(vec![vec![term("f", "a"), term("f", "b")]]));
        let expected = Query::Boolean {
            clauses: vec![(tq("a", 1.0), Occur::Should), (tq("b", 1.0), Occur::Should)],
            disable_coord: true,
            minimum_should_match: 0,
            boost: 2.0,
        };
        assert_eq!(one, Some(expected));
        assert_eq!(
            once(&multi(vec![vec![term("f", "a")], vec![term("f", "b")]])),
            None
        );
    }

    #[test]
    fn match_all_term_and_filters_are_unchanged() {
        assert_eq!(once(&Query::MatchAll { boost: 2.0 }), None);
        assert_eq!(once(&tq("a", 2.0)), None);
        let filter = Query::ConstantScore {
            inner: ConstantScoreInner::MultiTermFilter(Box::new(Query::Prefix {
                prefix: term("f", "a"),
                boost: 1.0,
            })),
            boost: 1.0,
        };
        assert_eq!(once(&filter), None);
        let mlt = Query::MoreLikeThis {
            query_string: "stream.body=x".to_owned(),
            boost: 1.0,
        };
        assert_eq!(once(&mlt), None);
    }

    #[test]
    fn constant_score_rewraps_a_rewritten_query() {
        let wrapped = |inner: Query| Query::ConstantScore {
            inner: ConstantScoreInner::Query(Box::new(inner)),
            boost: 0.5,
        };
        assert_eq!(
            once(&wrapped(phrase(&["a"], 1.0))),
            Some(wrapped(tq("a", 1.0)))
        );
        assert_eq!(once(&wrapped(tq("a", 1.0))), None);
    }

    #[test]
    fn multi_term_queries_go_through_the_hook() {
        let prefix = Query::Prefix {
            prefix: term("f", "a"),
            boost: 1.0,
        };
        let query = boolean(
            vec![(prefix.clone(), Occur::Must), (tq("b", 1.0), Occur::Must)],
            0,
            1.0,
        );
        let mut seen = Vec::new();
        let mut hook = |query: &Query| {
            seen.push(query.clone());
            Ok(Some(tq("expanded", 1.0)))
        };
        let rewritten = rewrite(query, &mut hook).expect("the hook succeeds");
        assert_eq!(seen, vec![prefix]);
        assert_eq!(query_to_string(&rewritten), "+f:expanded +f:b");
        // `RegexpQuery` is a multi-term query too.
        let regexp = Query::Regexp {
            term: term("f", "a.*"),
            boost: 1.0,
        };
        let mut expand = |_: &Query| Ok(Some(tq("expanded", 1.0)));
        assert_eq!(
            rewrite(regexp.clone(), &mut expand).expect("the hook succeeds"),
            tq("expanded", 1.0)
        );
        assert_eq!(once(&regexp), None);
        let mut failing = |_: &Query| Err(SearchError::TooManyClauses);
        let failed = rewrite(
            Query::Wildcard {
                term: term("f", "a*"),
                boost: 1.0,
            },
            &mut failing,
        );
        assert!(matches!(failed, Err(SearchError::TooManyClauses)));
    }

    #[test]
    fn rewrite_loops_to_a_fixpoint() {
        // Boolean → its phrase clause → a term, over two steps.
        let query = boolean(vec![(phrase(&["a"], 2.0), Occur::Should)], 0, 3.0);
        assert_eq!(full(query), tq("a", 6.0));
        // Nested single-clause booleans collapse fully.
        let nested = boolean(
            vec![(
                boolean(vec![(tq("a", 1.0), Occur::Must)], 0, 2.0),
                Occur::Must,
            )],
            0,
            1.0,
        );
        assert_eq!(full(nested), tq("a", 2.0));
        // A multi-phrase of one array becomes a coord-disabled boolean that
        // stays (two clauses).
        let multi = Query::MultiPhrase {
            field: Some("f".into()),
            term_arrays: vec![vec![term("f", "a"), term("f", "b")]],
            positions: vec![0],
            slop: 0,
            boost: 1.0,
        };
        assert_eq!(query_to_string(&full(multi)), "f:a f:b");
    }
}
