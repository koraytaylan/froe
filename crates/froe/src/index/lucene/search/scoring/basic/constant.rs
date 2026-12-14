//! The constant-score queries (QI §5.5.6): `ConstantScoreQuery`'s
//! `ConstantWeight` and `ConstantScorer` over a query or a filter,
//! `MatchAllDocsQuery`'s weight and scorer, and the
//! `MultiTermQueryWrapperFilter` doc-id set the auto rewrite's filter path
//! wraps — ported from `search/ConstantScoreQuery.java`,
//! `search/MatchAllDocsQuery.java`,
//! `search/MultiTermQueryWrapperFilter.java` and
//! `util/FixedBitSet.java`.

use std::cell::Cell;

use super::{complex, plain};
use crate::index::lucene::search::api::{
    DocIdSetIterator, Explanation, LeafReaderView, NO_MORE_DOCS, PostingsFlags, Scorer,
    SearchError, TermsEnum, Weight,
};
use crate::index::lucene::search::scoring::similarity::normalization::ConstantStats;

/// `Filter.getDocIdSet(context, acceptDocs)` followed by `iterator()`: the
/// documents a filter accepts in one leaf, live ones only, or `None` for
/// Lucene's `null` set.
pub(crate) trait LeafFilter {
    /// The leaf's accepted documents.
    ///
    /// # Errors
    ///
    /// The index cannot be read.
    fn doc_id_set<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
    ) -> Result<Option<Box<dyn DocIdSetIterator + 'a>>, SearchError>;
}

/// What a [`ConstantWeight`] wraps.
pub(crate) enum ConstantInner<'w> {
    /// `new ConstantScoreQuery(query)`: the query's weight, normalized and
    /// otherwise ignored except for its documents and order.
    Query(Box<dyn Weight + 'w>),
    /// `new ConstantScoreQuery(filter)`.
    Filter(Box<dyn LeafFilter + 'w>),
}

/// `ConstantScoreQuery.ConstantWeight`.
pub(crate) struct ConstantWeight<'w> {
    inner: ConstantInner<'w>,
    /// `getValueForNormalization` sets the query weight, through `&self`.
    stats: Cell<ConstantStats>,
    /// `ConstantScoreQuery.toString()`, for `explain`.
    text: String,
}

impl<'w> ConstantWeight<'w> {
    /// The weight of a `ConstantScoreQuery` with `boost` whose `toString()`
    /// is `text`.
    pub(crate) fn new(inner: ConstantInner<'w>, boost: f32, text: String) -> Self {
        Self {
            inner,
            stats: Cell::new(ConstantStats::new(boost)),
            text,
        }
    }
}

impl Weight for ConstantWeight<'_> {
    /// The inner weight's value is asked for and ignored.
    fn value_for_normalization(&self) -> f32 {
        if let ConstantInner::Query(inner) = &self.inner {
            inner.value_for_normalization();
        }
        let mut stats = self.stats.get();
        let value = stats.value_for_normalization();
        self.stats.set(stats);
        value
    }

    /// The inner weight is normalized with the same arguments and ignored.
    fn normalize(&mut self, norm: f32, top_level_boost: f32) {
        self.stats.get_mut().normalize(norm, top_level_boost);
        if let ConstantInner::Query(inner) = &mut self.inner {
            inner.normalize(norm, top_level_boost);
        }
    }

    fn scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
        in_order: bool,
        top_scorer: bool,
    ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError> {
        let documents: Option<Box<dyn ConstantDocuments + 'a>> = match &self.inner {
            ConstantInner::Filter(filter) => filter
                .doc_id_set(leaf)?
                .map(|set| Box::new(FilterDocuments(set)) as Box<dyn ConstantDocuments + 'a>),
            ConstantInner::Query(inner) => inner
                .scorer(leaf, in_order, top_scorer)?
                .map(|scorer| Box::new(QueryDocuments(scorer)) as Box<dyn ConstantDocuments + 'a>),
        };
        Ok(documents.map(|documents| {
            Box::new(ConstantScorer {
                documents,
                score: self.stats.get().query_weight(),
            }) as Box<dyn Scorer + 'a>
        }))
    }

    /// The inner weight's answer; a filter scores in order.
    fn scores_out_of_order(&self) -> bool {
        match &self.inner {
            ConstantInner::Query(inner) => inner.scores_out_of_order(),
            ConstantInner::Filter(_) => false,
        }
    }

    /// `ConstantWeight.explain(context, doc)`.
    fn explain(&self, leaf: &dyn LeafReaderView, doc: i32) -> Result<Explanation, SearchError> {
        let exists = match self.scorer(leaf, true, false)? {
            Some(mut scorer) => scorer.advance(doc)? == doc,
            None => false,
        };
        let stats = self.stats.get();
        if exists {
            Ok(complex(
                true,
                stats.query_weight(),
                format!("{}, product of:", self.text),
                vec![
                    plain(stats.boost(), "boost".to_owned(), Vec::new()),
                    plain(stats.query_norm(), "queryNorm".to_owned(), Vec::new()),
                ],
            ))
        } else {
            Ok(complex(
                false,
                0.0,
                format!("{} doesn't match id {doc}", self.text),
                Vec::new(),
            ))
        }
    }
}

/// `ConstantScorer.docIdSetIterator`: a filter's iterator or the inner
/// query's scorer.
trait ConstantDocuments {
    fn iterator(&self) -> &dyn DocIdSetIterator;
    fn iterator_mut(&mut self) -> &mut dyn DocIdSetIterator;
}

struct FilterDocuments<'a>(Box<dyn DocIdSetIterator + 'a>);

impl ConstantDocuments for FilterDocuments<'_> {
    fn iterator(&self) -> &dyn DocIdSetIterator {
        self.0.as_ref()
    }
    fn iterator_mut(&mut self) -> &mut dyn DocIdSetIterator {
        self.0.as_mut()
    }
}

struct QueryDocuments<'a>(Box<dyn Scorer + 'a>);

impl ConstantDocuments for QueryDocuments<'_> {
    fn iterator(&self) -> &dyn DocIdSetIterator {
        self.0.as_ref()
    }
    fn iterator_mut(&mut self) -> &mut dyn DocIdSetIterator {
        self.0.as_mut()
    }
}

/// `ConstantScoreQuery.ConstantScorer`: the wrapped documents, each scored
/// the weight's `queryWeight`, frequency 1.
///
/// Lucene's `score(Collector)` hands a query-wrapping scorer's collection
/// to the inner scorer; driving it through `next_doc` does the same here,
/// as the inner scorer (a `BooleanScorer` included) hands out its
/// documents in its own collection order.
struct ConstantScorer<'a> {
    documents: Box<dyn ConstantDocuments + 'a>,
    score: f32,
}

impl DocIdSetIterator for ConstantScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.documents.iterator().doc_id()
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.documents.iterator_mut().next_doc()
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.documents.iterator_mut().advance(target)
    }

    /// The filter's (`maxDoc` for a bit set) or the inner scorer's.
    fn cost(&self) -> i64 {
        self.documents.iterator().cost()
    }
}

impl Scorer for ConstantScorer<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        Ok(self.score)
    }

    fn freq(&self) -> i32 {
        1
    }
}

/// `MatchAllDocsQuery.MatchAllDocsWeight`.
pub(crate) struct MatchAllWeight {
    stats: Cell<ConstantStats>,
}

impl MatchAllWeight {
    /// The weight of a `MatchAllDocsQuery` with `boost`.
    pub(crate) fn new(boost: f32) -> Self {
        Self {
            stats: Cell::new(ConstantStats::new(boost)),
        }
    }
}

impl Weight for MatchAllWeight {
    fn value_for_normalization(&self) -> f32 {
        let mut stats = self.stats.get();
        let value = stats.value_for_normalization();
        self.stats.set(stats);
        value
    }

    fn normalize(&mut self, norm: f32, top_level_boost: f32) {
        self.stats.get_mut().normalize(norm, top_level_boost);
    }

    fn scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
        _in_order: bool,
        _top_scorer: bool,
    ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError> {
        Ok(Some(Box::new(MatchAllScorer {
            leaf,
            doc: -1,
            max_doc: leaf.max_doc(),
            score: self.stats.get().query_weight(),
        })))
    }

    fn scores_out_of_order(&self) -> bool {
        false
    }

    /// `MatchAllDocsWeight.explain(context, doc)`: every document matches.
    #[expect(
        clippy::float_cmp,
        reason = "Lucene compares the boost with 1.0f exactly"
    )]
    fn explain(&self, _leaf: &dyn LeafReaderView, _doc: i32) -> Result<Explanation, SearchError> {
        let stats = self.stats.get();
        let mut details = Vec::new();
        if stats.boost() != 1.0 {
            details.push(plain(stats.boost(), "boost".to_owned(), Vec::new()));
        }
        details.push(plain(
            stats.query_norm(),
            "queryNorm".to_owned(),
            Vec::new(),
        ));
        Ok(complex(
            true,
            stats.query_weight(),
            "MatchAllDocsQuery, product of:".to_owned(),
            details,
        ))
    }
}

/// `MatchAllDocsQuery.MatchAllScorer`: `0..maxDoc`, skipping deleted
/// documents.
struct MatchAllScorer<'a> {
    leaf: &'a dyn LeafReaderView,
    doc: i32,
    max_doc: i32,
    score: f32,
}

impl DocIdSetIterator for MatchAllScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    /// `doc++`, past deleted documents; exactly `maxDoc` becomes
    /// `NO_MORE_DOCS` (a later document is answered as it is, as Java's).
    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.doc = self.doc.wrapping_add(1);
        while self.doc < self.max_doc && !self.leaf.is_live(self.doc) {
            self.doc += 1;
        }
        if self.doc == self.max_doc {
            self.doc = NO_MORE_DOCS;
        }
        Ok(self.doc)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.doc = target.wrapping_sub(1);
        self.next_doc()
    }

    fn cost(&self) -> i64 {
        i64::from(self.max_doc)
    }
}

impl Scorer for MatchAllScorer<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        Ok(self.score)
    }

    fn freq(&self) -> i32 {
        1
    }
}

/// Maximum number of `u64` words in a `FixedBitSetIterator` (2M words = 16 MiB = 128M documents).
const MAX_BITSET_WORDS: usize = 2 << 20;

/// `FixedBitSet.FixedBitSetIterator`: the set bits of a `numBits`-bit set,
/// ascending; its cost is `numBits`.
pub(crate) struct FixedBitSetIterator {
    words: Vec<u64>,
    num_bits: i32,
    doc: i32,
}

impl FixedBitSetIterator {
    /// An empty set of `num_bits` bits (`new FixedBitSet(numBits)`),
    /// allocating backing words lazily in [`Self::set`].
    pub(crate) const fn new(num_bits: i32) -> Self {
        Self {
            words: Vec::new(),
            num_bits,
            doc: -1,
        }
    }

    /// `set(index)`.
    ///
    /// # Errors
    ///
    /// An index outside the set: an index file naming a document past the
    /// segment or exceeding [`MAX_BITSET_WORDS`].
    pub(crate) fn set(&mut self, index: i32) -> Result<(), SearchError> {
        if !(0..self.num_bits).contains(&index) {
            return Err(SearchError::Corrupt(format!(
                "document {index} outside a segment of {} documents",
                self.num_bits
            )));
        }
        let index = index as usize;
        let word_index = index >> 6;
        if word_index >= MAX_BITSET_WORDS {
            return Err(SearchError::Corrupt(format!(
                "document {index} exceeds bitset capacity of {} documents",
                MAX_BITSET_WORDS * 64
            )));
        }
        if word_index >= self.words.len() {
            self.words.resize(word_index + 1, 0);
        }
        self.words[word_index] |= 1 << (index & 63);
        Ok(())
    }

    /// The first set bit at or after `from`, or `NO_MORE_DOCS`.
    fn next_set(&self, from: i32) -> i32 {
        let from = from as usize;
        let mut word_index = from >> 6;
        let Some(&first_word) = self.words.get(word_index) else {
            return NO_MORE_DOCS;
        };
        let word = first_word >> (from & 63);
        if word != 0 {
            return (from + word.trailing_zeros() as usize) as i32;
        }
        loop {
            word_index += 1;
            let Some(&next) = self.words.get(word_index) else {
                return NO_MORE_DOCS;
            };
            if next != 0 {
                return ((word_index << 6) + next.trailing_zeros() as usize) as i32;
            }
        }
    }
}

impl DocIdSetIterator for FixedBitSetIterator {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        if self.doc == NO_MORE_DOCS || self.doc + 1 >= self.num_bits {
            self.doc = NO_MORE_DOCS;
        } else {
            self.doc = self.next_set(self.doc + 1);
        }
        Ok(self.doc)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        let target = target.max(0);
        if self.doc == NO_MORE_DOCS || target >= self.num_bits {
            self.doc = NO_MORE_DOCS;
        } else {
            self.doc = self.next_set(target);
        }
        Ok(self.doc)
    }

    fn cost(&self) -> i64 {
        i64::from(self.num_bits)
    }
}

/// `MultiTermQueryWrapperFilter.getDocIdSet(context, acceptDocs)`: the
/// documents of every term the multi-term query accepts in this leaf, as a
/// `FixedBitSet` of `maxDoc` bits — `None` (Lucene's `null`) when the leaf
/// has no terms for `field` or the query accepts none of them.
///
/// `next_accepted` is `FilteredTermsEnum.next()` over the leaf's terms:
/// it moves the enum to the next accepted term and answers `false` at the
/// end (the multi-term rewrite supplies it).
///
/// # Errors
///
/// The index cannot be read, or `next_accepted` fails.
pub(crate) fn multi_term_doc_id_set(
    leaf: &dyn LeafReaderView,
    field: &str,
    mut next_accepted: impl FnMut(&mut dyn TermsEnum) -> Result<bool, SearchError>,
) -> Result<Option<FixedBitSetIterator>, SearchError> {
    let Some(mut terms) = leaf.terms(field)? else {
        return Ok(None);
    };
    if !next_accepted(terms.as_mut())? {
        return Ok(None);
    }
    let mut bits = FixedBitSetIterator::new(leaf.max_doc());
    loop {
        {
            let mut postings = terms.postings(PostingsFlags::Documents)?;
            loop {
                let doc = postings.next_doc()?;
                if doc == NO_MORE_DOCS {
                    break;
                }
                bits.set(doc)?;
            }
        }
        if !next_accepted(terms.as_mut())? {
            return Ok(Some(bits));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::FixedBitSetIterator;
    use crate::index::lucene::search::api::{DocIdSetIterator, NO_MORE_DOCS};

    #[test]
    fn fixed_bit_set_advance_with_negative_target_on_empty_bitset_returns_no_more_docs() {
        let mut iter = FixedBitSetIterator::new(0);
        assert_eq!(iter.advance(-1).expect("advance"), NO_MORE_DOCS);
        assert_eq!(iter.doc_id(), NO_MORE_DOCS);
    }

    #[test]
    fn fixed_bit_set_with_huge_num_bits_allocates_lazily() {
        let mut iter = FixedBitSetIterator::new(i32::MAX);
        assert_eq!(iter.words.len(), 0);
        iter.set(5).expect("set doc 5");
        assert_eq!(iter.words.len(), 1);
        assert_eq!(iter.next_doc().expect("next_doc"), 5);
        assert_eq!(iter.next_doc().expect("next_doc"), NO_MORE_DOCS);
        assert_eq!(
            iter.advance(100).expect("advance past allocated words"),
            NO_MORE_DOCS
        );

        let mut capped = FixedBitSetIterator::new(i32::MAX);
        assert!(capped.set(i32::MAX - 1).is_err());
    }
}
