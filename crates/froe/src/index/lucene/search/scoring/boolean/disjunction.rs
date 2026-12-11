//! The two disjunction scorers of Lucene 4.7.2: `DisjunctionSumScorer` (on
//! `DisjunctionScorer`'s heap) and `MinShouldMatchSumScorer`, ported from
//! `search/DisjunctionScorer.java`, `search/DisjunctionSumScorer.java` and
//! `search/MinShouldMatchSumScorer.java` of `oak-lucene` 1.90.0's vendored
//! Lucene (QI §5.5.5).
//!
//! Both sum their sub-scores into a `double` in the heap's pre-order over
//! the sub-heap on the current document, so the heaps are ported verbatim,
//! tie behaviour included: a child replaces its parent only when strictly
//! smaller, the left child unless the right one is strictly smaller still.
//!
//! `BooleanScorer2` builds *counting* variants whose `score()` adds their
//! match count to its coordinator and leaves out the coord factor; a
//! [`MatchCounter`] in place of the coord table selects that.

use std::cell::Cell;
use std::rc::Rc;

use super::{BoxedScorer, MatchCounter};
use crate::index::lucene::search::api::{DocIdSetIterator, NO_MORE_DOCS, Scorer, SearchError};

/// How a disjunction turns its `double` sum into its score.
enum Scoring {
    /// The top-level `DisjunctionSumScorer`: `(float)score * coord[n]`.
    Coord(Vec<f32>),
    /// `BooleanScorer2`'s counting subclass: adds the match count to the
    /// coordinator, then `(float)score`.
    Counting(MatchCounter),
}

/// `DisjunctionScorer.heapAdjust(root)` over `heap[..len]`.
fn heap_adjust(heap: &mut [BoxedScorer<'_>], len: usize, root: usize) {
    let doc = heap[root].doc_id();
    let mut i = root;
    while i < len >> 1 {
        let lchild = (i << 1) + 1;
        let ldoc = heap[lchild].doc_id();
        let rchild = (i << 1) + 2;
        let rdoc = if rchild < len {
            heap[rchild].doc_id()
        } else {
            i32::MAX
        };
        if ldoc < doc {
            if rdoc < ldoc {
                heap.swap(i, rchild);
                i = rchild;
            } else {
                heap.swap(i, lchild);
                i = lchild;
            }
        } else if rdoc < doc {
            heap.swap(i, rchild);
            i = rchild;
        } else {
            return;
        }
    }
}

/// `DisjunctionSumScorer`: the union of at least two sub-scorers, summed.
pub(crate) struct DisjunctionSumScorer<'a> {
    /// `subScorers[0..numScorers]`, a min-heap on `docID()`.
    heap: Vec<BoxedScorer<'a>>,
    doc: i32,
    nr_matchers: i32,
    score: f64,
    scoring: Scoring,
}

impl<'a> DisjunctionSumScorer<'a> {
    /// `new DisjunctionSumScorer(weight, subScorers, coord)`, `coord` of
    /// length `subScorers.length + 1`.
    pub(crate) fn new(sub_scorers: Vec<BoxedScorer<'a>>, coord: Vec<f32>) -> Self {
        Self::build(sub_scorers, Scoring::Coord(coord))
    }

    /// `BooleanScorer2.countingDisjunctionSumScorer`'s anonymous subclass.
    pub(crate) fn counting(sub_scorers: Vec<BoxedScorer<'a>>, counter: MatchCounter) -> Self {
        Self::build(sub_scorers, Scoring::Counting(counter))
    }

    fn build(sub_scorers: Vec<BoxedScorer<'a>>, scoring: Scoring) -> Self {
        // Lucene's IllegalArgumentException; `BooleanWeight` never passes
        // fewer than two.
        debug_assert!(sub_scorers.len() > 1, "at least two sub-scorers");
        let mut scorer = Self {
            heap: sub_scorers,
            doc: -1,
            nr_matchers: -1,
            score: f64::from(f32::NAN),
            scoring,
        };
        let len = scorer.heap.len();
        for i in (0..len >> 1).rev() {
            heap_adjust(&mut scorer.heap, len, i);
        }
        scorer
    }

    /// `heapRemoveRoot()`: the last element replaces the root.
    fn heap_remove_root(&mut self) {
        self.heap.swap_remove(0);
        if !self.heap.is_empty() {
            let len = self.heap.len();
            heap_adjust(&mut self.heap, len, 0);
        }
    }

    /// `afterNext()`.
    fn after_next(&mut self) -> Result<(), SearchError> {
        self.doc = self.heap[0].doc_id();
        if self.doc != NO_MORE_DOCS {
            self.score = f64::from(self.heap[0].score()?);
            self.nr_matchers = 1;
            self.count_matches(1)?;
            self.count_matches(2)?;
        }
        Ok(())
    }

    /// `countMatches(root)`: the pre-order walk of the sub-heap on `doc`.
    fn count_matches(&mut self, root: usize) -> Result<(), SearchError> {
        if root < self.heap.len() && self.heap[root].doc_id() == self.doc {
            self.nr_matchers += 1;
            self.score += f64::from(self.heap[root].score()?);
            self.count_matches((root << 1) + 1)?;
            self.count_matches((root << 1) + 2)?;
        }
        Ok(())
    }
}

impl DocIdSetIterator for DisjunctionSumScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        loop {
            if self.heap[0].next_doc()? == NO_MORE_DOCS {
                self.heap_remove_root();
                if self.heap.is_empty() {
                    self.doc = NO_MORE_DOCS;
                    return Ok(self.doc);
                }
            } else {
                let len = self.heap.len();
                heap_adjust(&mut self.heap, len, 0);
            }
            if self.heap[0].doc_id() != self.doc {
                self.after_next()?;
                return Ok(self.doc);
            }
        }
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        loop {
            if self.heap[0].advance(target)? == NO_MORE_DOCS {
                self.heap_remove_root();
                if self.heap.is_empty() {
                    self.doc = NO_MORE_DOCS;
                    return Ok(self.doc);
                }
            } else {
                let len = self.heap.len();
                heap_adjust(&mut self.heap, len, 0);
            }
            if self.heap[0].doc_id() >= target {
                self.after_next()?;
                return Ok(self.doc);
            }
        }
    }

    /// The sum of the live sub-scorers' costs, as a wrapping `long` sum.
    fn cost(&self) -> i64 {
        self.heap
            .iter()
            .fold(0_i64, |sum, scorer| sum.wrapping_add(scorer.cost()))
    }
}

impl Scorer for DisjunctionSumScorer<'_> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's `(float)` narrowing of the double sum, round to nearest"
    )]
    fn score(&mut self) -> Result<f32, SearchError> {
        Ok(match &self.scoring {
            Scoring::Coord(coord) => self.score as f32 * coord[self.nr_matchers as usize],
            Scoring::Counting(counter) => {
                counter.set(counter.get() + self.nr_matchers);
                self.score as f32
            }
        })
    }

    fn freq(&self) -> i32 {
        self.nr_matchers
    }
}

/// `MinShouldMatchSumScorer`: the documents at least `mm` of at least two
/// sub-scorers match, summed.
///
/// Java compares scorers by identity (`minheapRemove`); here every array
/// holds indices into `scorers`, which never moves.
pub(crate) struct MinShouldMatchSumScorer<'a> {
    scorers: Vec<BoxedScorer<'a>>,
    /// `numScorers`: the sub-scorers not yet exhausted.
    num_scorers: usize,
    mm: usize,
    /// `sortedSubScorers`, by decreasing cost.
    sorted: Vec<usize>,
    sorted_idx: usize,
    /// `subScorers`; its first `nr_in_heap` entries are the heap.
    heap: Vec<usize>,
    nr_in_heap: usize,
    /// `mmStack`, `mm - 1` entries, always full.
    mm_stack: Vec<usize>,
    doc: i32,
    nr_matchers: i32,
    score: f64,
    counter: Option<MatchCounter>,
}

impl<'a> MinShouldMatchSumScorer<'a> {
    /// `new MinShouldMatchSumScorer(weight, subScorers, minimumNrMatchers)`;
    /// `counter` selects `BooleanScorer2`'s counting subclass.
    ///
    /// `BooleanWeight` only builds one with `2 <= subScorers.size()` and
    /// `1 <= minimumNrMatchers < subScorers.size()`, Java's preconditions.
    pub(crate) fn new(
        sub_scorers: Vec<BoxedScorer<'a>>,
        minimum_nr_matchers: i32,
        counter: Option<MatchCounter>,
    ) -> Self {
        debug_assert!(sub_scorers.len() > 1 && minimum_nr_matchers > 0);
        let num_scorers = sub_scorers.len();
        let mm = minimum_nr_matchers as usize;
        let mut sorted: Vec<usize> = (0..num_scorers).collect();
        // ArrayUtil.timSort: stable, by Long.signum(o2.cost() - o1.cost()).
        sorted.sort_by(|&o1, &o2| {
            sub_scorers[o2]
                .cost()
                .wrapping_sub(sub_scorers[o1].cost())
                .signum()
                .cmp(&0)
        });
        let mm_stack = sorted[..mm - 1].to_vec();
        let nr_in_heap = num_scorers - (mm - 1);
        let heap = sorted[mm - 1..].to_vec();
        let mut scorer = Self {
            scorers: sub_scorers,
            num_scorers,
            mm,
            sorted,
            sorted_idx: mm - 1,
            heap,
            nr_in_heap,
            mm_stack,
            doc: -1,
            nr_matchers: -1,
            score: f64::from(f32::NAN),
            counter,
        };
        for i in (0..scorer.nr_in_heap >> 1).rev() {
            scorer.sift_down(i);
        }
        scorer
    }

    fn heap_doc(&self, i: usize) -> i32 {
        self.scorers[self.heap[i]].doc_id()
    }

    /// `minheapSiftDown(root)`.
    fn sift_down(&mut self, root: usize) {
        let doc = self.heap_doc(root);
        let mut i = root;
        while i < self.nr_in_heap >> 1 {
            let lchild = (i << 1) + 1;
            let ldoc = self.heap_doc(lchild);
            let rchild = (i << 1) + 2;
            let rdoc = if rchild < self.nr_in_heap {
                self.heap_doc(rchild)
            } else {
                i32::MAX
            };
            if ldoc < doc {
                if rdoc < ldoc {
                    self.heap.swap(i, rchild);
                    i = rchild;
                } else {
                    self.heap.swap(i, lchild);
                    i = lchild;
                }
            } else if rdoc < doc {
                self.heap.swap(i, rchild);
                i = rchild;
            } else {
                return;
            }
        }
    }

    /// `minheapSiftUp(i)`.
    fn sift_up(&mut self, mut i: usize) {
        let scorer = self.heap[i];
        let doc = self.scorers[scorer].doc_id();
        while i > 0 {
            let parent = (i - 1) >> 1;
            if self.heap_doc(parent) > doc {
                self.heap[i] = self.heap[parent];
                i = parent;
            } else {
                break;
            }
        }
        self.heap[i] = scorer;
    }

    /// `minheapRemoveRoot()`.
    fn remove_root(&mut self) {
        if self.nr_in_heap == 1 {
            self.nr_in_heap = 0;
        } else {
            self.nr_in_heap -= 1;
            self.heap[0] = self.heap[self.nr_in_heap];
            self.sift_down(0);
        }
    }

    /// `minheapRemove(scorer)`: whether it was still in the heap.
    fn remove(&mut self, scorer: usize) -> bool {
        for i in 0..self.nr_in_heap {
            if self.heap[i] == scorer {
                self.nr_in_heap -= 1;
                self.heap[i] = self.heap[self.nr_in_heap];
                self.sift_up(i);
                self.sift_down(i);
                return true;
            }
        }
        false
    }

    /// `evaluateSmallestDocInHeap()`.
    fn evaluate_smallest_doc_in_heap(&mut self) -> Result<(), SearchError> {
        self.doc = self.heap_doc(0);
        if self.doc == NO_MORE_DOCS {
            self.nr_matchers = i32::MAX;
            return Ok(());
        }
        self.score = f64::from(self.scorers[self.heap[0]].score()?);
        self.nr_matchers = 1;
        self.count_matches(1)?;
        self.count_matches(2)?;
        let mm = self.mm as i32;
        for i in (0..self.mm - 1).rev() {
            let at = self.mm_stack[i];
            let on_or_after = self.scorers[at].doc_id() >= self.doc
                || self.scorers[at].advance(self.doc)? != NO_MORE_DOCS;
            if on_or_after {
                if self.scorers[at].doc_id() == self.doc {
                    self.nr_matchers += 1;
                    self.score += f64::from(self.scorers[at].score()?);
                } else if self.nr_matchers + (i as i32) < mm {
                    return Ok(());
                }
            } else {
                self.num_scorers -= 1;
                if self.num_scorers < self.mm {
                    self.doc = NO_MORE_DOCS;
                    self.nr_matchers = i32::MAX;
                    return Ok(());
                }
                self.mm_stack.copy_within(i + 1..self.mm - 1, i);
                loop {
                    let next = self.sorted[self.sorted_idx];
                    self.sorted_idx += 1;
                    if self.remove(next) {
                        break;
                    }
                }
                self.mm_stack[self.mm - 2] = self.sorted[self.sorted_idx - 1];
                if self.nr_matchers + (i as i32) < mm {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// `countMatches(root)`.
    fn count_matches(&mut self, root: usize) -> Result<(), SearchError> {
        if root < self.nr_in_heap && self.heap_doc(root) == self.doc {
            self.nr_matchers += 1;
            self.score += f64::from(self.scorers[self.heap[root]].score()?);
            self.count_matches((root << 1) + 1)?;
            self.count_matches((root << 1) + 2)?;
        }
        Ok(())
    }
}

impl DocIdSetIterator for MinShouldMatchSumScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        loop {
            while self.heap_doc(0) == self.doc {
                if self.scorers[self.heap[0]].next_doc()? == NO_MORE_DOCS {
                    self.remove_root();
                    self.num_scorers -= 1;
                    if self.num_scorers < self.mm {
                        self.doc = NO_MORE_DOCS;
                        return Ok(self.doc);
                    }
                } else {
                    self.sift_down(0);
                }
            }
            self.evaluate_smallest_doc_in_heap()?;
            if self.nr_matchers >= self.mm as i32 {
                return Ok(self.doc);
            }
        }
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        if self.num_scorers < self.mm {
            self.doc = NO_MORE_DOCS;
            return Ok(self.doc);
        }
        while self.heap_doc(0) < target {
            if self.scorers[self.heap[0]].advance(target)? == NO_MORE_DOCS {
                self.remove_root();
                self.num_scorers -= 1;
                if self.num_scorers < self.mm {
                    self.doc = NO_MORE_DOCS;
                    return Ok(self.doc);
                }
            } else {
                self.sift_down(0);
            }
        }
        self.evaluate_smallest_doc_in_heap()?;
        if self.nr_matchers >= self.mm as i32 {
            Ok(self.doc)
        } else {
            self.next_doc()
        }
    }

    /// `(long)(c1 * g + c2 * g * (mm - 1))` with `c1 = c2 = 1.0f` and `g`
    /// (`costCandidateGeneration`) the heap's wrapping `long` cost sum:
    /// float arithmetic, then Java's saturating narrowing.
    #[expect(
        clippy::cast_precision_loss,
        clippy::cast_possible_truncation,
        reason = "Java's long-to-float widening and saturating float-to-long narrowing"
    )]
    fn cost(&self) -> i64 {
        let generation = self.heap[..self.nr_in_heap]
            .iter()
            .fold(0_i64, |sum, &at| sum.wrapping_add(self.scorers[at].cost()));
        let (c1, c2) = (1.0_f32, 1.0_f32);
        let generation = generation as f32;
        (c1 * generation + c2 * generation * (self.mm as i32 - 1) as f32) as i64
    }
}

impl Scorer for MinShouldMatchSumScorer<'_> {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's `(float)` narrowing of the double sum, round to nearest"
    )]
    fn score(&mut self) -> Result<f32, SearchError> {
        if let Some(counter) = &self.counter {
            counter.set(counter.get() + self.nr_matchers);
        }
        Ok(self.score as f32)
    }

    fn freq(&self) -> i32 {
        self.nr_matchers
    }
}

/// A fresh coordinator count.
pub(crate) fn new_counter() -> MatchCounter {
    Rc::new(Cell::new(0))
}
