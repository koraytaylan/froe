//! `IndexSearcher.explain(query, doc)` and the `Explanation` text Oak's
//! `oak:scoreExplanation` column prints (QI §5.8, §6.8): the weight's
//! `explain` for the leaf holding the document, rendered with
//! `Float.toString` values.
//!
//! Oak's `LucenePropertyIndex.loadDocs` calls
//! `searcher.explain(query, doc.doc).toString()` for every hit of a batch,
//! before `convertToRow`, when the filter restricts `oak:scoreExplanation`
//! to IS NOT NULL. Each weight's `explain` lives beside its scorer
//! (`scoring::basic`, `scoring::boolean`), and
//! `TFIDFSimilarity.explainScore` in `basic::SimScorer`; this module is the
//! searcher's entry and the text.
//!
//! Ported from `search/IndexSearcher.java` (`explain`),
//! `index/ReaderUtil.java` (`subIndex`) and
//! `search/{Explanation,ComplexExplanation}.java` of `oak-lucene` 1.90.0's
//! vendored Lucene. Task 1349 `explain-lucene-scores` of plan 0013 filled
//! it.

use std::fmt;

use super::{IndexSearcher, misuse};
use crate::index::lucene::search::api::{Explanation, LeafReaderView, Query, SearchError, Weight};
use crate::index::lucene::search::scoring::basic::explanation_to_string;

/// `Explanation.toString()`: `toString(0)`, each node on its own line,
/// two spaces deeper per level, `Float.toString(value) + " = " +
/// description` (`(MATCH) ` or `(NON-MATCH) ` before the description of a
/// `ComplexExplanation` with a flag), each line ending in `\n`.
impl fmt::Display for Explanation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&explanation_to_string(self))
    }
}

impl IndexSearcher<'_, '_> {
    /// `explain(query, doc)`: `explain(createNormalizedWeight(query), doc)`
    /// for a global `doc`. Its `to_string()` is Oak's
    /// `oak:scoreExplanation` value.
    ///
    /// # Errors
    ///
    /// What the rewrite, the weights and the leaf's readers raise.
    pub(crate) fn explain(&self, query: &Query, doc: i32) -> Result<Explanation, SearchError> {
        let weight = self.create_normalized_weight(query)?;
        self.explain_weight(weight.as_ref(), doc)
    }

    /// `explain(weight, doc)`: the leaf `ReaderUtil.subIndex` picks and
    /// `weight.explain(leaf, doc - docBase)`.
    ///
    /// `subIndex`'s binary search lands on the last leaf whose `docBase` is
    /// at most `doc` (an exact hit scans on past the empty leaves sharing
    /// the base). Unlike [`IndexSearcher::leaf_of`] nothing bounds `doc`
    /// above: a `doc` past the reader (the `HitQueue` sentinel's
    /// `Integer.MAX_VALUE`, which Oak explains like any hit) is explained
    /// against the last leaf with a local id past its `maxDoc`, as Lucene
    /// does. A `doc` below the first leaf's base (a negative one, or any
    /// `doc` of a reader without leaves) is `leafContexts.get(-1)` in
    /// Lucene, a misuse no Oak hit provokes.
    ///
    /// # Errors
    ///
    /// What the weight raises, and the misuse above.
    pub(crate) fn explain_weight(
        &self,
        weight: &dyn Weight,
        doc: i32,
    ) -> Result<Explanation, SearchError> {
        let index = self
            .leaves
            .partition_point(|leaf| leaf.doc_base() <= doc)
            .checked_sub(1)
            .ok_or_else(|| {
                misuse(&format!(
                    "IndexOutOfBoundsException: Index -1 out of bounds for length {}",
                    self.leaves.len()
                ))
            })?;
        let leaf = &self.leaves[index];
        weight.explain(leaf as &dyn LeafReaderView, doc - leaf.doc_base())
    }
}

#[cfg(test)]
mod tests {
    //! Replays `lucene-explanation-vectors.tsv`, which
    //! `ExplanationVectors.java` printed from the pinned image's own
    //! `IndexSearcher.explain(query, doc).toString()` over the index of
    //! `lucene-search-vectors.txt`: `SearchVectors`' query corpus and the
    //! extra shapes below, for every rich document (deleted ones too), a
    //! filler every 1000 documents, `maxDoc` and `Integer.MAX_VALUE`.

    use super::super::IndexSearcher;
    use super::super::tests::{Clause, boolean, phrase, prefix, queries, term, text, unhex};
    use crate::index::lucene::search::api::{ConstantScoreInner, Occur, Query, SearchError};
    use crate::index::lucene::search::reader::segment::MemoryDirectory;
    use crate::index::lucene::search::reader::view::IndexReaderView;
    use crate::index::lucene::search::scoring::basic::tests::fixture;
    use crate::index::lucene::search::scoring::multi_term::DEFAULT_MAX_CLAUSE_COUNT;
    use crate::index::lucene::search::text::query_text::query_to_string;

    /// `ExplanationVectors.extraQueries()`, in its order.
    #[expect(clippy::too_many_lines, reason = "the corpus, one query per entry")]
    fn extra_queries() -> Vec<Query> {
        use Clause::{Query as Q, Word as W};
        use Occur::{Must, MustNot, Should};
        let with_boost = |query: Query, value: f32| match query {
            Query::Phrase {
                terms,
                positions,
                slop,
                ..
            } => Query::Phrase {
                terms,
                positions,
                slop,
                boost: value,
            },
            other => panic!("boost of {}", query_to_string(&other)),
        };
        vec![
            Query::MatchAll { boost: 2.5 },
            with_boost(phrase(0, &["quick", "fox"]), 3.0),
            Query::MultiPhrase {
                field: Some(":fulltext".to_owned()),
                term_arrays: vec![
                    vec![term(":fulltext", "the"), term(":fulltext", "a")],
                    vec![term(":fulltext", "dog")],
                ],
                positions: vec![0, 1],
                slop: 1,
                boost: 1.0,
            },
            boolean(
                false,
                0,
                1.0,
                vec![(Must, W("zebra")), (Should, W("quick"))],
            ),
            boolean(false, 0, 1.0, vec![(Must, W("the")), (MustNot, W("dog"))]),
            prefix("fil"),
            boolean(
                false,
                0,
                1.0,
                vec![
                    (Should, Q(Query::MatchAll { boost: 1.0 })),
                    (Should, W("quick")),
                ],
            ),
            Query::ConstantScore {
                inner: ConstantScoreInner::Query(Box::new(prefix("qu"))),
                boost: 1.5,
            },
            boolean(
                false,
                0,
                2.0,
                vec![
                    (Must, Q(with_boost(phrase(3, &["lazy", "dog"]), 0.5))),
                    (Should, W("sun")),
                ],
            ),
            Query::Term {
                term: term("nofield", "x"),
                boost: 1.0,
            },
            boolean(
                false,
                0,
                1.0,
                vec![(Must, W("absent")), (Should, W("quick"))],
            ),
            boolean(
                false,
                0,
                1.0,
                vec![
                    (
                        Should,
                        Q(boolean(
                            false,
                            0,
                            1.0,
                            vec![(Should, W("fox")), (Should, W("zebu")), (Should, W("red"))],
                        )),
                    ),
                    (Should, W("dog")),
                    (Should, W("sleeps")),
                ],
            ),
            boolean(
                false,
                0,
                1.0,
                vec![(Should, Q(text("quick", 1.0e-5))), (Should, W("dog"))],
            ),
            boolean(
                false,
                0,
                1.0,
                vec![
                    (
                        Should,
                        Q(Query::ConstantScore {
                            inner: ConstantScoreInner::Query(Box::new(text("lazy", 1.0))),
                            boost: 0.002,
                        }),
                    ),
                    (Should, Q(text("fox", 1.0e7))),
                ],
            ),
        ]
    }

    /// The vectors' escaping undone: `\\`, `\n`, `\t`, `\r`.
    fn unescape(text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                other => panic!("escape \\{other:?}"),
            }
        }
        out
    }

    /// The index whose files are the `<kind>\t<name>\t<hex>` rows of
    /// `vectors`.
    fn directory_of(vectors: &str, kind: &str) -> MemoryDirectory {
        let mut directory = MemoryDirectory::default();
        for line in vectors.lines() {
            let mut fields = line.split('\t');
            if fields.next() != Some(kind) {
                continue;
            }
            let name = fields.next().expect("a name");
            let bytes = unhex(fields.next().expect("bytes"));
            directory.files.insert(name.to_owned(), bytes);
        }
        directory
    }

    /// The index of `lucene-search-vectors.txt`.
    fn search_directory() -> MemoryDirectory {
        directory_of(&fixture("lucene-search-vectors.txt"), "index")
    }

    /// `ExplanationVectors.singleQueries()`, in its order.
    fn single_queries() -> Vec<Query> {
        use Occur::{Must, MustNot, Should};
        let term_query = |field: &str, text: &str| Query::Term {
            term: term(field, text),
            boost: 1.0,
        };
        let phrase = |field: &str, words: &[&str], slop: i32| Query::Phrase {
            terms: words.iter().map(|word| term(field, word)).collect(),
            positions: vec![0, 1],
            slop,
            boost: 1.0,
        };
        let pair = |first: (Query, Occur), second: (Query, Occur)| Query::Boolean {
            clauses: vec![first, second],
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        };
        vec![
            term_query("f", "a"),
            term_query("f", "d"),
            term_query("g", "a"),
            Query::Term {
                term: term("f", "a"),
                boost: f32::NEG_INFINITY,
            },
            phrase("g", &["a", "b"], 0),
            phrase("g", &["b", "a"], 2),
            phrase("f", &["a", "b"], 0),
            Query::MatchAll { boost: 1.0 },
            Query::ConstantScore {
                inner: ConstantScoreInner::Query(Box::new(term_query("g", "c"))),
                boost: 1.0,
            },
            Query::Prefix {
                prefix: term("g", "a"),
                boost: 1.0,
            },
            pair((term_query("g", "a"), Must), (term_query("g", "c"), Should)),
            pair(
                (term_query("g", "b"), Should),
                (term_query("g", "c"), MustNot),
            ),
        ]
    }

    /// Replays the `<prefix>query` and `<prefix>explain` rows of the
    /// vectors over `directory` and `queries`; returns how many were
    /// explained.
    fn replay(directory: &MemoryDirectory, prefix: &str, queries: &[Query]) -> usize {
        let reader = IndexReaderView::open(directory)
            .expect("the index opens")
            .expect("a commit");
        let searcher = IndexSearcher::new(&reader, DEFAULT_MAX_CLAUSE_COUNT);
        let vectors = fixture("lucene-explanation-vectors.tsv");
        let (mut explained, mut seen_queries) = (0, 0);
        for line in vectors.lines() {
            let fields: Vec<&str> = line.splitn(4, '\t').collect();
            let Some(kind) = fields[0].strip_prefix(prefix) else {
                continue;
            };
            if kind.contains('-') {
                continue;
            }
            match kind {
                "query" => {
                    seen_queries += 1;
                    let query = &queries[fields[1].parse::<usize>().expect("a query id")];
                    assert_eq!(query_to_string(query), fields[2], "query {}", fields[1]);
                }
                "explain" => {
                    explained += 1;
                    let query = &queries[fields[1].parse::<usize>().expect("a query id")];
                    let doc: i32 = fields[2].parse().expect("a doc");
                    let actual = match searcher.explain(query, doc) {
                        Ok(explanation) => explanation.to_string(),
                        Err(SearchError::Corrupt(message))
                            if message.starts_with("searcher misuse: ") =>
                        {
                            format!("!{}", &message["searcher misuse: ".len()..])
                        }
                        Err(error) => format!("!froe: {error}"),
                    };
                    assert_eq!(
                        actual,
                        unescape(fields[3]),
                        "{prefix}query {} doc {doc}",
                        fields[1]
                    );
                }
                _ => {}
            }
        }
        assert_eq!(seen_queries, queries.len());
        explained
    }

    #[test]
    fn every_explanation_matches_lucene() {
        let mut queries = queries();
        queries.extend(extra_queries());
        let explained = replay(&search_directory(), "", &queries);
        assert!(explained > 2000, "{explained} explanations");
    }

    /// With one leaf, the sentinel hit's `Integer.MAX_VALUE` is the leaf's
    /// `NO_MORE_DOCS`, which an exhausted scorer reports as reached.
    #[test]
    fn a_single_leaf_explains_the_sentinel_as_lucene() {
        let vectors = fixture("lucene-explanation-vectors.tsv");
        let directory = directory_of(&vectors, "single-index");
        let explained = replay(&directory, "single-", &single_queries());
        assert!(explained > 90, "{explained} explanations");
    }

    #[test]
    fn a_document_below_every_leaf_is_misuse() {
        let directory = search_directory();
        let reader = IndexReaderView::open(&directory)
            .expect("the index opens")
            .expect("a commit");
        let searcher = IndexSearcher::new(&reader, DEFAULT_MAX_CLAUSE_COUNT);
        let error = searcher
            .explain(&text("quick", 1.0), -1)
            .expect_err("no leaf");
        assert_eq!(
            error.to_string(),
            "corrupt Lucene index: searcher misuse: IndexOutOfBoundsException: Index -1 out of bounds for length 3"
        );
    }
}
