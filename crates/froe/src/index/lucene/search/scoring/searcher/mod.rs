//! Lucene 4.7.2's `IndexSearcher` as Oak drives it: the per-leaf search
//! loop over `docBase`s, `TopScoreDocCollector` and `TopFieldCollector`
//! with their tie-breaking, the sort comparators and where their values
//! come from, `searchAfter` across Oak's batches, and `explain`.
//!
//! QI §5.1–§5.3 and §5.7 specify the search and collection, which task 1348
//! `collect-sort-and-page-hits` of plan 0013 filled:
//!
//! * this module — [`IndexSearcher`]: `createNormalizedWeight` (the rewrite
//!   to a fixpoint, `createWeight` for every query class, normalization),
//!   the search loop, `search` and `searchAfter`, sorted or not;
//! * `collector` — the top-docs collectors and their queues;
//! * `comparator` — the sort fields and the values they compare;
//! * `explanation` — `explain`, which task 1349 `explain-lucene-scores`
//!   adds (QI §5.8).
//!
//! Ported from `search/IndexSearcher.java`,
//! `search/MultiTermQueryWrapperFilter.java` and each query class's
//! `createWeight` of `oak-lucene` 1.90.0's vendored Lucene.
//!
//! The search is single-threaded over the leaves in `segments_N` order, as
//! Oak's searcher has no executor (QI §5.1).

#![allow(
    dead_code,
    reason = "plan 0013's Lucene cursor (task 1357), explanations (1349) and auxiliary features are the callers"
)]

mod collector;
mod comparator;
mod explanation;
#[cfg(test)]
mod tests;

#[allow(
    unused_imports,
    reason = "plan 0013's Lucene cursor (task 1357) and facets (task 1360) are the callers"
)]
pub(crate) use collector::{FieldDoc, ScoreDoc, TopDocs, TopFieldCollector, TopScoreDocCollector};
#[allow(
    unused_imports,
    reason = "plan 0013's Lucene cursor (task 1357) builds Oak's sort"
)]
pub(crate) use comparator::{SortField, SortType, SortValue, java_double_compare};

use crate::index::lucene::search::api::{
    Collector, ConstantScoreInner, DocIdSetIterator, LeafReaderView, NO_MORE_DOCS, Query, Scorer,
    SearchError, TermsEnum, Weight,
};
use crate::index::lucene::search::reader::view::{IndexReaderView, LeafView};
use crate::index::lucene::search::scoring::basic::{
    ConstantInner, ConstantWeight, LeafFilter, MatchAllWeight, PhraseWeight, TermWeight,
    multi_term_doc_id_set,
};
use crate::index::lucene::search::scoring::boolean::BooleanWeight;
use crate::index::lucene::search::scoring::multi_term::{AcceptedTerms, MultiTermRewriter, Visit};
use crate::index::lucene::search::scoring::similarity::normalization::normalization_norm;
use crate::index::lucene::search::text::query_text::{query_to_string, rewrite, rewrite_once};
use crate::java_text::JavaText;

/// A query or call Lucene would reject with a runtime exception no Oak
/// path provokes (`UnsupportedOperationException`,
/// `IllegalArgumentException`).
fn misuse(what: &str) -> SearchError {
    SearchError::Corrupt(format!("searcher misuse: {what}"))
}

/// `new IndexSearcher(reader)` over a [`IndexReaderView`], with the
/// boolean clause limit Oak configured (`booleanClauseLimit`, QI §5.6.1).
pub(crate) struct IndexSearcher<'r, 'd> {
    reader: &'r IndexReaderView<'d>,
    /// `leafContexts`, in `segments_N` order.
    leaves: Vec<LeafView<'r>>,
    max_clause_count: usize,
}

impl<'r, 'd> IndexSearcher<'r, 'd> {
    /// The searcher of `reader`; `max_clause_count` is
    /// `BooleanQuery.getMaxClauseCount()` (the image's 1024).
    pub(crate) fn new(reader: &'r IndexReaderView<'d>, max_clause_count: usize) -> Self {
        Self {
            reader,
            leaves: reader.leaves().collect(),
            max_clause_count,
        }
    }

    /// The reader.
    pub(crate) const fn reader(&self) -> &'r IndexReaderView<'d> {
        self.reader
    }

    /// `leaves()`, each with its `ord` and `docBase`.
    pub(crate) fn leaves(&self) -> &[LeafView<'r>] {
        &self.leaves
    }

    /// `ReaderUtil.subIndex(doc, leaves)`: the leaf holding the global
    /// `doc` and its segment-local id.
    pub(crate) fn leaf_of(&self, doc: i32) -> Option<(&LeafView<'r>, i32)> {
        // The last leaf whose `docBase <= doc`; empty leaves share their
        // successor's base, and Lucene's binary search lands on the last of
        // them too.
        let index = self
            .leaves
            .partition_point(|leaf| leaf.doc_base() <= doc)
            .checked_sub(1)?;
        let leaf = &self.leaves[index];
        let local = doc - leaf.doc_base();
        (local < leaf.max_doc()).then_some((leaf, local))
    }

    /// `IndexSearcher.rewrite(query)`: every rewrite to a fixpoint, the
    /// multi-term ones against this reader's terms (QI §5.3.1, §5.6).
    ///
    /// # Errors
    ///
    /// What the multi-term rewrites raise.
    pub(crate) fn rewrite(&self, query: &Query) -> Result<Query, SearchError> {
        let leaves: Vec<&dyn LeafReaderView> = self
            .leaves
            .iter()
            .map(|leaf| leaf as &dyn LeafReaderView)
            .collect();
        let rewriter = MultiTermRewriter::new(&leaves, self.max_clause_count);
        rewrite(query.clone(), &mut |query| rewriter.rewrite(query))
    }

    /// `query.createWeight(searcher)` for a rewritten query.
    ///
    /// A phrase of one term or none, or a multi-phrase of one array or
    /// none, is weighted as what it rewrites to; a multi-term query (only
    /// reachable unrewritten) or a `mlt?` placeholder has no weight
    /// (`Query.createWeight` throws `UnsupportedOperationException`).
    ///
    /// # Errors
    ///
    /// A terms dictionary that cannot be read, and the misuse above.
    pub(crate) fn create_weight(&self, query: &Query) -> Result<Box<dyn Weight>, SearchError> {
        let text = query_to_string(query);
        Ok(match query {
            Query::Term { term, boost } => {
                Box::new(TermWeight::new(self.reader, term, *boost, text)?)
            }
            Query::Phrase {
                terms,
                positions,
                slop,
                boost,
            } => {
                if terms.len() < 2 {
                    return self.create_rewritten_weight(query);
                }
                Box::new(PhraseWeight::phrase(
                    self.reader,
                    terms,
                    positions,
                    *slop,
                    *boost,
                    text,
                )?)
            }
            Query::MultiPhrase {
                field,
                term_arrays,
                positions,
                slop,
                boost,
            } => {
                if term_arrays.len() < 2 {
                    return self.create_rewritten_weight(query);
                }
                let field = field
                    .as_ref()
                    .ok_or_else(|| misuse("a multi-phrase without a field"))?;
                Box::new(PhraseWeight::multi_phrase(
                    self.reader,
                    field,
                    term_arrays,
                    positions,
                    *slop,
                    *boost,
                    text,
                )?)
            }
            Query::Boolean {
                clauses,
                disable_coord,
                minimum_should_match,
                boost,
            } => Box::new(BooleanWeight::new(
                clauses,
                *disable_coord,
                *minimum_should_match,
                *boost,
                &mut |clause| self.create_weight(clause),
            )?),
            Query::MatchAll { boost } => Box::new(MatchAllWeight::new(*boost)),
            Query::ConstantScore { inner, boost } => {
                let inner = match inner {
                    ConstantScoreInner::Query(inner) => {
                        ConstantInner::Query(self.create_weight(inner)?)
                    }
                    ConstantScoreInner::MultiTermFilter(inner) => {
                        ConstantInner::Filter(Box::new(MultiTermFilter::of(inner)?))
                    }
                };
                Box::new(ConstantWeight::new(inner, *boost, text))
            }
            Query::Prefix { .. }
            | Query::Wildcard { .. }
            | Query::TermRange { .. }
            | Query::NumericRange { .. }
            | Query::Fuzzy { .. }
            | Query::Regexp { .. } => {
                return Err(misuse(&format!(
                    "Query {text} does not implement createWeight"
                )));
            }
            Query::MoreLikeThis { .. } => {
                return Err(misuse("a mlt? query reached createWeight unresolved"));
            }
            // `c.getQuery().createWeight(searcher)` of a `null` clause.
            Query::Null => {
                return Err(SearchError::NullPointer(
                    "BooleanWeight over a null clause query",
                ));
            }
        })
    }

    /// The weight of what `query` rewrites to in one step.
    fn create_rewritten_weight(&self, query: &Query) -> Result<Box<dyn Weight>, SearchError> {
        match rewrite_once(query, &mut |_| Ok(None))? {
            Some(rewritten) => self.create_weight(&rewritten),
            None => Err(misuse("a phrase rewrite that returned the phrase")),
        }
    }

    /// `createNormalizedWeight(query)` (QI §5.3): rewrite, weigh, and
    /// normalize by `queryNorm(getValueForNormalization())` (`1.0f` when
    /// that is infinite or NaN) with a top-level boost of `1.0f`.
    ///
    /// # Errors
    ///
    /// What [`Self::rewrite`] and [`Self::create_weight`] raise.
    pub(crate) fn create_normalized_weight(
        &self,
        query: &Query,
    ) -> Result<Box<dyn Weight>, SearchError> {
        let query = self.rewrite(query)?;
        let mut weight = self.create_weight(&query)?;
        let norm = normalization_norm(weight.value_for_normalization());
        weight.normalize(norm, 1.0);
        Ok(weight)
    }

    /// `search(query, collector)`: every match, through `collector`.
    ///
    /// # Errors
    ///
    /// What weighting, scoring or the collector raises.
    pub(crate) fn search_collector(
        &self,
        query: &Query,
        collector: &mut dyn Collector,
    ) -> Result<(), SearchError> {
        let weight = self.create_normalized_weight(query)?;
        self.search_weight(weight.as_ref(), &mut Plain(collector))
    }

    /// `search(query, n)` and `searchAfter(after, query, n)`: the best `n`
    /// hits by score, then document (QI §5.7.1), after `after` when given.
    ///
    /// # Errors
    ///
    /// What weighting or scoring raises; `n <= 0` or an `after` past the
    /// reader, which Lucene rejects and Oak never passes.
    pub(crate) fn search(
        &self,
        query: &Query,
        after: Option<&ScoreDoc>,
        n: i32,
    ) -> Result<TopDocs<ScoreDoc>, SearchError> {
        let weight = self.create_normalized_weight(query)?;
        let limit = self.reader.max_doc().max(1);
        if let Some(after) = after
            && after.doc >= limit
        {
            // Reachable: a page of fewer real hits than asked ends in
            // `HitQueue` sentinels (doc `Integer.MAX_VALUE`, score
            // -Infinity) when some hit scored -Infinity, and paging after
            // one throws.
            return Err(misuse(&format!(
                "IllegalArgumentException: after.doc exceeds the number of documents in the reader: after.doc={} limit={limit}",
                after.doc
            )));
        }
        let n = n.min(limit);
        let mut collector =
            TopScoreDocCollector::new(n, after.copied(), !weight.scores_out_of_order())?;
        self.search_weight(weight.as_ref(), &mut Plain(&mut collector))?;
        Ok(collector.top_docs())
    }

    /// `search(query, n, sort)` and `searchAfter(after, query, n, sort)`:
    /// the best `n` hits by `sort`, then document, unscored, each with its
    /// sort values (QI §5.7.2).
    ///
    /// # Errors
    ///
    /// What weighting raises; [`SearchError::TypeMismatch`] for a sort
    /// field whose doc values have another type (QI §5.7.3); an empty
    /// sort, `n <= 0` or an `after` of another shape.
    pub(crate) fn search_sorted(
        &self,
        query: &Query,
        after: Option<&FieldDoc>,
        n: i32,
        sort: &[SortField],
    ) -> Result<TopDocs<FieldDoc>, SearchError> {
        let weight = self.create_normalized_weight(query)?;
        let n = n.min(self.reader.max_doc().max(1));
        let mut collector =
            TopFieldCollector::new(sort, n, after.cloned(), !weight.scores_out_of_order())?;
        self.search_weight(weight.as_ref(), &mut collector)?;
        Ok(collector.top_docs())
    }

    /// `search(leaves, weight, collector)`: per leaf in order,
    /// `setNextReader`, then the scorer asked in the order the collector
    /// accepts, every document it hands out collected — in the scorer's
    /// own order, which a `BooleanScorer` does not keep ascending
    /// (QI §5.5).
    fn search_weight<'l>(
        &'l self,
        weight: &dyn Weight,
        collector: &mut dyn LeafCollector<'l>,
    ) -> Result<(), SearchError> {
        for leaf in &self.leaves {
            collector.set_leaf(leaf)?;
            let in_order = !collector.accepts_docs_out_of_order();
            let Some(mut scorer) = weight.scorer(leaf, in_order, true)? else {
                continue;
            };
            loop {
                let doc = scorer.next_doc()?;
                if doc == NO_MORE_DOCS {
                    break;
                }
                collector.collect(doc, scorer.as_mut())?;
            }
        }
        Ok(())
    }
}

/// A collector the search loop drives, which may keep what it reads from
/// the leaf until the next one (the comparators' doc values).
trait LeafCollector<'l> {
    fn set_leaf(&mut self, leaf: &'l dyn LeafReaderView) -> Result<(), SearchError>;
    fn collect(&mut self, doc: i32, scorer: &mut dyn Scorer) -> Result<(), SearchError>;
    fn accepts_docs_out_of_order(&self) -> bool;
}

/// A [`Collector`] as a [`LeafCollector`].
struct Plain<'c>(&'c mut dyn Collector);

impl<'l> LeafCollector<'l> for Plain<'_> {
    fn set_leaf(&mut self, leaf: &'l dyn LeafReaderView) -> Result<(), SearchError> {
        self.0.set_next_reader(leaf)
    }

    fn collect(&mut self, doc: i32, scorer: &mut dyn Scorer) -> Result<(), SearchError> {
        self.0.collect(doc, scorer)
    }

    fn accepts_docs_out_of_order(&self) -> bool {
        self.0.accepts_docs_out_of_order()
    }
}

impl<'l> LeafCollector<'l> for TopFieldCollector<'l> {
    fn set_leaf(&mut self, leaf: &'l dyn LeafReaderView) -> Result<(), SearchError> {
        TopFieldCollector::set_leaf(self, leaf)
    }

    /// Unscored: the scorer is not asked.
    fn collect(&mut self, doc: i32, _scorer: &mut dyn Scorer) -> Result<(), SearchError> {
        self.collect_doc(doc)
    }

    fn accepts_docs_out_of_order(&self) -> bool {
        self.out_of_order()
    }
}

/// `MultiTermQueryWrapperFilter(query)`: the documents of every term the
/// multi-term query accepts, leaf by leaf (QI §5.6.1's filter path).
struct MultiTermFilter {
    field: JavaText,
    accepted: AcceptedTerms,
}

impl MultiTermFilter {
    /// The filter over `query`, a `Prefix`, `Wildcard`, `Regexp`,
    /// `TermRange`, `NumericRange` or `Fuzzy` query.
    fn of(query: &Query) -> Result<Self, SearchError> {
        let field = match query {
            Query::Prefix { prefix: term, .. }
            | Query::Wildcard { term, .. }
            | Query::Regexp { term, .. }
            | Query::Fuzzy { term, .. } => term.field.clone(),
            Query::TermRange { field, .. } => field.clone(),
            Query::NumericRange { field, .. } => JavaText::from(field),
            _ => return Err(misuse("a multi-term filter over a query of another class")),
        };
        let accepted = AcceptedTerms::of(query)?
            .ok_or_else(|| misuse("a multi-term filter over a query of another class"))?;
        Ok(Self { field, accepted })
    }
}

impl LeafFilter for MultiTermFilter {
    /// `getDocIdSet`: the query's terms enum over the leaf
    /// ([`AcceptedTerms::visit`]), each accepted term's live documents set
    /// in a `FixedBitSet` ([`multi_term_doc_id_set`]).
    fn doc_id_set<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
    ) -> Result<Option<Box<dyn DocIdSetIterator + 'a>>, SearchError> {
        let Some(field) = self.field.as_str() else {
            return Ok(None);
        };
        let mut terms = Vec::new();
        self.accepted.visit(leaf, &mut |term, _, _| {
            terms.push(term.to_vec());
            Ok(Visit::Continue)
        })?;
        let mut accepted = terms.into_iter();
        let set = multi_term_doc_id_set(leaf, field, |enumerator: &mut dyn TermsEnum| {
            let Some(term) = accepted.next() else {
                return Ok(false);
            };
            if enumerator.seek_exact(&term)? {
                Ok(true)
            } else {
                Err(SearchError::Corrupt(
                    "an accepted term vanished from its terms dictionary".to_owned(),
                ))
            }
        })?;
        Ok(set.map(|set| Box::new(set) as Box<dyn DocIdSetIterator + 'a>))
    }
}
