//! The scorers `BooleanWeight` and `BooleanScorer2` build over required,
//! excluded and optional parts, ported from `search/ConjunctionScorer.java`,
//! `search/ReqExclScorer.java` and `search/ReqOptSumScorer.java` of
//! `oak-lucene` 1.90.0's vendored Lucene (QI §5.5.3, §5.5.5).
//!
//! `ConjunctionScorer` is here because only `BooleanWeight` and
//! `BooleanScorer2` construct one in Lucene 4.7.2.

use std::cell::RefCell;

use super::{BoxedScorer, misuse};
use crate::index::lucene::search::api::{DocIdSetIterator, NO_MORE_DOCS, Scorer, SearchError};

/// `ConjunctionScorer.DocsAndFreqs`.
struct DocsAndFreqs<'a> {
    cost: i64,
    scorer: BoxedScorer<'a>,
    doc: i32,
}

/// `ConjunctionScorer`: the documents every sub-scorer matches, the
/// sub-scores summed in float in cost order, times `coord`.
pub(crate) struct ConjunctionScorer<'a> {
    last_doc: i32,
    /// Sorted by cost, stably; the first entry leads.
    docs_and_freqs: Vec<DocsAndFreqs<'a>>,
    coord: f32,
}

impl<'a> ConjunctionScorer<'a> {
    /// `new ConjunctionScorer(weight, scorers, coord)`; the two-argument
    /// constructor passes `1f`.
    pub(crate) fn new(scorers: Vec<BoxedScorer<'a>>, coord: f32) -> Self {
        let mut docs_and_freqs: Vec<DocsAndFreqs<'a>> = scorers
            .into_iter()
            .map(|scorer| DocsAndFreqs {
                cost: scorer.cost(),
                scorer,
                doc: -1,
            })
            .collect();
        // ArrayUtil.timSort: stable, by Long.signum(o1.cost - o2.cost).
        docs_and_freqs.sort_by(|o1, o2| o1.cost.wrapping_sub(o2.cost).signum().cmp(&0));
        Self {
            last_doc: -1,
            docs_and_freqs,
            coord,
        }
    }

    /// `doNext(doc)`.
    fn do_next(&mut self, mut doc: i32) -> Result<i32, SearchError> {
        'outer: loop {
            for i in 1..self.docs_and_freqs.len() {
                let other = &mut self.docs_and_freqs[i];
                if other.doc < doc {
                    other.doc = other.scorer.advance(doc)?;
                    if other.doc > doc {
                        doc = other.doc;
                        let lead = &mut self.docs_and_freqs[0];
                        lead.doc = lead.scorer.advance(doc)?;
                        doc = lead.doc;
                        continue 'outer;
                    }
                }
            }
            return Ok(doc);
        }
    }
}

impl DocIdSetIterator for ConjunctionScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.last_doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        let lead = &mut self.docs_and_freqs[0];
        lead.doc = lead.scorer.next_doc()?;
        let doc = lead.doc;
        self.last_doc = self.do_next(doc)?;
        Ok(self.last_doc)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        let lead = &mut self.docs_and_freqs[0];
        lead.doc = lead.scorer.advance(target)?;
        let doc = lead.doc;
        self.last_doc = self.do_next(doc)?;
        Ok(self.last_doc)
    }

    fn cost(&self) -> i64 {
        self.docs_and_freqs[0].scorer.cost()
    }
}

impl Scorer for ConjunctionScorer<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        let mut sum = 0.0_f32;
        for docs in &mut self.docs_and_freqs {
            sum += docs.scorer.score()?;
        }
        Ok(sum * self.coord)
    }

    fn freq(&self) -> i32 {
        self.docs_and_freqs.len() as i32
    }
}

/// `ReqExclScorer`: the required scorer's documents the excluded iterator
/// does not match, scored by the required scorer alone.
pub(crate) struct ReqExclScorer<'a> {
    /// `null` once exhausted.
    req: Option<BoxedScorer<'a>>,
    /// `null` once exhausted.
    excl: Option<BoxedScorer<'a>>,
    doc: i32,
}

impl<'a> ReqExclScorer<'a> {
    /// `new ReqExclScorer(reqScorer, exclDisi)`.
    pub(crate) fn new(req: BoxedScorer<'a>, excl: BoxedScorer<'a>) -> Self {
        Self {
            req: Some(req),
            excl: Some(excl),
            doc: -1,
        }
    }

    /// `toNonExcluded()`, with both scorers present.
    fn next_non_excluded(&mut self) -> Result<i32, SearchError> {
        let (Some(req), Some(excl)) = (self.req.as_mut(), self.excl.as_mut()) else {
            return Err(misuse("ReqExclScorer.toNonExcluded without both scorers"));
        };
        let mut excl_doc = excl.doc_id();
        let mut req_doc = req.doc_id();
        loop {
            if req_doc < excl_doc {
                return Ok(req_doc);
            } else if req_doc > excl_doc {
                excl_doc = excl.advance(req_doc)?;
                if excl_doc == NO_MORE_DOCS {
                    self.excl = None;
                    return Ok(req_doc);
                }
                if excl_doc > req_doc {
                    return Ok(req_doc);
                }
            }
            req_doc = req.next_doc()?;
            if req_doc == NO_MORE_DOCS {
                break;
            }
        }
        self.req = None;
        Ok(NO_MORE_DOCS)
    }
}

impl DocIdSetIterator for ReqExclScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.doc
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        let Some(req) = self.req.as_mut() else {
            return Ok(self.doc);
        };
        self.doc = req.next_doc()?;
        if self.doc == NO_MORE_DOCS {
            self.req = None;
            return Ok(self.doc);
        }
        if self.excl.is_none() {
            return Ok(self.doc);
        }
        self.doc = self.next_non_excluded()?;
        Ok(self.doc)
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        let Some(req) = self.req.as_mut() else {
            self.doc = NO_MORE_DOCS;
            return Ok(self.doc);
        };
        if self.excl.is_none() {
            self.doc = req.advance(target)?;
            return Ok(self.doc);
        }
        if req.advance(target)? == NO_MORE_DOCS {
            self.req = None;
            self.doc = NO_MORE_DOCS;
            return Ok(self.doc);
        }
        self.doc = self.next_non_excluded()?;
        Ok(self.doc)
    }

    /// `reqScorer.cost()`; Java's `NullPointerException` once exhausted
    /// becomes `0`.
    fn cost(&self) -> i64 {
        self.req.as_ref().map_or(0, |req| req.cost())
    }
}

impl Scorer for ReqExclScorer<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        match self.req.as_mut() {
            Some(req) => req.score(),
            None => Err(misuse("ReqExclScorer.score after exhaustion")),
        }
    }

    fn freq(&self) -> i32 {
        self.req.as_ref().map_or(0, |req| req.freq())
    }
}

/// `ReqOptSumScorer`: the required scorer's documents, plus the optional
/// scorer's score where it matches too (float sum).
///
/// The optional scorer is advanced lazily, in `score()`, as Java does;
/// `freq()` (a `&self` method here) reaches it through a `RefCell`.
pub(crate) struct ReqOptSumScorer<'a> {
    req: BoxedScorer<'a>,
    /// `null` once exhausted.
    opt: RefCell<Option<BoxedScorer<'a>>>,
}

impl<'a> ReqOptSumScorer<'a> {
    /// `new ReqOptSumScorer(reqScorer, optScorer)`.
    pub(crate) fn new(req: BoxedScorer<'a>, opt: BoxedScorer<'a>) -> Self {
        Self {
            req,
            opt: RefCell::new(Some(opt)),
        }
    }

    /// The deferred `optScorer.advance(curDoc)` of `score()`: whether the
    /// optional scorer is on `cur_doc` afterwards; `opt` becomes `None`
    /// when it runs out.
    fn opt_on(opt: &mut Option<BoxedScorer<'a>>, cur_doc: i32) -> Result<bool, SearchError> {
        let Some(scorer) = opt.as_mut() else {
            return Ok(false);
        };
        let mut opt_doc = scorer.doc_id();
        if opt_doc < cur_doc {
            opt_doc = scorer.advance(cur_doc)?;
            if opt_doc == NO_MORE_DOCS {
                *opt = None;
                return Ok(false);
            }
        }
        Ok(opt_doc == cur_doc)
    }
}

impl DocIdSetIterator for ReqOptSumScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.req.doc_id()
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.req.next_doc()
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.req.advance(target)
    }

    fn cost(&self) -> i64 {
        self.req.cost()
    }
}

impl Scorer for ReqOptSumScorer<'_> {
    fn score(&mut self) -> Result<f32, SearchError> {
        let cur_doc = self.req.doc_id();
        let req_score = self.req.score()?;
        let opt = self.opt.get_mut();
        if Self::opt_on(opt, cur_doc)?
            && let Some(opt) = opt.as_mut()
        {
            return Ok(req_score + opt.score()?);
        }
        Ok(req_score)
    }

    /// `score(); return optScorer on the doc ? 2 : 1`. The required
    /// scorer's `score()` changes nothing `freq` reads, so only the
    /// optional scorer's deferred advance is performed; an error in it
    /// reads as no match.
    fn freq(&self) -> i32 {
        let cur_doc = self.req.doc_id();
        let mut opt = self.opt.borrow_mut();
        if matches!(Self::opt_on(&mut opt, cur_doc), Ok(true)) {
            2
        } else {
            1
        }
    }
}
