//! The normalization `IndexSearcher.createNormalizedWeight` performs, per
//! weight (QI §5.3, §5.3.2): each weight's `getValueForNormalization`, the
//! query norm derived from the root's, and the `normalize(norm,
//! topLevelBoost)` pass down the tree.
//!
//! The weights of the basic and Boolean scoring tasks hold these states and
//! forward to them, so the float order lives in one place:
//!
//! * [`IdfStats`] — `TFIDFSimilarity.IDFStats`, behind `TermWeight` and
//!   `PhraseWeight`;
//! * [`ConstantStats`] — the `queryWeight`/`queryNorm` pair of
//!   `ConstantScoreQuery.ConstantWeight` and
//!   `MatchAllDocsQuery.MatchAllDocsWeight`;
//! * [`boolean_value_for_normalization`] and [`boolean_top_level_boost`] —
//!   `BooleanWeight`'s two steps;
//! * [`normalization_norm`] — the root step itself.

use super::query_norm;

/// The norm `createNormalizedWeight` passes to the root weight's
/// `normalize`: `queryNorm(v)`, replaced by `1.0f` when it is infinite or
/// NaN (`v` zero, negative or NaN).
#[must_use]
pub(crate) fn normalization_norm(value_for_normalization: f32) -> f32 {
    let norm = query_norm(value_for_normalization);
    if norm.is_infinite() || norm.is_nan() {
        1.0
    } else {
        norm
    }
}

/// `TFIDFSimilarity.IDFStats`: a term or phrase weight's query-side state.
///
/// The constructor sets `queryWeight = idf * queryBoost`;
/// `getValueForNormalization` is `queryWeight * queryWeight`; `normalize`
/// sets `queryNorm = norm * topLevelBoost`, `queryWeight *= queryNorm` and
/// `value = queryWeight * idf`. `value` is the factor every score of the
/// term multiplies by (`TFIDFSimScorer.weightValue`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IdfStats {
    idf: f32,
    query_boost: f32,
    query_weight: f32,
    query_norm: f32,
    value: f32,
}

impl IdfStats {
    /// `new IDFStats(field, idf, queryBoost)`, `idf` from
    /// [`weight_idf`](super::weight_idf).
    #[must_use]
    pub(crate) fn new(idf: f32, query_boost: f32) -> Self {
        Self {
            idf,
            query_boost,
            query_weight: idf * query_boost,
            query_norm: 0.0,
            value: 0.0,
        }
    }

    /// `getValueForNormalization()`: the squared query weight.
    #[must_use]
    pub(crate) fn value_for_normalization(&self) -> f32 {
        self.query_weight * self.query_weight
    }

    /// `normalize(queryNorm, topLevelBoost)`. Like Java's, it compounds:
    /// a second call multiplies the query weight again.
    pub(crate) fn normalize(&mut self, norm: f32, top_level_boost: f32) {
        self.query_norm = norm * top_level_boost;
        self.query_weight *= self.query_norm;
        self.value = self.query_weight * self.idf;
    }

    /// The idf (for one term) or summed idf (for a phrase).
    #[must_use]
    pub(crate) fn idf(&self) -> f32 {
        self.idf
    }

    /// The query's own boost.
    #[must_use]
    pub(crate) fn query_boost(&self) -> f32 {
        self.query_boost
    }

    /// `queryWeight`: `idf * boost` before `normalize`, times the query
    /// norm after.
    #[must_use]
    pub(crate) fn query_weight(&self) -> f32 {
        self.query_weight
    }

    /// `queryNorm`: `norm * topLevelBoost`, zero before `normalize`.
    #[must_use]
    pub(crate) fn query_norm(&self) -> f32 {
        self.query_norm
    }

    /// `value`: `queryWeight * idf`, zero before `normalize`.
    #[must_use]
    pub(crate) fn value(&self) -> f32 {
        self.value
    }
}

/// `ConstantScoreQuery.ConstantWeight` and
/// `MatchAllDocsQuery.MatchAllDocsWeight`: `getValueForNormalization` sets
/// `queryWeight = getBoost()` and returns its square; `normalize` sets
/// `queryNorm = norm * topLevelBoost` and `queryWeight *= queryNorm`, the
/// constant score. (The constant weight's inner weight is normalized too,
/// and ignored; its caller does that.)
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ConstantStats {
    boost: f32,
    query_weight: f32,
    query_norm: f32,
}

impl ConstantStats {
    /// The weight of a query with this boost, before normalization.
    #[must_use]
    pub(crate) fn new(boost: f32) -> Self {
        Self {
            boost,
            query_weight: 0.0,
            query_norm: 0.0,
        }
    }

    /// `getValueForNormalization()`, which (re)sets the query weight to
    /// the boost.
    pub(crate) fn value_for_normalization(&mut self) -> f32 {
        self.query_weight = self.boost;
        self.query_weight * self.query_weight
    }

    /// `normalize(norm, topLevelBoost)`.
    pub(crate) fn normalize(&mut self, norm: f32, top_level_boost: f32) {
        self.query_norm = norm * top_level_boost;
        self.query_weight *= self.query_norm;
    }

    /// The query's boost.
    #[must_use]
    pub(crate) fn boost(&self) -> f32 {
        self.boost
    }

    /// `queryWeight`: the score every matching document gets, once
    /// normalized.
    #[must_use]
    pub(crate) fn query_weight(&self) -> f32 {
        self.query_weight
    }

    /// `queryNorm`.
    #[must_use]
    pub(crate) fn query_norm(&self) -> f32 {
        self.query_norm
    }
}

/// `BooleanWeight.getValueForNormalization()` over its clauses' values in
/// clause order, each paired with whether the clause is prohibited:
/// `sum = 0.0f`, `sum += s` for every clause that is not, then
/// `sum *= getBoost() * getBoost()` (the boost squared first).
///
/// The caller must still ask a prohibited clause's weight for its value:
/// Java does, and a constant weight's value sets its query weight.
#[must_use]
pub(crate) fn boolean_value_for_normalization(
    clauses: impl IntoIterator<Item = (f32, bool)>,
    boost: f32,
) -> f32 {
    let mut sum = 0.0_f32;
    for (value, prohibited) in clauses {
        if !prohibited {
            sum += value;
        }
    }
    sum * (boost * boost)
}

/// `BooleanWeight.normalize`'s `topLevelBoost *= getBoost()`: the top-level
/// boost every clause weight, prohibited ones included, is normalized with.
#[must_use]
pub(crate) fn boolean_top_level_boost(top_level_boost: f32, boost: f32) -> f32 {
    top_level_boost * boost
}
