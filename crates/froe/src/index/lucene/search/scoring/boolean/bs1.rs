//! `BooleanScorer` ("BS1"), the out-of-order top-level scorer of a
//! `BooleanQuery` with no `MUST` clause, ported from
//! `search/BooleanScorer.java` of `oak-lucene` 1.90.0's vendored Lucene
//! (QI §5.5.4).
//!
//! # Driving it
//!
//! Java's `BooleanScorer` only implements `score(Collector)`: it scores
//! windows of 2048 documents into a bucket table, then hands each bucket
//! that passes the constraints to the collector through a `BucketScorer`
//! holding that bucket's document, `(float)` score and match count. Its
//! `nextDoc` and `advance` throw.
//!
//! The frozen [`Scorer`] has no `score(Collector)`, so this port is that
//! loop turned inside out: [`next_doc`](DocIdSetIterator::next_doc) returns
//! the next document the collector would receive, in the same (not
//! ascending) order, and [`score`](Scorer::score), [`freq`](Scorer::freq)
//! and [`doc_id`](DocIdSetIterator::doc_id) answer what the `BucketScorer`
//! would. `IndexSearcher`'s `setScorer`-then-`collect` loop over
//! `next_doc` therefore sees exactly what Java's collector sees. A window
//! is scored when the previous one has been handed out, which only defers
//! work: the sub-scorers are read in Java's order. `advance` is the one
//! misuse, as in Java. `score(collector, max, firstDocID)`'s `max` is
//! always `Integer.MAX_VALUE` there (the scorer never nests), so its
//! `doc >= max` branch is not ported.

use super::{BoxedScorer, misuse};
use crate::index::lucene::search::api::{DocIdSetIterator, NO_MORE_DOCS, Scorer, SearchError};

/// `BucketTable.SIZE`.
const SIZE: i32 = 1 << 11;
/// `BucketTable.MASK`.
const MASK: i32 = SIZE - 1;
/// `PROHIBITED_MASK`: set in a bucket any prohibited clause matched.
const PROHIBITED_MASK: i32 = 1;

/// `BooleanScorer.Bucket`.
#[derive(Clone, Copy)]
struct Bucket {
    doc: i32,
    score: f64,
    bits: i32,
    coord: i32,
    /// The next valid bucket, by table index.
    next: Option<usize>,
}

/// `BooleanScorer.SubScorer`: a sub-scorer and its collector's mask.
struct SubScorer<'a> {
    scorer: BoxedScorer<'a>,
    mask: i32,
}

/// `BooleanScorer`.
pub(crate) struct BooleanScorer<'a> {
    /// The sub-scorer list in Java's list order: prohibited in reverse
    /// clause order, then optional in reverse clause order.
    subs: Vec<SubScorer<'a>>,
    buckets: Vec<Bucket>,
    /// `bucketTable.first`.
    first: Option<usize>,
    coord_factors: Vec<f32>,
    min_nr_should_match: i32,
    end: i32,
    /// `current`: the next bucket of the window being handed out.
    current: Option<usize>,
    /// Whether the sub-scorers have no window left.
    exhausted: bool,
    /// The `BucketScorer`'s state.
    doc: i32,
    score: f64,
    freq: i32,
}

impl<'a> BooleanScorer<'a> {
    /// `new BooleanScorer(weight, disableCoord, minNrShouldMatch,
    /// optionalScorers, prohibitedScorers, maxCoord)`; `coord` is
    /// `BooleanWeight.coord`, already resolved against `disableCoord`.
    pub(crate) fn new(
        min_nr_should_match: i32,
        optional: Vec<BoxedScorer<'a>>,
        prohibited: Vec<BoxedScorer<'a>>,
        coord: impl Fn(i32) -> f32,
    ) -> Result<Self, SearchError> {
        let coord_factors = (0..=optional.len() as i32).map(coord).collect();
        let mut subs = Vec::new();
        for (scorers, mask) in [(optional, 0), (prohibited, PROHIBITED_MASK)] {
            for mut scorer in scorers {
                if scorer.next_doc()? != NO_MORE_DOCS {
                    subs.push(SubScorer { scorer, mask });
                }
            }
        }
        // Each SubScorer was pushed at the head of the list.
        subs.reverse();
        let empty = Bucket {
            doc: -1,
            score: 0.0,
            bits: 0,
            coord: 0,
            next: None,
        };
        Ok(Self {
            subs,
            buckets: vec![empty; SIZE as usize],
            first: None,
            coord_factors,
            min_nr_should_match,
            end: 0,
            current: None,
            exhausted: false,
            doc: -1,
            score: 0.0,
            freq: 0,
        })
    }

    /// `BooleanScorerCollector.collect(doc)` with the sub-scorer's score.
    fn collect_into(&mut self, doc: i32, mask: i32, score: f32) {
        let i = (doc & MASK) as usize;
        let bucket = &mut self.buckets[i];
        if bucket.doc == doc {
            bucket.score += f64::from(score);
            if bucket.bits & mask == 0 {
                bucket.coord += 1;
            }
            bucket.bits |= mask;
        } else {
            bucket.doc = doc;
            bucket.score = f64::from(score);
            bucket.bits = mask;
            bucket.coord = 1;
            bucket.next = self.first;
            self.first = Some(i);
        }
    }

    /// The refill step of `score(collector, max, firstDocID)`: every
    /// sub-scorer, in list order, scores its documents below the new
    /// `end` (`Scorer.score(collector, end, docID())`).
    fn refill(&mut self) -> Result<(), SearchError> {
        if self.end == NO_MORE_DOCS {
            self.current = None;
            self.exhausted = true;
            return Ok(());
        }
        self.first = None;
        let mut more = false;
        self.end = self.end.saturating_add(SIZE);
        for at in 0..self.subs.len() {
            let mut doc = self.subs[at].scorer.doc_id();
            if doc == NO_MORE_DOCS {
                continue;
            }
            while doc < self.end {
                let mask = self.subs[at].mask;
                let score = self.subs[at].scorer.score()?;
                self.collect_into(doc, mask, score);
                doc = self.subs[at].scorer.next_doc()?;
            }
            more |= doc != NO_MORE_DOCS;
        }
        self.current = self.first;
        if self.end == NO_MORE_DOCS || (self.current.is_none() && !more) {
            self.exhausted = true;
        }
        Ok(())
    }
}

impl DocIdSetIterator for BooleanScorer<'_> {
    /// The `BucketScorer`'s document: `-1` before the first, then the
    /// document last handed out, then `NO_MORE_DOCS`.
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        loop {
            while let Some(at) = self.current {
                let bucket = self.buckets[at];
                self.current = bucket.next;
                if bucket.bits & PROHIBITED_MASK == 0 && bucket.coord >= self.min_nr_should_match {
                    let coord_factor = usize::try_from(bucket.coord)
                        .ok()
                        .and_then(|index| self.coord_factors.get(index).copied())
                        .ok_or_else(|| {
                            SearchError::Corrupt(format!(
                                "BooleanScorer coord {} out of bounds for {} factors",
                                bucket.coord,
                                self.coord_factors.len()
                            ))
                        })?;
                    self.score = bucket.score * f64::from(coord_factor);
                    self.doc = bucket.doc;
                    self.freq = bucket.coord;
                    return Ok(self.doc);
                }
            }
            if self.exhausted {
                self.doc = NO_MORE_DOCS;
                return Ok(self.doc);
            }
            self.refill()?;
        }
    }

    fn advance(&mut self, _target: i32) -> Result<i32, SearchError> {
        Err(misuse("BooleanScorer.advance"))
    }

    /// `Integer.MAX_VALUE`.
    fn cost(&self) -> i64 {
        i64::from(i32::MAX)
    }
}

impl Scorer for BooleanScorer<'_> {
    /// `BucketScorer.score()`: `(float)score`.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's `(float)` narrowing, round to nearest"
    )]
    fn score(&mut self) -> Result<f32, SearchError> {
        Ok(self.score as f32)
    }

    /// `BucketScorer.freq()`: the bucket's match count.
    fn freq(&self) -> i32 {
        self.freq
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct MockScorer {
        docs: Vec<(i32, f32)>,
        index: usize,
        doc: i32,
        score: f32,
    }

    impl MockScorer {
        fn boxed(docs: Vec<(i32, f32)>) -> BoxedScorer<'static> {
            Box::new(Self {
                docs,
                index: 0,
                doc: -1,
                score: 0.0,
            })
        }
    }

    impl DocIdSetIterator for MockScorer {
        fn doc_id(&self) -> i32 {
            self.doc
        }

        fn next_doc(&mut self) -> Result<i32, SearchError> {
            if let Some(&(doc, score)) = self.docs.get(self.index) {
                self.index += 1;
                self.doc = doc;
                self.score = score;
            } else {
                self.doc = NO_MORE_DOCS;
            }
            Ok(self.doc)
        }

        fn advance(&mut self, _target: i32) -> Result<i32, SearchError> {
            Ok(NO_MORE_DOCS)
        }

        fn cost(&self) -> i64 {
            self.docs.len() as i64
        }
    }

    impl Scorer for MockScorer {
        fn score(&mut self) -> Result<f32, SearchError> {
            Ok(self.score)
        }

        fn freq(&self) -> i32 {
            1
        }
    }

    #[test]
    fn duplicate_doc_from_subscorer_returns_corrupt_instead_of_oob_panic() {
        let mut scorer = BooleanScorer::new(
            1,
            vec![MockScorer::boxed(vec![(5, 1.0), (5, 2.0)])],
            vec![],
            |_| 1.0,
        )
        .expect("new");
        let err = scorer.next_doc().expect_err("duplicate doc must fail");
        assert!(matches!(err, SearchError::Corrupt(_)));
    }

    #[test]
    fn high_doc_near_i32_max_terminates_without_overflow_or_loop() {
        let high_doc = i32::MAX - 1;
        let mut scorer = BooleanScorer::new(
            1,
            vec![MockScorer::boxed(vec![(high_doc, 1.5)])],
            vec![],
            |_| 1.0,
        )
        .expect("new");
        assert_eq!(scorer.next_doc().expect("first doc"), high_doc);
        assert_eq!(scorer.next_doc().expect("exhausted"), NO_MORE_DOCS);
        assert_eq!(scorer.next_doc().expect("stays exhausted"), NO_MORE_DOCS);
    }

    #[test]
    fn duplicate_prohibited_mask_does_not_inflate_coord() {
        let mut scorer = BooleanScorer::new(
            1,
            vec![MockScorer::boxed(vec![(3, 1.0)])],
            vec![
                MockScorer::boxed(vec![(3, 0.0)]),
                MockScorer::boxed(vec![(3, 0.0)]),
            ],
            |_| 1.0,
        )
        .expect("new");
        assert_eq!(
            scorer.next_doc().expect("prohibited doc skipped"),
            NO_MORE_DOCS
        );
    }
}
