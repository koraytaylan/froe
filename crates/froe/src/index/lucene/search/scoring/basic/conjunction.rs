//! `ConjunctionScorer`, ported from `search/ConjunctionScorer.java` of
//! `oak-lucene` 1.90.0's vendored Lucene (QI §5.5.3): the documents every
//! sub-scorer matches, the sub-scores summed in float in cost order, times
//! `coord`.
//!
//! `BooleanWeight` and `BooleanScorer2` build it (task 1347 wrote it in
//! `scoring::boolean::required`; task 1346 moved it here, unchanged, so
//! there is one implementation).

use crate::index::lucene::search::api::{DocIdSetIterator, Scorer, SearchError};

/// A boxed scorer borrowing its weight and leaf for `'a`.
type BoxedScorer<'a> = Box<dyn Scorer + 'a>;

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
