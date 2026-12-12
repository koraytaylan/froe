//! `TermQuery.TermWeight` and `TermScorer` (QI §5.5.1), ported from
//! `search/TermQuery.java` and `search/TermScorer.java`.

use super::{SimScorer, complex, compute_weight, no_matching_term, plain};
use crate::index::lucene::search::api::{
    DocIdSetIterator, Explanation, LeafReaderView, Postings, PostingsFlags, Scorer, SearchError,
    Term, Weight,
};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::similarity::normalization::IdfStats;
use crate::java_number::float_to_string;

/// `TermQuery.TermWeight`: the term's `IDFStats` over the composite's
/// statistics (`TermContext.build`, QI §5.4.1).
pub(crate) struct TermWeight {
    term: Term,
    /// `TermQuery.toString()`, for `explain`.
    text: String,
    idf: Explanation,
    stats: IdfStats,
}

impl TermWeight {
    /// `new TermWeight(searcher, TermContext.build(context, term))` for a
    /// `TermQuery` with `boost` whose `toString()` is `text`.
    ///
    /// # Errors
    ///
    /// A terms dictionary that cannot be read.
    pub(crate) fn new(
        reader: &IndexReaderView<'_>,
        term: &Term,
        boost: f32,
        text: String,
    ) -> Result<Self, SearchError> {
        let (idf, stats) = compute_weight(reader, term.field.as_str(), &[&term.bytes], boost)?;
        Ok(Self {
            term: term.clone(),
            text,
            idf,
            stats,
        })
    }

    /// The scorer, concretely typed for `explain`.
    fn term_scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
    ) -> Result<Option<TermScorer<'a>>, SearchError> {
        // `getTermsEnum`: a term absent from the leaf has no `TermState`,
        // as has every term of a field holding an unpaired surrogate.
        let Some(field) = self.term.field.as_str() else {
            return Ok(None);
        };
        let Some(found) = leaf.term_postings(
            field,
            &self.term.bytes,
            PostingsFlags::Frequencies,
        )?
        else {
            return Ok(None);
        };
        Ok(Some(TermScorer {
            postings: found.postings,
            sim: SimScorer::new(&self.stats, leaf.norms(field)?),
        }))
    }
}

impl Weight for TermWeight {
    fn value_for_normalization(&self) -> f32 {
        self.stats.value_for_normalization()
    }

    fn normalize(&mut self, norm: f32, top_level_boost: f32) {
        self.stats.normalize(norm, top_level_boost);
    }

    fn scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
        _in_order: bool,
        _top_scorer: bool,
    ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError> {
        Ok(self
            .term_scorer(leaf)?
            .map(|scorer| Box::new(scorer) as Box<dyn Scorer + 'a>))
    }

    fn scores_out_of_order(&self) -> bool {
        false
    }

    /// `TermWeight.explain(context, doc)`.
    fn explain(&self, leaf: &dyn LeafReaderView, doc: i32) -> Result<Explanation, SearchError> {
        let Some(mut scorer) = self.term_scorer(leaf)? else {
            return Ok(no_matching_term());
        };
        if scorer.advance(doc)? != doc {
            return Ok(no_matching_term());
        }
        #[expect(
            clippy::cast_precision_loss,
            reason = "Java widens the int frequency to float"
        )]
        let freq = scorer.freq() as f32;
        let freq = plain(
            freq,
            format!("termFreq={}", float_to_string(freq)),
            Vec::new(),
        );
        let score = scorer.sim.explain(doc, freq, &self.stats, &self.idf)?;
        Ok(complex(
            true,
            score.value,
            format!(
                "weight({} in {doc}) [DefaultSimilarity], result of:",
                self.text
            ),
            vec![score],
        ))
    }
}

/// `TermScorer`: the term's postings with frequencies, each document scored
/// `tf(freq) * value * norm`.
pub(crate) struct TermScorer<'a> {
    postings: Box<dyn Postings + 'a>,
    sim: SimScorer<'a>,
}

impl DocIdSetIterator for TermScorer<'_> {
    fn doc_id(&self) -> i32 {
        self.postings.doc_id()
    }

    fn next_doc(&mut self) -> Result<i32, SearchError> {
        self.postings.next_doc()
    }

    fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
        self.postings.advance(target)
    }

    /// The postings' cost: the term's segment `docFreq`.
    fn cost(&self) -> i64 {
        self.postings.cost()
    }
}

impl Scorer for TermScorer<'_> {
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java widens the int frequency to float"
    )]
    fn score(&mut self) -> Result<f32, SearchError> {
        self.sim
            .score(self.postings.doc_id(), self.postings.freq() as f32)
    }

    fn freq(&self) -> i32 {
        self.postings.freq()
    }
}
