//! The top-docs collectors `IndexSearcher` creates (QI §5.7):
//! `TopScoreDocCollector` (in and out of order, paging or not) over
//! `HitQueue`, and the non-scoring `TopFieldCollector`s (one or several
//! comparators, in and out of order, and `PagingFieldCollector`) over
//! `FieldValueHitQueue` — ported from `search/{TopScoreDocCollector,
//! TopFieldCollector,TopDocsCollector,HitQueue,FieldValueHitQueue}.java`
//! and `util/PriorityQueue.java` of `oak-lucene` 1.90.0's vendored Lucene,
//! checked against their bytecode in the pinned image.
//!
//! The heap is Lucene's own, operation for operation: with NaN scores
//! `HitQueue.lessThan` is no order at all, and which hits survive then
//! depends on the heap's exact shape.

use super::comparator::{LeafComparator, SortField, SortValue, compare_values};
use crate::index::lucene::search::api::{Collector, LeafReaderView, Scorer, SearchError};

/// `ScoreDoc`: a global document id and its score.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScoreDoc {
    /// `doc`: `docBase` plus the segment-local id.
    pub(crate) doc: i32,
    /// `score`; `NaN` for a sorted search, which does not score.
    pub(crate) score: f32,
}

/// `FieldDoc`: a sorted hit with its sort values (`fillFields`).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FieldDoc {
    /// `doc`: the global id.
    pub(crate) doc: i32,
    /// `score`: `NaN`, as Oak's sorted searches do not track scores.
    pub(crate) score: f32,
    /// `fields`: one value per sort field.
    pub(crate) fields: Vec<SortValue>,
}

/// `TopDocs` (and `TopFieldDocs`, whose hits are [`FieldDoc`]s).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TopDocs<T> {
    /// `totalHits`.
    pub(crate) total_hits: i32,
    /// `scoreDocs`, best first.
    pub(crate) score_docs: Vec<T>,
}

/// A collector used as Lucene forbids (an `IllegalArgumentException`
/// `IndexSearcher` never provokes for Oak's arguments).
fn misuse(what: &str) -> SearchError {
    SearchError::Corrupt(format!("collector misuse: {what}"))
}

/// `util/PriorityQueue`: a binary min-heap of at most the size it was
/// built for, ordered by the `less` each operation is given
/// (`lessThan`). `heap[0]` is Lucene's `heap[1]`.
struct PriorityQueue<T> {
    heap: Vec<T>,
}

impl<T> PriorityQueue<T> {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            heap: Vec::with_capacity(capacity),
        }
    }

    fn size(&self) -> usize {
        self.heap.len()
    }

    /// `add(element)`, then `upHeap()`.
    fn add(&mut self, element: T, less: &impl Fn(&T, &T) -> bool) {
        self.heap.push(element);
        // 1-based positions, as Lucene's.
        let mut i = self.heap.len();
        let mut j = i >> 1;
        while j > 0 && less(&self.heap[i - 1], &self.heap[j - 1]) {
            self.heap.swap(i - 1, j - 1);
            i = j;
            j >>= 1;
        }
    }

    /// `top()`.
    fn top_mut(&mut self) -> &mut T {
        &mut self.heap[0]
    }

    /// `top()`.
    fn top(&self) -> &T {
        &self.heap[0]
    }

    /// `pop()`: the least element, the last one moved to the root and
    /// sifted down.
    fn pop(&mut self, less: &impl Fn(&T, &T) -> bool) -> Option<T> {
        let last = self.heap.pop()?;
        if self.heap.is_empty() {
            return Some(last);
        }
        let result = std::mem::replace(&mut self.heap[0], last);
        self.down_heap(less);
        Some(result)
    }

    /// `updateTop()`: after the root was changed in place.
    fn update_top(&mut self, less: &impl Fn(&T, &T) -> bool) {
        self.down_heap(less);
    }

    /// `downHeap()`, 1-based as Lucene's.
    fn down_heap(&mut self, less: &impl Fn(&T, &T) -> bool) {
        let size = self.heap.len();
        let heap = &mut self.heap;
        let mut i = 1;
        let mut j = i << 1;
        let mut k = j + 1;
        if k <= size && less(&heap[k - 1], &heap[j - 1]) {
            j = k;
        }
        while j <= size && less(&heap[j - 1], &heap[i - 1]) {
            heap.swap(i - 1, j - 1);
            i = j;
            j = i << 1;
            k = j + 1;
            if k <= size && less(&heap[k - 1], &heap[j - 1]) {
                j = k;
            }
        }
    }
}

/// `HitQueue.lessThan`: the lower score, or on equal scores the higher
/// document, is the lesser.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "the queue's ordering takes its elements by reference"
)]
#[expect(
    clippy::float_cmp,
    reason = "Lucene compares the scores exactly, NaN included"
)]
fn hit_less(first: &ScoreDoc, second: &ScoreDoc) -> bool {
    if first.score == second.score {
        first.doc > second.doc
    } else {
        first.score < second.score
    }
}

/// `TopScoreDocCollector`, in the four variants `create(numHits, after,
/// docsScoredInOrder)` picks.
pub(crate) struct TopScoreDocCollector {
    /// `HitQueue(numHits, true)`, pre-filled with sentinels.
    queue: PriorityQueue<ScoreDoc>,
    in_order: bool,
    /// `searchAfter`'s `after`, for the paging variants.
    after: Option<ScoreDoc>,
    /// `after.doc - docBase`.
    after_doc: i32,
    total_hits: i32,
    collected_hits: i32,
    doc_base: i32,
}

impl TopScoreDocCollector {
    /// `TopScoreDocCollector.create(numHits, after, docsScoredInOrder)`.
    ///
    /// # Errors
    ///
    /// `numHits <= 0`, which `IndexSearcher` never passes for Oak.
    pub(crate) fn new(
        num_hits: i32,
        after: Option<ScoreDoc>,
        in_order: bool,
    ) -> Result<Self, SearchError> {
        let Ok(size) = usize::try_from(num_hits) else {
            return Err(misuse("numHits must be > 0"));
        };
        if size == 0 {
            return Err(misuse("numHits must be > 0"));
        }
        // `HitQueue.getSentinelObject`: score -Infinity, doc
        // Integer.MAX_VALUE; a pre-filled queue is already a heap.
        let mut queue = PriorityQueue::with_capacity(size);
        queue.heap.resize(
            size,
            ScoreDoc {
                doc: i32::MAX,
                score: f32::NEG_INFINITY,
            },
        );
        Ok(Self {
            queue,
            in_order,
            after,
            after_doc: 0,
            total_hits: 0,
            collected_hits: 0,
            doc_base: 0,
        })
    }

    /// `topDocs()`: `min(totalHits or collectedHits, queue size)` hits,
    /// best first.
    pub(crate) fn top_docs(mut self) -> TopDocs<ScoreDoc> {
        let counted = if self.after.is_some() {
            self.collected_hits
        } else {
            self.total_hits
        };
        let queue_size = self.queue.size() as i32;
        let size = counted.min(queue_size);
        if size <= 0 {
            // `EMPTY_TOPDOCS` without paging (no hit at all); the paging
            // variants keep `totalHits`.
            let total_hits = if self.after.is_some() {
                self.total_hits
            } else {
                0
            };
            return TopDocs {
                total_hits,
                score_docs: Vec::new(),
            };
        }
        for _ in 0..queue_size - size {
            self.queue.pop(&hit_less);
        }
        let mut score_docs = Vec::with_capacity(size as usize);
        for _ in 0..size {
            score_docs.extend(self.queue.pop(&hit_less));
        }
        score_docs.reverse();
        TopDocs {
            total_hits: self.total_hits,
            score_docs,
        }
    }

    /// Replaces the queue's least hit and restores the heap.
    fn replace_top(&mut self, doc: i32, score: f32) {
        let top = self.queue.top_mut();
        top.doc = doc;
        top.score = score;
        self.queue.update_top(&hit_less);
    }
}

impl Collector for TopScoreDocCollector {
    fn set_next_reader(&mut self, leaf: &dyn LeafReaderView) -> Result<(), SearchError> {
        self.doc_base = leaf.doc_base();
        if let Some(after) = &self.after {
            self.after_doc = after.doc.wrapping_sub(self.doc_base);
        }
        Ok(())
    }

    #[expect(
        clippy::float_cmp,
        reason = "Lucene compares the scores exactly, NaN included"
    )]
    fn collect(&mut self, doc: i32, scorer: &mut dyn Scorer) -> Result<(), SearchError> {
        let score = scorer.score()?;
        self.total_hits = self.total_hits.wrapping_add(1);
        if let Some(after) = &self.after
            && (score > after.score || (score == after.score && doc <= self.after_doc))
        {
            // Collected on an earlier page.
            return Ok(());
        }
        let top = *self.queue.top();
        let doc = doc.wrapping_add(self.doc_base);
        if self.in_order {
            // Documents come in order, so an equal score loses to the
            // lower document already queued.
            if score <= top.score {
                return Ok(());
            }
        } else if score < top.score || (score == top.score && doc > top.doc) {
            return Ok(());
        }
        self.collected_hits = self.collected_hits.wrapping_add(1);
        self.replace_top(doc, score);
        Ok(())
    }

    fn accepts_docs_out_of_order(&self) -> bool {
        !self.in_order
    }
}

/// `FieldValueHitQueue.Entry`: a queued hit with its sort values (the
/// comparators' slot).
struct Entry {
    doc: i32,
    score: f32,
    values: Vec<SortValue>,
}

/// The non-scoring `TopFieldCollector`s Oak's sorted searches use
/// (`fillFields = true`, `trackDocScores = trackMaxScore = false`):
/// `OneComparatorNonScoringCollector`, `MultiComparatorNonScoringCollector`
/// and their out-of-order forms, and `PagingFieldCollector` when `after`
/// is given.
pub(crate) struct TopFieldCollector<'a> {
    sort: Vec<SortField>,
    /// `reverseMul`.
    reverse: Vec<i32>,
    queue: PriorityQueue<Entry>,
    num_hits: usize,
    queue_full: bool,
    in_order: bool,
    /// `after`, with `afterDoc = after.doc - docBase`.
    after: Option<FieldDoc>,
    after_doc: i32,
    total_hits: i32,
    collected_hits: i32,
    doc_base: i32,
    /// The comparators after `setNextReader`.
    comparators: Vec<LeafComparator<'a>>,
}

impl TopFieldCollector<'_> {
    /// `TopFieldCollector.create(sort, numHits, after, true, false, false,
    /// docsScoredInOrder)`.
    ///
    /// # Errors
    ///
    /// An empty sort, `numHits <= 0`, or an `after` whose fields do not
    /// match the sort: what `IndexSearcher` never passes for Oak.
    pub(crate) fn new(
        sort: &[SortField],
        num_hits: i32,
        after: Option<FieldDoc>,
        in_order: bool,
    ) -> Result<Self, SearchError> {
        if sort.is_empty() {
            return Err(misuse("Sort must contain at least one field"));
        }
        let num_hits = usize::try_from(num_hits)
            .ok()
            .filter(|&hits| hits > 0)
            .ok_or_else(|| misuse("numHits must be > 0"))?;
        if let Some(after) = &after
            && after.fields.len() != sort.len()
        {
            return Err(misuse("after.fields has the wrong length"));
        }
        Ok(Self {
            reverse: sort
                .iter()
                .map(|field| if field.reverse { -1 } else { 1 })
                .collect(),
            sort: sort.to_vec(),
            queue: PriorityQueue::with_capacity(num_hits),
            num_hits,
            queue_full: false,
            in_order,
            after,
            after_doc: 0,
            total_hits: 0,
            collected_hits: 0,
            doc_base: 0,
            comparators: Vec::new(),
        })
    }

    /// `topDocs()`: `min(totalHits, queue size)` hits, best first, each
    /// with its sort values.
    pub(crate) fn top_docs(mut self) -> TopDocs<FieldDoc> {
        let reverse = std::mem::take(&mut self.reverse);
        let less = |first: &Entry, second: &Entry| entry_less(&reverse, first, second);
        let queue_size = self.queue.size() as i32;
        let size = self.total_hits.min(queue_size);
        let mut score_docs = Vec::new();
        if size > 0 {
            for _ in 0..queue_size - size {
                self.queue.pop(&less);
            }
            for _ in 0..size {
                if let Some(entry) = self.queue.pop(&less) {
                    score_docs.push(FieldDoc {
                        doc: entry.doc,
                        score: entry.score,
                        fields: entry.values,
                    });
                }
            }
            score_docs.reverse();
        }
        TopDocs {
            total_hits: self.total_hits,
            score_docs,
        }
    }

    /// The segment-local `doc`'s values, every sort field's.
    fn values(&self, doc: i32) -> Result<Vec<SortValue>, SearchError> {
        self.comparators
            .iter()
            .map(|comparator| comparator.value(doc))
            .collect()
    }

    /// `reverseMul[i] * comparators[i].compareBottom(doc)` in turn: whether
    /// `doc` beats the queue's least hit. On equal values the last field
    /// decides by document: an in-order collector keeps the queued hit; an
    /// out-of-order or paging one keeps the lower document.
    fn beats_bottom(&self, doc: i32) -> Result<bool, SearchError> {
        let bottom = self.queue.top();
        let last = self.comparators.len() - 1;
        for (i, comparator) in self.comparators.iter().enumerate() {
            let c = self.reverse[i] * ordering(&bottom.values[i], &comparator.value(doc)?);
            if c < 0 {
                return Ok(false);
            }
            if c > 0 {
                return Ok(true);
            }
            if i == last {
                let in_order = self.in_order && self.after.is_none();
                return Ok(!in_order && doc.wrapping_add(self.doc_base) <= bottom.doc);
            }
        }
        Ok(true)
    }

    /// `PagingFieldCollector`'s test against `after`: whether `doc` sorts
    /// at or before it (`compareTop`, then the document).
    fn collected_before(&self, after: &FieldDoc, doc: i32) -> Result<bool, SearchError> {
        for (i, comparator) in self.comparators.iter().enumerate() {
            let c = self.reverse[i] * ordering(&after.fields[i], &comparator.value(doc)?);
            if c > 0 {
                return Ok(true);
            }
            if c < 0 {
                return Ok(false);
            }
        }
        Ok(doc <= self.after_doc)
    }
}

/// The sign of `compare(first, second)` as Java's `int`.
fn ordering(first: &SortValue, second: &SortValue) -> i32 {
    compare_values(first, second) as i32
}

/// `FieldValueHitQueue.lessThan`: the first field that differs decides,
/// reversed where the sort is; on equal values the higher document is the
/// lesser.
fn entry_less(reverse: &[i32], first: &Entry, second: &Entry) -> bool {
    for (i, mul) in reverse.iter().enumerate() {
        let c = mul * ordering(&first.values[i], &second.values[i]);
        if c != 0 {
            return c > 0;
        }
    }
    first.doc > second.doc
}

impl<'a> TopFieldCollector<'a> {
    /// `setNextReader` against a leaf the comparators may borrow: each
    /// comparator's `setNextReader`, in sort order.
    ///
    /// # Errors
    ///
    /// The first comparator's [`SearchError::TypeMismatch`].
    pub(crate) fn set_leaf(&mut self, leaf: &'a dyn LeafReaderView) -> Result<(), SearchError> {
        self.doc_base = leaf.doc_base();
        if let Some(after) = &self.after {
            self.after_doc = after.doc.wrapping_sub(self.doc_base);
        }
        self.comparators.clear();
        for field in &self.sort {
            self.comparators.push(LeafComparator::new(leaf, field)?);
        }
        Ok(())
    }

    /// `collect(doc)`.
    ///
    /// # Errors
    ///
    /// A doc-values read failure.
    pub(crate) fn collect_doc(&mut self, doc: i32) -> Result<(), SearchError> {
        self.total_hits = self.total_hits.wrapping_add(1);
        if self.queue_full && !self.beats_bottom(doc)? {
            return Ok(());
        }
        if let Some(after) = &self.after {
            if self.collected_before(after, doc)? {
                return Ok(());
            }
            self.collected_hits = self.collected_hits.wrapping_add(1);
        }
        let values = self.values(doc)?;
        let doc = doc.wrapping_add(self.doc_base);
        let reverse = &self.reverse;
        let less = |first: &Entry, second: &Entry| entry_less(reverse, first, second);
        if self.queue_full {
            let bottom = self.queue.top_mut();
            bottom.values = values;
            bottom.doc = doc;
            self.queue.update_top(&less);
        } else {
            self.queue.add(
                Entry {
                    doc,
                    score: f32::NAN,
                    values,
                },
                &less,
            );
            self.queue_full = self.queue.size() == self.num_hits;
        }
        Ok(())
    }

    /// `acceptsDocsOutOfOrder()`: `PagingFieldCollector` always does.
    pub(crate) fn out_of_order(&self) -> bool {
        !self.in_order || self.after.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heap_of(scores: &[(i32, f32)]) -> Vec<ScoreDoc> {
        let mut queue = PriorityQueue::with_capacity(scores.len());
        for &(doc, score) in scores {
            queue.add(ScoreDoc { doc, score }, &hit_less);
        }
        let mut popped = Vec::new();
        while let Some(hit) = queue.pop(&hit_less) {
            popped.push(hit);
        }
        popped
    }

    #[test]
    fn the_hit_queue_pops_the_least_first() {
        let popped = heap_of(&[(3, 1.0), (1, 2.0), (2, 1.0), (0, 0.5)]);
        let order: Vec<i32> = popped.iter().map(|hit| hit.doc).collect();
        assert_eq!(order, [0, 3, 2, 1]);
    }

    #[test]
    fn an_in_order_collector_keeps_the_lower_document_on_ties() {
        struct Fixed(f32);
        impl crate::index::lucene::search::api::DocIdSetIterator for Fixed {
            fn doc_id(&self) -> i32 {
                0
            }
            fn next_doc(&mut self) -> Result<i32, SearchError> {
                Ok(0)
            }
            fn advance(&mut self, _target: i32) -> Result<i32, SearchError> {
                Ok(0)
            }
            fn cost(&self) -> i64 {
                0
            }
        }
        impl Scorer for Fixed {
            fn score(&mut self) -> Result<f32, SearchError> {
                Ok(self.0)
            }
            fn freq(&self) -> i32 {
                1
            }
        }
        let mut collector = TopScoreDocCollector::new(2, None, true).expect("a collector");
        for (doc, score) in [(0, 1.0), (1, 2.0), (2, 2.0), (3, 1.5)] {
            collector
                .collect(doc, &mut Fixed(score))
                .expect("collected");
        }
        let top = collector.top_docs();
        assert_eq!(top.total_hits, 4);
        let docs: Vec<i32> = top.score_docs.iter().map(|hit| hit.doc).collect();
        assert_eq!(docs, [1, 2]);
    }
}
