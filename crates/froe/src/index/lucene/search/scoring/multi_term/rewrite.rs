//! `MultiTermQuery.rewrite(reader)` under the three rewrite methods Oak's
//! queries meet (QI §5.6.1):
//!
//! * `CONSTANT_SCORE_AUTO_REWRITE_DEFAULT`, every class but `FuzzyQuery`:
//!   the accepted terms are collected leaf by leaf until 350 distinct
//!   terms (or `maxClauseCount`) or `docFreq`s summing to 0.1 % of
//!   `maxDoc` cut the collection off, which gives
//!   `ConstantScoreQuery(MultiTermQueryWrapperFilter(q))`; otherwise
//!   `ConstantScoreQuery(BooleanQuery(disableCoord))` of the terms in term
//!   order. Both carry the query's boost.
//! * `TopTermsScoringBooleanQueryRewrite(maxExpansions)`, `FuzzyQuery`'s
//!   own: the `min(maxExpansions, maxClauseCount)` best terms by boost,
//!   then term, as `SHOULD` term queries in term order, each boosted by the
//!   query's boost times its own.
//! * `SCORING_BOOLEAN_QUERY_REWRITE`, which the fallback highlighter sets
//!   on a clone of every multi-term query: every accepted term, in term
//!   order, boosted the same way; `TooManyClauses` once a distinct term
//!   past `maxClauseCount` is collected.
//!
//! Ported from the Apache-licensed `search/{ConstantScoreAutoRewrite,
//! TopTermsRewrite,ScoringRewrite,TermCollectingRewrite,MultiTermQuery}.java`
//! of `oak-lucene` 1.90.0.
//!
//! `TopTermsRewrite` also feeds `FuzzyTermsEnum` its queue's bottom, so the
//! enum may narrow to fewer edits; it only stops visiting terms the full
//! queue would reject (a lower boost, or an equal boost on a later term,
//! across leaves too), so ranking every accepted term gives the same
//! queue. The image's jar agrees (`tests/fixtures/lucene-multi-term`).

use std::collections::{BTreeMap, HashSet};

use crate::index::lucene::search::api::{
    ConstantScoreInner, LeafReaderView, Occur, Query, SearchError, Term,
};

use super::{AcceptedTerms, Visit};
use crate::java_text::JavaText;

/// `BooleanQuery.maxClauseCount`'s default, which Oak's
/// `booleanClauseLimit` keeps unless configured.
pub(crate) const DEFAULT_MAX_CLAUSE_COUNT: usize = 1024;

/// `ConstantScoreAutoRewrite.DEFAULT_TERM_COUNT_CUTOFF`.
const TERM_COUNT_CUTOFF: usize = 350;

/// `ConstantScoreAutoRewrite.DEFAULT_DOC_COUNT_PERCENT`.
const DOC_COUNT_PERCENT: f64 = 0.1;

/// The rewrites of one reader: its leaves in order, and the boolean clause
/// limit.
pub(crate) struct MultiTermRewriter<'r> {
    leaves: &'r [&'r dyn LeafReaderView],
    max_clause_count: usize,
}

impl<'r> MultiTermRewriter<'r> {
    /// The rewriter of the reader whose leaves are `leaves`.
    pub(crate) fn new(leaves: &'r [&'r dyn LeafReaderView], max_clause_count: usize) -> Self {
        Self {
            leaves,
            max_clause_count,
        }
    }

    /// `query.rewrite(reader)` under the class's own rewrite method: the
    /// multi-term hook of `query_text::rewrite` (`Ok(None)` for a query
    /// that is not a multi-term one).
    ///
    /// # Errors
    ///
    /// What [`AcceptedTerms::of`] and reading the leaves raise.
    pub(crate) fn rewrite(&self, query: &Query) -> Result<Option<Query>, SearchError> {
        let Some(accepted) = AcceptedTerms::of(query)? else {
            return Ok(None);
        };
        let rewritten = match query {
            Query::Fuzzy { max_expansions, .. } => {
                let size = usize::try_from(*max_expansions).unwrap_or(0);
                self.top_terms(query, &accepted, size.min(self.max_clause_count))?
            }
            _ => self.constant_score_auto(query, &accepted)?,
        };
        Ok(Some(rewritten))
    }

    /// `query` with `SCORING_BOOLEAN_QUERY_REWRITE`, rewritten; a query
    /// that is not a multi-term one comes back as it is.
    ///
    /// # Errors
    ///
    /// [`SearchError::TooManyClauses`] past the clause limit, and what
    /// [`AcceptedTerms::of`] and reading the leaves raise.
    pub(crate) fn scoring_boolean(&self, query: &Query) -> Result<Query, SearchError> {
        let Some(accepted) = AcceptedTerms::of(query)? else {
            return Ok(query.clone());
        };
        let mut terms: BTreeMap<Vec<u8>, f32> = BTreeMap::new();
        for leaf in self.leaves {
            accepted.visit(*leaf, &mut |term, _, boost| {
                if !terms.contains_key(term) {
                    terms.insert(term.to_vec(), boost);
                    if terms.len() > self.max_clause_count {
                        return Err(SearchError::TooManyClauses);
                    }
                }
                Ok(Visit::Continue)
            })?;
        }
        Ok(scoring_boolean_query(&accepted.field, query.boost(), terms))
    }

    /// `ConstantScoreAutoRewrite.rewrite`.
    fn constant_score_auto(
        &self,
        query: &Query,
        accepted: &AcceptedTerms,
    ) -> Result<Query, SearchError> {
        let max_doc: i64 = self
            .leaves
            .iter()
            .map(|leaf| i64::from(leaf.max_doc()))
            .sum();
        // `(int) ((docCountPercent / 100.) * reader.maxDoc())`.
        #[expect(clippy::cast_precision_loss, reason = "Java widens maxDoc to double")]
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Java's (int) of a double saturates as `as` does"
        )]
        let doc_count_cutoff = ((DOC_COUNT_PERCENT / 100.0) * max_doc as f64) as i32;
        let term_count_limit = self.max_clause_count.min(TERM_COUNT_CUTOFF);
        let mut pending: HashSet<Vec<u8>> = HashSet::new();
        let mut doc_visit_count: i32 = 0;
        let mut cut_off = false;
        for leaf in self.leaves {
            let visit = accepted.visit(*leaf, &mut |term, doc_freq, _| {
                pending.insert(term.to_vec());
                doc_visit_count = doc_visit_count.wrapping_add(doc_freq);
                if pending.len() >= term_count_limit || doc_visit_count >= doc_count_cutoff {
                    cut_off = true;
                    return Ok(Visit::Stop);
                }
                Ok(Visit::Continue)
            })?;
            if visit == Visit::Stop {
                break;
            }
        }
        let inner = if cut_off {
            ConstantScoreInner::MultiTermFilter(Box::new(query.clone()))
        } else {
            let mut terms: Vec<Vec<u8>> = pending.into_iter().collect();
            terms.sort_unstable();
            let clauses = terms
                .into_iter()
                .map(|bytes| term_clause(&accepted.field, bytes, 1.0))
                .collect();
            ConstantScoreInner::Query(Box::new(coord_disabled(clauses)))
        };
        Ok(Query::ConstantScore {
            inner,
            boost: query.boost(),
        })
    }

    /// `TopTermsRewrite.rewrite` keeping `size` terms.
    fn top_terms(
        &self,
        query: &Query,
        accepted: &AcceptedTerms,
        size: usize,
    ) -> Result<Query, SearchError> {
        let mut terms: BTreeMap<Vec<u8>, f32> = BTreeMap::new();
        for leaf in self.leaves {
            accepted.visit(*leaf, &mut |term, _, boost| {
                if size == 0 {
                    // The full queue's `peek()` is `null` when it holds
                    // nothing, and `t.boost` throws.
                    return Err(SearchError::Corrupt(
                        "FuzzyQuery with maxExpansions 0: TopTermsRewrite throws NullPointerException".to_owned(),
                    ));
                }
                terms.entry(term.to_vec()).or_insert(boost);
                Ok(Visit::Continue)
            })?;
        }
        // The queue keeps the best `size` by boost, an equal boost
        // favouring the smaller term (`ScoreTerm.compareTo`).
        let mut ranked: Vec<(Vec<u8>, f32)> = terms.into_iter().collect();
        ranked.sort_by(|(first_term, first_boost), (second_term, second_boost)| {
            second_boost
                .total_cmp(first_boost)
                .then_with(|| first_term.cmp(second_term))
        });
        ranked.truncate(size);
        ranked.sort_by(|(first, _), (second, _)| first.cmp(second));
        Ok(scoring_boolean_query(
            &accepted.field,
            query.boost(),
            ranked,
        ))
    }
}

/// The `ScoringRewrite` hook of the fallback highlighter:
/// `SCORING_BOOLEAN_QUERY_REWRITE` against its one-document reader, with
/// the default clause limit.
///
/// # Errors
///
/// As [`MultiTermRewriter::scoring_boolean`].
pub(crate) fn scoring_rewrite(
    query: &Query,
    leaf: &dyn LeafReaderView,
) -> Result<Query, SearchError> {
    let leaves = [leaf];
    MultiTermRewriter::new(&leaves, DEFAULT_MAX_CLAUSE_COUNT).scoring_boolean(query)
}

/// `new BooleanQuery(true)` of one `SHOULD` term query per term, in the
/// order given, each boosted by `query_boost * boost`.
fn scoring_boolean_query(
    field: &JavaText,
    query_boost: f32,
    terms: impl IntoIterator<Item = (Vec<u8>, f32)>,
) -> Query {
    let clauses = terms
        .into_iter()
        .map(|(bytes, boost)| term_clause(field, bytes, query_boost * boost))
        .collect();
    coord_disabled(clauses)
}

/// A `SHOULD` clause of `new TermQuery(term)` with `setBoost(boost)`.
fn term_clause(field: &JavaText, bytes: Vec<u8>, boost: f32) -> (Query, Occur) {
    let term = Term {
        field: field.clone(),
        bytes,
    };
    (Query::Term { term, boost }, Occur::Should)
}

/// `new BooleanQuery(true)` over `clauses`.
fn coord_disabled(clauses: Vec<(Query, Occur)>) -> Query {
    Query::Boolean {
        clauses,
        disable_coord: true,
        minimum_should_match: 0,
        boost: 1.0,
    }
}

#[cfg(test)]
mod tests {
    //! Replays `tests/fixtures/lucene-multi-term`: the image jar's
    //! rewrites of every query in `inputs.tsv` over the term dictionaries
    //! it describes, each segment a leaf.

    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    use super::*;
    use crate::index::lucene::analysis::numeric::{double_terms, integer_terms, long_terms};
    use crate::index::lucene::codec::field_infos::FieldInfo;
    use crate::index::lucene::search::api::{
        BinaryValues, NumericBounds, NumericValues, Postings, PostingsFlags, SeekStatus,
        SortedSetValues, SortedValues, TermsEnum,
    };
    use crate::index::lucene::segment_reader::StoredDocument;

    use super::super::regexp::{self, RegexpError};

    const INPUTS: &str =
        include_str!("../../../../../../tests/fixtures/lucene-multi-term/inputs.tsv");
    const VECTORS: &str =
        include_str!("../../../../../../tests/fixtures/lucene-multi-term/vectors.tsv");

    /// One segment: its document count and each field's terms with their
    /// `docFreq`, in byte order.
    #[derive(Default)]
    struct FixtureLeaf {
        max_doc: i32,
        fields: BTreeMap<String, Vec<(Vec<u8>, i32)>>,
    }

    impl LeafReaderView for FixtureLeaf {
        fn max_doc(&self) -> i32 {
            self.max_doc
        }
        fn doc_base(&self) -> i32 {
            0
        }
        fn is_live(&self, _doc: i32) -> bool {
            true
        }
        fn field(&self, _name: &str) -> Option<&FieldInfo> {
            None
        }
        fn terms(&self, field: &str) -> Result<Option<Box<dyn TermsEnum + '_>>, SearchError> {
            Ok(self.fields.get(field).map(|terms| {
                Box::new(FixtureTerms {
                    terms,
                    current: None,
                }) as Box<dyn TermsEnum>
            }))
        }
        fn norms(&self, _field: &str) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
            Ok(None)
        }
        fn numeric_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
            Ok(None)
        }
        fn binary_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn BinaryValues + '_>>, SearchError> {
            Ok(None)
        }
        fn sorted_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn SortedValues + '_>>, SearchError> {
            Ok(None)
        }
        fn sorted_set_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn SortedSetValues + '_>>, SearchError> {
            Ok(None)
        }
        fn document(&self, _doc: i32) -> Result<StoredDocument, SearchError> {
            Err(SearchError::NotBuilt("fixture leaves store nothing"))
        }
    }

    struct FixtureTerms<'a> {
        terms: &'a [(Vec<u8>, i32)],
        current: Option<usize>,
    }

    impl TermsEnum for FixtureTerms<'_> {
        fn seek_exact(&mut self, term: &[u8]) -> Result<bool, SearchError> {
            Ok(self.seek_ceil(term)? == SeekStatus::Found)
        }
        fn seek_ceil(&mut self, term: &[u8]) -> Result<SeekStatus, SearchError> {
            let index = self
                .terms
                .partition_point(|(bytes, _)| bytes.as_slice() < term);
            self.current = Some(index);
            Ok(match self.terms.get(index) {
                None => SeekStatus::End,
                Some((bytes, _)) if bytes.as_slice() == term => SeekStatus::Found,
                Some(_) => SeekStatus::NotFound,
            })
        }
        fn next(&mut self) -> Result<Option<&[u8]>, SearchError> {
            let next = self.current.map_or(0, |index| index + 1);
            self.current = Some(next.min(self.terms.len()));
            Ok(self.terms.get(next).map(|(bytes, _)| bytes.as_slice()))
        }
        fn term(&self) -> &[u8] {
            self.current
                .and_then(|index| self.terms.get(index))
                .map_or(&[], |(bytes, _)| bytes.as_slice())
        }
        fn doc_freq(&self) -> i32 {
            self.current
                .and_then(|index| self.terms.get(index))
                .map_or(0, |(_, doc_freq)| *doc_freq)
        }
        fn total_term_freq(&self) -> i64 {
            -1
        }
        fn postings(&self, _flags: PostingsFlags) -> Result<Box<dyn Postings + '_>, SearchError> {
            Err(SearchError::NotBuilt("fixture leaves have no postings"))
        }
    }

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&text[at..at + 2], 16).expect("hex"))
            .collect()
    }

    fn to_hex(bytes: &[u8]) -> String {
        bytes.iter().fold(String::new(), |mut out, byte| {
            let _ = write!(out, "{byte:02x}");
            out
        })
    }

    /// A `segment` line's leaf: document `i` holds every item whose
    /// `docFreq` exceeds `i`, so a term's `docFreq` is its items' largest.
    fn segment(field: &str, items: &str) -> FixtureLeaf {
        let mut terms: BTreeMap<Vec<u8>, i32> = BTreeMap::new();
        let mut max_doc = 0;
        for item in items.split(' ') {
            let (value, doc_freq) = item.rsplit_once(':').expect("item");
            let doc_freq: i32 = doc_freq.parse().expect("docFreq");
            max_doc = max_doc.max(doc_freq);
            let expanded: Vec<Vec<u8>> = match value.split_once(':') {
                None => vec![hex(value)],
                Some(("long", number)) => long_terms(number.parse().expect("long"))
                    .into_iter()
                    .map(|term| term.bytes)
                    .collect(),
                Some(("int", number)) => integer_terms(number.parse().expect("int"))
                    .into_iter()
                    .map(|term| term.bytes)
                    .collect(),
                Some((_, bits)) => {
                    let value = f64::from_bits(u64::from_str_radix(bits, 16).expect("bits"));
                    double_terms(value)
                        .into_iter()
                        .map(|term| term.bytes)
                        .collect()
                }
            };
            for term in expanded {
                let entry = terms.entry(term).or_default();
                *entry = (*entry).max(doc_freq);
            }
        }
        FixtureLeaf {
            max_doc,
            fields: BTreeMap::from([(field.to_owned(), terms.into_iter().collect())]),
        }
    }

    fn bound(text: &str) -> Option<Vec<u8>> {
        (text != "-").then(|| hex(text))
    }

    fn flag(text: &str) -> bool {
        text == "1"
    }

    /// The query a `query` line's fields after the identifier describe.
    fn query(fields: &[&str]) -> Query {
        let boost = f32::from_bits(u32::from_str_radix(fields[0], 16).expect("boost"));
        let field = fields[2].to_owned();
        let term = |bytes: &str| Term {
            field: field.clone().into(),
            bytes: hex(bytes),
        };
        match fields[1] {
            "prefix" => Query::Prefix {
                prefix: term(fields[3]),
                boost,
            },
            "wildcard" => Query::Wildcard {
                term: term(fields[3]),
                boost,
            },
            "regexp" => Query::Regexp {
                term: term(fields[3]),
                boost,
            },
            "range" => Query::TermRange {
                field: field.into(),
                lower: bound(fields[3]),
                upper: bound(fields[4]),
                include_lower: flag(fields[5]),
                include_upper: flag(fields[6]),
                boost,
            },
            "numeric" => Query::NumericRange {
                field,
                precision_step: 4,
                bounds: numeric_bounds(fields[3], fields[4], fields[5]),
                min_inclusive: flag(fields[6]),
                max_inclusive: flag(fields[7]),
                boost,
            },
            _ => Query::Fuzzy {
                term: term(fields[3]),
                max_edits: fields[4].parse().expect("edits"),
                prefix_length: fields[5].parse().expect("prefix"),
                max_expansions: fields[6].parse().expect("expansions"),
                transpositions: flag(fields[7]),
                boost,
            },
        }
    }

    fn numeric_bounds(kind: &str, min: &str, max: &str) -> NumericBounds {
        fn open(text: &str) -> Option<&str> {
            (text != "-").then_some(text)
        }
        match kind {
            "long" => NumericBounds::Long {
                min: open(min).map(|text| text.parse().expect("long")),
                max: open(max).map(|text| text.parse().expect("long")),
            },
            "int" => NumericBounds::Int {
                min: open(min).map(|text| text.parse().expect("int")),
                max: open(max).map(|text| text.parse().expect("int")),
            },
            _ => {
                let double =
                    |text: &str| f64::from_bits(u64::from_str_radix(text, 16).expect("bits"));
                NumericBounds::Double {
                    min: open(min).map(double),
                    max: open(max).map(double),
                }
            }
        }
    }

    /// `Oracle.dump`.
    fn dump(query: &Query) -> String {
        match query {
            Query::ConstantScore { inner, boost } => {
                let inner = match inner {
                    ConstantScoreInner::MultiTermFilter(_) => "filter".to_owned(),
                    ConstantScoreInner::Query(query) => dump(query),
                };
                format!("CS({:08x})[{inner}]", boost.to_bits())
            }
            Query::Boolean {
                clauses,
                disable_coord,
                minimum_should_match,
                boost,
            } => {
                let mut out = format!(
                    "B({},{minimum_should_match},{:08x}){{",
                    u8::from(*disable_coord),
                    boost.to_bits()
                );
                for (clause, occur) in clauses {
                    out.push_str(match occur {
                        Occur::Must => "+",
                        Occur::MustNot => "-",
                        Occur::Should => "",
                    });
                    out.push_str(&dump(clause));
                    out.push(';');
                }
                out + "}"
            }
            Query::Term { term, boost } => {
                format!("T({},{:08x})", to_hex(&term.bytes), boost.to_bits())
            }
            other => format!("?{other:?}"),
        }
    }

    fn outcome(result: Result<Query, SearchError>) -> String {
        match result {
            Ok(query) => dump(&query),
            Err(SearchError::TooManyClauses) => {
                "!TooManyClauses: maxClauseCount is set to 1024".to_owned()
            }
            Err(error) => format!("!{error}"),
        }
    }

    /// What constructing a `RegexpQuery` over `bytes` throws, as the
    /// oracle prints it.
    fn construction_failure(bytes: &[u8]) -> Option<String> {
        let units: Vec<u16> = crate::index::lucene::search::text::query_text::term_text(bytes)
            .encode_utf16()
            .collect();
        let error = regexp::parse(&units)
            .and_then(|expression| expression.to_automaton())
            .err()?;
        Some(match error {
            RegexpError::NumberFormat(message) => format!("!NumberFormatException: {message}"),
            other => format!("!IllegalArgumentException: {other}"),
        })
    }

    /// Every outcome froe computes for the inputs, keyed as the vectors
    /// are.
    fn replay() -> BTreeMap<(String, String, String), String> {
        let mut outcomes = BTreeMap::new();
        let mut case = String::new();
        let mut leaves: Vec<FixtureLeaf> = Vec::new();
        for line in INPUTS.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            match fields[0] {
                "case" => {
                    case = fields[1].to_owned();
                    leaves.clear();
                }
                "segment" => leaves.push(segment(fields[1], fields[2])),
                "empty" => leaves.push(FixtureLeaf {
                    max_doc: fields[1].parse().expect("count"),
                    fields: BTreeMap::new(),
                }),
                _ => {
                    let key = |kind: &str| (case.clone(), fields[1].to_owned(), kind.to_owned());
                    let query = query(&fields[2..]);
                    if let Query::Regexp { term, .. } = &query
                        && let Some(failure) = construction_failure(&term.bytes)
                    {
                        outcomes.insert(key("construct"), failure);
                        continue;
                    }
                    let views: Vec<&dyn LeafReaderView> = leaves
                        .iter()
                        .map(|leaf| leaf as &dyn LeafReaderView)
                        .collect();
                    let rewriter = MultiTermRewriter::new(&views, DEFAULT_MAX_CLAUSE_COUNT);
                    let default = rewriter
                        .rewrite(&query)
                        .map(|rewritten| rewritten.expect("a multi-term query"));
                    outcomes.insert(key("default"), outcome(default));
                    outcomes.insert(key("scoring"), outcome(rewriter.scoring_boolean(&query)));
                }
            }
        }
        outcomes
    }

    fn prefix(bytes: &[u8], boost: f32) -> Query {
        let prefix = Term {
            field: "f".into(),
            bytes: bytes.to_vec(),
        };
        Query::Prefix { prefix, boost }
    }

    fn small_leaf() -> FixtureLeaf {
        segment("f", "6162:1 6163:2 62:1")
    }

    #[test]
    fn the_query_rewrite_takes_the_rewriter_as_its_multi_term_hook() {
        use crate::index::lucene::search::text::query_text::rewrite;
        let leaf = small_leaf();
        let leaves: [&dyn LeafReaderView; 1] = [&leaf];
        let rewriter = MultiTermRewriter::new(&leaves, DEFAULT_MAX_CLAUSE_COUNT);
        let query = Query::Boolean {
            clauses: vec![(prefix(b"a", 2.0), Occur::Must)],
            disable_coord: false,
            minimum_should_match: 0,
            boost: 1.0,
        };
        let rewritten =
            rewrite(query, &mut |query: &Query| rewriter.rewrite(query)).expect("rewrites");
        // Three documents: the cut-off is 0, so the first term cuts off.
        assert_eq!(dump(&rewritten), "CS(40000000)[filter]");
        assert_eq!(
            rewriter
                .rewrite(&Query::MatchAll { boost: 1.0 })
                .expect("no failure"),
            None
        );
    }

    #[test]
    fn the_highlighter_takes_scoring_rewrite_as_its_hook() {
        use crate::index::lucene::search::text::fallback_highlight::ScoringRewrite;
        let hook: &mut ScoringRewrite<'_> = &mut scoring_rewrite;
        let leaf = small_leaf();
        let rewritten = hook(&prefix(b"a", 0.5), &leaf).expect("rewrites");
        assert_eq!(
            dump(&rewritten),
            "B(1,0,3f800000){T(6162,3f000000);T(6163,3f000000);}"
        );
    }

    #[test]
    fn the_scoring_rewrite_refuses_a_clause_past_the_limit() {
        let leaf = small_leaf();
        let leaves: [&dyn LeafReaderView; 1] = [&leaf];
        let at_limit = MultiTermRewriter::new(&leaves, 3).scoring_boolean(&prefix(b"", 1.0));
        assert!(at_limit.is_ok());
        let past_limit = MultiTermRewriter::new(&leaves, 2).scoring_boolean(&prefix(b"", 1.0));
        assert!(matches!(past_limit, Err(SearchError::TooManyClauses)));
    }

    #[test]
    fn every_rewrite_matches_the_image() {
        let expected: BTreeMap<(String, String, String), String> = VECTORS
            .lines()
            .map(|line| {
                let fields: Vec<&str> = line.splitn(4, '\t').collect();
                (
                    (
                        fields[0].to_owned(),
                        fields[1].to_owned(),
                        fields[2].to_owned(),
                    ),
                    fields[3].to_owned(),
                )
            })
            .collect();
        let actual = replay();
        let mismatches: Vec<String> = expected
            .iter()
            .filter(|(key, value)| actual.get(*key) != Some(*value))
            .map(|(key, value)| {
                format!("{key:?}\n  image: {value}\n  froe:  {:?}", actual.get(key))
            })
            .collect();
        assert_eq!(actual.len(), expected.len(), "outcome count");
        assert!(
            mismatches.is_empty(),
            "{} mismatches:\n{}",
            mismatches.len(),
            mismatches
                .iter()
                .take(12)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
