//! `BooleanScorer2`, the in-order scorer of every `BooleanQuery` shape the
//! simple conjunction and disjunction do not cover, ported from
//! `search/BooleanScorer2.java` of `oak-lucene` 1.90.0's vendored Lucene
//! (QI §5.5.5).
//!
//! `makeCountingSumScorer` composes the counting scorers below with the
//! disjunction, conjunction, required-excluded and required-optional
//! scorers; each counting scorer adds the clauses it matched to the
//! coordinator's `nrMatchers` when it is scored, and the outer `score()`
//! multiplies by `coordFactors[nrMatchers]`.

use super::disjunction::{DisjunctionSumScorer, MinShouldMatchSumScorer, new_counter};
use super::required::{ConjunctionScorer, ReqExclScorer, ReqOptSumScorer};
use super::{BoxedScorer, MatchCounter};
use crate::index::lucene::search::api::{DocIdSetIterator, Scorer, SearchError};

/// `SingleMatchScorer`: one sub-scorer counted as one match.
struct SingleMatchScorer<'a> {
    scorer: BoxedScorer<'a>,
    last_scored_doc: i32,
    last_doc_score: f32,
    counter: MatchCounter,
}

impl<'a> SingleMatchScorer<'a> {
    fn boxed(scorer: BoxedScorer<'a>, counter: &MatchCounter) -> BoxedScorer<'a> {
        Box::new(Self {
            scorer,
            last_scored_doc: -1,
            last_doc_score: f32::NAN,
            counter: counter.clone(),
        })
    }
}

impl DocIdSetIterator for SingleMatchScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.scorer.doc_id()
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.scorer.next_doc()
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.scorer.advance(target)
    }

    fn cost(&self) -> i64 {
        self.scorer.cost()
    }
}

impl Scorer for SingleMatchScorer<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        let doc = self.doc_id();
        if doc >= self.last_scored_doc {
            if doc > self.last_scored_doc {
                self.last_doc_score = self.scorer.score()?;
                self.last_scored_doc = doc;
            }
            self.counter.set(self.counter.get() + 1);
        }
        Ok(self.last_doc_score)
    }

    fn freq(&self) -> i32 {
        1
    }
}

/// `countingConjunctionSumScorer`'s anonymous `ConjunctionScorer`: every
/// sub-scorer counted as one match.
struct CountingConjunction<'a> {
    inner: ConjunctionScorer<'a>,
    required_nr_matchers: i32,
    last_scored_doc: i32,
    last_doc_score: f32,
    counter: MatchCounter,
}

impl DocIdSetIterator for CountingConjunction<'_> {
    fn doc_id(&self) -> i32 {
        self.inner.doc_id()
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.inner.next_doc()
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.inner.advance(target)
    }

    fn cost(&self) -> i64 {
        self.inner.cost()
    }
}

impl Scorer for CountingConjunction<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        let doc = self.doc_id();
        if doc >= self.last_scored_doc {
            if doc > self.last_scored_doc {
                self.last_doc_score = self.inner.score()?;
                self.last_scored_doc = doc;
            }
            self.counter
                .set(self.counter.get() + self.required_nr_matchers);
        }
        Ok(self.last_doc_score)
    }

    fn freq(&self) -> i32 {
        self.inner.freq()
    }
}

/// The clause scorers `BooleanScorer2` is built from, by kind, each in
/// clause order.
pub(crate) struct Clauses<'a> {
    /// `MUST`.
    pub(crate) required: Vec<BoxedScorer<'a>>,
    /// `MUST_NOT`.
    pub(crate) prohibited: Vec<BoxedScorer<'a>>,
    /// `SHOULD`.
    pub(crate) optional: Vec<BoxedScorer<'a>>,
}

/// `BooleanScorer2`.
pub(crate) struct BooleanScorer2<'a> {
    counting_sum_scorer: BoxedScorer<'a>,
    coord_factors: Vec<f32>,
    counter: MatchCounter,
    doc: i32,
}

impl<'a> BooleanScorer2<'a> {
    /// `new BooleanScorer2(weight, disableCoord, minNrShouldMatch,
    /// required, prohibited, optional, maxCoord)`; `coord` is
    /// `BooleanWeight.coord(i, maxCoord)` already resolved against
    /// `disableCoord`. `minNrShouldMatch` is never negative (Lucene's
    /// `IllegalArgumentException`; `BooleanWeight` rejects it first).
    pub(crate) fn new(
        min_nr_should_match: i32,
        clauses: Clauses<'a>,
        coord: impl Fn(i32) -> f32,
    ) -> Self {
        let size = clauses.optional.len() + clauses.required.len();
        let coord_factors = (0..=size as i32).map(coord).collect();
        let counter = new_counter();
        let builder = Builder {
            counter: counter.clone(),
            min_nr_should_match,
        };
        let counting_sum_scorer = builder.make_counting_sum_scorer(clauses);
        Self {
            counting_sum_scorer,
            coord_factors,
            counter,
            doc: -1,
        }
    }
}

/// `makeCountingSumScorer` and its helpers.
struct Builder {
    counter: MatchCounter,
    min_nr_should_match: i32,
}

impl Builder {
    /// `countingDisjunctionSumScorer(scorers, minNrShouldMatch)`.
    fn counting_disjunction<'a>(
        &self,
        scorers: Vec<BoxedScorer<'a>>,
        min_nr_should_match: i32,
    ) -> BoxedScorer<'a> {
        if min_nr_should_match > 1 {
            Box::new(MinShouldMatchSumScorer::new(
                scorers,
                min_nr_should_match,
                Some(self.counter.clone()),
            ))
        } else {
            Box::new(DisjunctionSumScorer::counting(
                scorers,
                self.counter.clone(),
            ))
        }
    }

    /// `countingConjunctionSumScorer(disableCoord, requiredScorers)`.
    fn counting_conjunction<'a>(&self, scorers: Vec<BoxedScorer<'a>>) -> BoxedScorer<'a> {
        let required_nr_matchers = scorers.len() as i32;
        Box::new(CountingConjunction {
            inner: ConjunctionScorer::new(scorers, 1.0),
            required_nr_matchers,
            last_scored_doc: -1,
            last_doc_score: f32::NAN,
            counter: self.counter.clone(),
        })
    }

    fn make_counting_sum_scorer<'a>(&self, clauses: Clauses<'a>) -> BoxedScorer<'a> {
        let Clauses {
            required,
            prohibited,
            optional,
        } = clauses;
        let msm = self.min_nr_should_match;
        if required.is_empty() {
            // makeCountingSumScorerNoReq
            let nr_opt_required = msm.max(1);
            let scorer = if optional.len() as i32 > nr_opt_required {
                self.counting_disjunction(optional, nr_opt_required)
            } else if optional.len() == 1 {
                let only = optional.into_iter().next().expect("one optional scorer");
                SingleMatchScorer::boxed(only, &self.counter)
            } else {
                self.counting_conjunction(optional)
            };
            return add_prohibited(scorer, prohibited);
        }
        // makeCountingSumScorerSomeReq
        if optional.len() as i32 == msm {
            let mut all = required;
            all.extend(optional);
            return add_prohibited(self.counting_conjunction(all), prohibited);
        }
        let required_scorer = if required.len() == 1 {
            let only = required.into_iter().next().expect("one required scorer");
            SingleMatchScorer::boxed(only, &self.counter)
        } else {
            self.counting_conjunction(required)
        };
        if msm > 0 {
            // dualConjunctionSumScorer: not counting.
            let optional_scorer = self.counting_disjunction(optional, msm);
            let dual: BoxedScorer<'a> = Box::new(ConjunctionScorer::new(
                vec![required_scorer, optional_scorer],
                1.0,
            ));
            add_prohibited(dual, prohibited)
        } else {
            let optional_scorer = if optional.len() == 1 {
                let only = optional.into_iter().next().expect("one optional scorer");
                SingleMatchScorer::boxed(only, &self.counter)
            } else {
                self.counting_disjunction(optional, 1)
            };
            Box::new(ReqOptSumScorer::new(
                add_prohibited(required_scorer, prohibited),
                optional_scorer,
            ))
        }
    }
}

/// `addProhibitedScorers(requiredCountingSumScorer)`.
fn add_prohibited<'a>(
    required: BoxedScorer<'a>,
    mut prohibited: Vec<BoxedScorer<'a>>,
) -> BoxedScorer<'a> {
    match prohibited.len() {
        0 => required,
        1 => Box::new(ReqExclScorer::new(
            required,
            prohibited.pop().expect("one prohibited scorer"),
        )),
        _ => Box::new(ReqExclScorer::new(
            required,
            Box::new(MinShouldMatchSumScorer::new(prohibited, 1, None)),
        )),
    }
}

impl DocIdSetIterator for BooleanScorer2<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.doc = self.counting_sum_scorer.next_doc()?;
        Ok(self.doc)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.doc = self.counting_sum_scorer.advance(target)?;
        Ok(self.doc)
    }

    fn cost(&self) -> i64 {
        self.counting_sum_scorer.cost()
    }
}

impl Scorer for BooleanScorer2<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        self.counter.set(0);
        let sum = self.counting_sum_scorer.score()?;
        Ok(sum * self.coord_factors[self.counter.get() as usize])
    }

    fn freq(&self) -> i32 {
        self.counting_sum_scorer.freq()
    }
}
