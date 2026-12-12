//! The weights and scorers of Lucene 4.7.2's leaf queries: `TermWeight`
//! and `TermScorer`, the exact and sloppy phrase scorers,
//! `ConjunctionScorer`, and the constant-score queries.
//!
//! QI §5.5.1, §5.5.3, §5.5.6 and §5.5.7 specify it; the sources are
//! `search/{TermQuery,TermScorer,PhraseQuery,MultiPhraseQuery,
//! ExactPhraseScorer,SloppyPhraseScorer,PhrasePositions,PhraseQueue,
//! ConjunctionScorer,ConstantScoreQuery,MatchAllDocsQuery,
//! MultiTermQueryWrapperFilter}.java` and
//! `search/similarities/TFIDFSimilarity.java` of `oak-lucene` 1.90.0's
//! vendored Lucene. Task 1346 `score-terms-phrases-and-conjunctions` of
//! plan 0013 filled it:
//!
//! * this module — `TFIDFSimilarity`'s per-leaf `SimScorer` and the idf
//!   and score explanations every weight here shares;
//! * `term` — [`TermWeight`] and its scorer;
//! * `phrase` — [`PhraseWeight`] for `PhraseQuery` and `MultiPhraseQuery`,
//!   with the exact and sloppy scorers;
//! * `conjunction` — [`ConjunctionScorer`], which `scoring::boolean` uses;
//! * `constant` — [`ConstantWeight`] (over a query or a filter) and
//!   [`MatchAllWeight`].
//!
//! Statistics are the composite reader's ([`IndexReaderView`]), deleted
//! documents included (QI §5.4.1); a weight is built once per search and
//! its `scorer` is asked per leaf. Every sum and product is Java's: a
//! `float` operation is one `f32` operation, in Java's order.

#![allow(
    dead_code,
    reason = "plan 0013's IndexSearcher (task 1348) and explanations (task 1349) are the callers"
)]

mod conjunction;
mod constant;
mod phrase;
mod term;
#[cfg(test)]
pub(in crate::index::lucene::search::scoring) mod tests;

pub(crate) use conjunction::ConjunctionScorer;
#[allow(
    unused_imports,
    reason = "the searcher (task 1348) and the multi-term rewrite (task 1345) build these"
)]
pub(crate) use constant::{
    ConstantInner, ConstantWeight, FixedBitSetIterator, LeafFilter, MatchAllWeight,
    multi_term_doc_id_set,
};
#[allow(unused_imports, reason = "the searcher (task 1348) builds these")]
pub(crate) use {phrase::PhraseWeight, term::TermWeight};

use crate::index::lucene::search::api::{Explanation, NumericValues, SearchError};
use crate::index::lucene::search::reader::view::{
    CollectionStatistics, IndexReaderView, TermStatistics,
};
use crate::index::lucene::search::scoring::similarity::normalization::IdfStats;
use crate::index::lucene::search::scoring::similarity::{decode_norm_value, idf, sim_score, tf};
use crate::java_number::float_to_string;

/// `TFIDFSimilarity.simScorer(stats, context)`: the weight's `value` and
/// the leaf's norms of the field (`null` when the field omits norms in
/// that segment or is absent from it).
pub(crate) struct SimScorer<'a> {
    weight_value: f32,
    norms: Option<Box<dyn NumericValues + 'a>>,
}

impl<'a> SimScorer<'a> {
    /// The scorer of `stats` over a leaf whose norms for the field are
    /// `norms`.
    pub(crate) fn new(stats: &IdfStats, norms: Option<Box<dyn NumericValues + 'a>>) -> Self {
        Self {
            weight_value: stats.value(),
            norms,
        }
    }

    /// `score(doc, freq)`: `tf(freq) * weightValue`, times the decoded norm
    /// when the leaf has norms.
    pub(crate) fn score(&self, doc: i32, freq: f32) -> Result<f32, SearchError> {
        let norm = match &self.norms {
            Some(norms) => Some(norms.get(doc)?),
            None => None,
        };
        Ok(sim_score(self.weight_value, freq, norm))
    }

    /// `TFIDFSimilarity.explainScore(doc, freq, stats, norms)`.
    #[expect(
        clippy::float_cmp,
        reason = "Lucene compares the boost and the query weight with 1.0f exactly"
    )]
    pub(crate) fn explain(
        &self,
        doc: i32,
        freq: Explanation,
        stats: &IdfStats,
        idf: &Explanation,
    ) -> Result<Explanation, SearchError> {
        let description = format!(
            "score(doc={doc},freq={}), product of:",
            explanation_to_string(&freq)
        );
        let boost = plain(stats.query_boost(), "boost".to_owned(), Vec::new());
        let query_norm = plain(stats.query_norm(), "queryNorm".to_owned(), Vec::new());
        let query_value = boost.value * idf.value * query_norm.value;
        let mut query_details = Vec::new();
        if stats.query_boost() != 1.0 {
            query_details.push(boost);
        }
        query_details.push(idf.clone());
        query_details.push(query_norm);
        let query = plain(
            query_value,
            "queryWeight, product of:".to_owned(),
            query_details,
        );
        let tf_value = tf(freq.value);
        let tf_explanation = plain(
            tf_value,
            format!("tf(freq={}), with freq of:", float_to_string(freq.value)),
            vec![freq],
        );
        let field_norm = match &self.norms {
            Some(norms) => decode_norm_value(norms.get(doc)?),
            None => 1.0,
        };
        let field_norm = plain(field_norm, format!("fieldNorm(doc={doc})"), Vec::new());
        let field_value = tf_explanation.value * idf.value * field_norm.value;
        let field = plain(
            field_value,
            format!("fieldWeight in {doc}, product of:"),
            vec![tf_explanation, idf.clone(), field_norm],
        );
        if query.value == 1.0 {
            return Ok(field);
        }
        let value = query.value * field.value;
        Ok(plain(value, description, vec![query, field]))
    }
}

/// `TFIDFSimilarity.idfExplain` over one term (`"idf(docFreq=…,
/// maxDocs=…)"`) or several (`"idf(), sum of:"`, the idfs summed in float
/// in term order); `computeWeight` picks by the count (QI §5.4.3).
pub(crate) fn idf_explanation(terms: &[TermStatistics], max_doc: i64) -> Explanation {
    let term = |statistics: &TermStatistics| {
        let doc_freq = statistics.doc_freq;
        plain(
            idf(doc_freq, max_doc),
            format!("idf(docFreq={doc_freq}, maxDocs={max_doc})"),
            Vec::new(),
        )
    };
    if let [single] = terms {
        return term(single);
    }
    let mut sum = 0.0_f32;
    let mut details = Vec::with_capacity(terms.len());
    for statistics in terms {
        let detail = term(statistics);
        sum += detail.value;
        details.push(detail);
    }
    plain(sum, "idf(), sum of:".to_owned(), details)
}

/// `similarity.computeWeight(boost, collectionStatistics(field),
/// termStatistics…)`: the idf explanation and the `IDFStats` built on it.
///
/// `None` is a field holding an unpaired surrogate, which no index holds
/// (every stored field name is valid text): its terms and the field are
/// absent.
pub(crate) fn compute_weight(
    reader: &IndexReaderView<'_>,
    field: Option<&str>,
    terms: &[&[u8]],
    boost: f32,
) -> Result<(Explanation, IdfStats), SearchError> {
    let mut statistics = Vec::with_capacity(terms.len());
    for term in terms {
        statistics.push(match field {
            Some(field) => reader.term_statistics(field, term)?,
            None => TermStatistics {
                doc_freq: 0,
                total_term_freq: 0,
            },
        });
    }
    let collection: CollectionStatistics = match field {
        Some(field) => reader.collection_statistics(field),
        None => CollectionStatistics {
            max_doc: i64::from(reader.max_doc()),
            doc_count: 0,
            sum_total_term_freq: 0,
            sum_doc_freq: 0,
        },
    };
    let idf = idf_explanation(&statistics, collection.max_doc);
    let stats = IdfStats::new(idf.value, boost);
    Ok((idf, stats))
}

/// A plain `Explanation(value, description)` with `details`.
pub(crate) fn plain(value: f32, description: String, details: Vec<Explanation>) -> Explanation {
    Explanation {
        value,
        description,
        matched: None,
        details,
    }
}

/// A `ComplexExplanation(match, value, description)` with `details`.
pub(crate) fn complex(
    matched: bool,
    value: f32,
    description: String,
    details: Vec<Explanation>,
) -> Explanation {
    Explanation {
        value,
        description,
        matched: Some(matched),
        details,
    }
}

/// `weight.explain`'s answer for a document its scorer does not reach:
/// `new ComplexExplanation(false, 0.0f, "no matching term")`.
pub(crate) fn no_matching_term() -> Explanation {
    complex(false, 0.0, "no matching term".to_owned(), Vec::new())
}

/// `Explanation.toString()`: `toString(0)`, each line two spaces deeper
/// per level, the summary `value = description` (a `ComplexExplanation`
/// with a flag adds `(MATCH) ` or `(NON-MATCH) `), then `\n`.
///
/// `explainScore` concatenates the frequency explanation into its
/// description this way.
pub(crate) fn explanation_to_string(explanation: &Explanation) -> String {
    let mut out = String::new();
    write_explanation(explanation, 0, &mut out);
    out
}

fn write_explanation(explanation: &Explanation, depth: usize, out: &mut String) {
    for _ in 0..depth {
        out.push_str("  ");
    }
    out.push_str(&float_to_string(explanation.value));
    out.push_str(" = ");
    match explanation.matched {
        Some(true) => out.push_str("(MATCH) "),
        Some(false) => out.push_str("(NON-MATCH) "),
        None => {}
    }
    out.push_str(&explanation.description);
    out.push('\n');
    for detail in &explanation.details {
        write_explanation(detail, depth + 1, out);
    }
}
