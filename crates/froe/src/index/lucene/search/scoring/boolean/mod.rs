//! Lucene 4.7.2's `BooleanQuery` scoring: `BooleanWeight.scorer`'s choice
//! between `BooleanScorer` (out of order) and `BooleanScorer2`, and the
//! disjunction, required and exclusion scorers behind them, with `coord`.
//!
//! QI §5.5.2, §5.5.4 and §5.5.5 specify it; the sources are
//! `search/{BooleanQuery,BooleanScorer,BooleanScorer2,DisjunctionScorer,
//! DisjunctionSumScorer,MinShouldMatchSumScorer,ConjunctionScorer,
//! ReqExclScorer,ReqOptSumScorer}.java` of `oak-lucene` 1.90.0's vendored
//! Lucene. Task 1347 `score-boolean-queries` of plan 0013 filled it:
//!
//! * this module — [`BooleanWeight`]: normalization, the scorer selection
//!   and `explain`;
//! * `bs1` — `BooleanScorer`, and how the frozen [`Scorer`] drives it;
//! * `bs2` — `BooleanScorer2` and its counting scorers;
//! * `disjunction` — `DisjunctionSumScorer` and `MinShouldMatchSumScorer`;
//! * `required` — `ConjunctionScorer`, `ReqExclScorer`, `ReqOptSumScorer`.
//!
//! Every sum and product is Java's: a `float` operation is one `f32`
//! operation and a `double` one one `f64` operation, in Java's order.

#![allow(
    dead_code,
    reason = "plan 0013's IndexSearcher (task 1348) and explanations (task 1349) are the callers"
)]

mod bs1;
mod bs2;
mod disjunction;
mod required;

use std::cell::Cell;
use std::rc::Rc;

pub(crate) use bs1::BooleanScorer;
pub(crate) use bs2::{BooleanScorer2, Clauses};
pub(crate) use disjunction::DisjunctionSumScorer;
pub(crate) use required::ConjunctionScorer;

use crate::index::lucene::search::api::{
    Explanation, LeafReaderView, Occur, Query, Scorer, SearchError, Weight,
};
use crate::index::lucene::search::scoring::similarity::boolean_coord;
use crate::index::lucene::search::scoring::similarity::normalization::{
    boolean_top_level_boost, boolean_value_for_normalization,
};
use crate::index::lucene::search::text::query_text::query_to_string;

/// A boxed scorer borrowing its weight and leaf for `'a`.
pub(crate) type BoxedScorer<'a> = Box<dyn Scorer + 'a>;

/// `BooleanScorer2.Coordinator.nrMatchers`, shared with the counting
/// scorers that increment it.
pub(crate) type MatchCounter = Rc<Cell<i32>>;

/// What builds a clause query's weight: the searcher's `createWeight`
/// for every query class (task 1348 passes it in).
pub(crate) type WeightFactory<'f, 'w> =
    dyn FnMut(&Query) -> Result<Box<dyn Weight + 'w>, SearchError> + 'f;

/// A scorer used as Lucene forbids (Java's `UnsupportedOperationException`
/// or `NullPointerException`); nothing in froe does.
fn misuse(what: &str) -> SearchError {
    SearchError::Corrupt(format!("scorer misuse: {what}"))
}

/// One clause of a [`BooleanWeight`].
pub(crate) struct ClauseWeight<'w> {
    /// The clause query's weight.
    pub(crate) weight: Box<dyn Weight + 'w>,
    /// The clause's `Occur`.
    pub(crate) occur: Occur,
    /// `c.getQuery().toString()`, for `explain`'s failure details.
    pub(crate) text: String,
}

/// `BooleanQuery.BooleanWeight`.
pub(crate) struct BooleanWeight<'w> {
    clauses: Vec<ClauseWeight<'w>>,
    boost: f32,
    disable_coord: bool,
    minimum_should_match: i32,
    /// `maxCoord`: the clauses that are not prohibited.
    max_coord: i32,
}

impl<'w> BooleanWeight<'w> {
    /// `new BooleanWeight(searcher, disableCoord)` over a `BooleanQuery`'s
    /// fields: each clause's weight from `factory`, in clause order.
    pub(crate) fn new(
        clauses: &[(Query, Occur)],
        disable_coord: bool,
        minimum_should_match: i32,
        boost: f32,
        factory: &mut WeightFactory<'_, 'w>,
    ) -> Result<Self, SearchError> {
        let mut weights = Vec::with_capacity(clauses.len());
        for (query, occur) in clauses {
            weights.push(ClauseWeight {
                weight: factory(query)?,
                occur: *occur,
                text: query_to_string(query),
            });
        }
        Ok(Self::from_weights(
            weights,
            disable_coord,
            minimum_should_match,
            boost,
        ))
    }

    /// The same over clause weights already built.
    pub(crate) fn from_weights(
        clauses: Vec<ClauseWeight<'w>>,
        disable_coord: bool,
        minimum_should_match: i32,
        boost: f32,
    ) -> Self {
        let max_coord = clauses
            .iter()
            .filter(|clause| clause.occur != Occur::MustNot)
            .count() as i32;
        Self {
            clauses,
            boost,
            disable_coord,
            minimum_should_match,
            max_coord,
        }
    }

    /// `coord(overlap, maxOverlap)`.
    pub(crate) fn coord(overlap: i32, max_overlap: i32) -> f32 {
        boolean_coord(overlap, max_overlap)
    }

    /// `disableCoord ? 1.0f : coord(i, maxCoord)`: every scorer's coord
    /// table entry.
    fn coord_factor(&self, overlap: i32) -> f32 {
        if self.disable_coord {
            1.0
        } else {
            Self::coord(overlap, self.max_coord)
        }
    }
}

impl Weight for BooleanWeight<'_> {
    /// `getValueForNormalization()`: every clause's value is asked for,
    /// in order, the prohibited ones' too.
    fn value_for_normalization(&self) -> f32 {
        let values: Vec<(f32, bool)> = self
            .clauses
            .iter()
            .map(|clause| {
                (
                    clause.weight.value_for_normalization(),
                    clause.occur == Occur::MustNot,
                )
            })
            .collect();
        boolean_value_for_normalization(values, self.boost)
    }

    /// `normalize(norm, topLevelBoost)`: every clause, prohibited ones
    /// included.
    fn normalize(&mut self, norm: f32, top_level_boost: f32) {
        let top_level_boost = boolean_top_level_boost(top_level_boost, self.boost);
        for clause in &mut self.clauses {
            clause.weight.normalize(norm, top_level_boost);
        }
    }

    fn scorer<'a>(
        &'a self,
        leaf: &'a dyn LeafReaderView,
        in_order: bool,
        top_scorer: bool,
    ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError> {
        let mut required = Vec::new();
        let mut prohibited = Vec::new();
        let mut optional = Vec::new();
        for clause in &self.clauses {
            match (clause.weight.scorer(leaf, true, false)?, clause.occur) {
                (None, Occur::Must) => return Ok(None),
                (None, _) => {}
                (Some(sub), Occur::Must) => required.push(sub),
                (Some(sub), Occur::MustNot) => prohibited.push(sub),
                (Some(sub), Occur::Should) => optional.push(sub),
            }
        }
        let msm = self.minimum_should_match;
        let coord = |overlap| self.coord_factor(overlap);
        if !in_order && top_scorer && required.is_empty() && msm <= 1 {
            return Ok(Some(Box::new(BooleanScorer::new(
                msm, optional, prohibited, coord,
            )?)));
        }
        if required.is_empty() && optional.is_empty() {
            return Ok(None);
        }
        if (optional.len() as i64) < i64::from(msm) {
            return Ok(None);
        }
        if optional.is_empty() && prohibited.is_empty() {
            let factor = coord(required.len() as i32);
            return Ok(Some(Box::new(ConjunctionScorer::new(required, factor))));
        }
        if required.is_empty() && prohibited.is_empty() && msm <= 1 && optional.len() > 1 {
            let factors = (0..=optional.len() as i32).map(coord).collect();
            return Ok(Some(Box::new(DisjunctionSumScorer::new(optional, factors))));
        }
        if msm < 0 {
            // BooleanScorer2's IllegalArgumentException.
            return Err(misuse(
                "BooleanScorer2 with a negative minimumNumberShouldMatch",
            ));
        }
        let clauses = Clauses {
            required,
            prohibited,
            optional,
        };
        Ok(Some(Box::new(BooleanScorer2::new(msm, clauses, coord))))
    }

    /// `false` when any clause is `MUST`: `scorer` then never returns a
    /// `BooleanScorer`.
    fn scores_out_of_order(&self) -> bool {
        self.clauses
            .iter()
            .all(|clause| clause.occur != Occur::Must)
    }

    /// `BooleanWeight.explain(context, doc)`.
    #[expect(
        clippy::float_cmp,
        reason = "Java's `coordFactor == 1.0f`, an exact comparison"
    )]
    fn explain(&self, leaf: &dyn LeafReaderView, doc: i32) -> Result<Explanation, SearchError> {
        let mut details = Vec::new();
        let mut coord = 0;
        let mut sum = 0.0_f32;
        let mut fail = false;
        let mut should_match_count = 0;
        for clause in &self.clauses {
            let required = clause.occur == Occur::Must;
            if clause.weight.scorer(leaf, true, true)?.is_none() {
                if required {
                    fail = true;
                    details.push(plain(
                        0.0,
                        format!("no match on required clause ({})", clause.text),
                        Vec::new(),
                    ));
                }
                continue;
            }
            let e = clause.weight.explain(leaf, doc)?;
            if is_match(&e) {
                if clause.occur == Occur::MustNot {
                    details.push(plain(
                        0.0,
                        format!("match on prohibited clause ({})", clause.text),
                        vec![e],
                    ));
                    fail = true;
                } else {
                    sum += e.value;
                    coord += 1;
                    details.push(e);
                }
                if clause.occur == Occur::Should {
                    should_match_count += 1;
                }
            } else if required {
                details.push(plain(
                    0.0,
                    format!("no match on required clause ({})", clause.text),
                    vec![e],
                ));
                fail = true;
            }
        }
        if fail {
            return Ok(Explanation {
                value: 0.0,
                description: "Failure to meet condition(s) of required/prohibited clause(s)"
                    .to_owned(),
                matched: Some(false),
                details,
            });
        }
        if should_match_count < self.minimum_should_match {
            return Ok(Explanation {
                value: 0.0,
                description: format!(
                    "Failure to match minimum number of optional clauses: {}",
                    self.minimum_should_match
                ),
                matched: Some(false),
                details,
            });
        }
        let matched = 0 < coord;
        let sum_expl = Explanation {
            value: sum,
            description: "sum of:".to_owned(),
            matched: Some(matched),
            details,
        };
        let coord_factor = if self.disable_coord {
            1.0
        } else {
            Self::coord(coord, self.max_coord)
        };
        if coord_factor == 1.0 {
            return Ok(sum_expl);
        }
        let coord_expl = plain(
            coord_factor,
            format!("coord({coord}/{})", self.max_coord),
            Vec::new(),
        );
        Ok(Explanation {
            value: sum * coord_factor,
            description: "product of:".to_owned(),
            matched: Some(matched),
            details: vec![sum_expl, coord_expl],
        })
    }
}

/// A plain `Explanation(value, description)` with `details`.
fn plain(value: f32, description: String, details: Vec<Explanation>) -> Explanation {
    Explanation {
        value,
        description,
        matched: None,
        details,
    }
}

/// `Explanation.isMatch()`: the `ComplexExplanation` flag, else
/// `0.0f < value`.
fn is_match(explanation: &Explanation) -> bool {
    explanation.matched.unwrap_or(0.0 < explanation.value)
}

#[cfg(test)]
#[expect(clippy::float_cmp, reason = "the expected values are exact")]
mod tests {
    //! Replays the `boolean` and `boolean-norm` rows of
    //! `lucene-scoring-vectors.tsv`, which `ScoringVectors.java` printed from
    //! Lucene's own `BooleanWeight` and scorers inside the pinned image,
    //! over `FixedQuery` clauses: weights whose value, cost, documents and
    //! per-document scores are given. The fakes below are that class's
    //! port, `advance` included (it always steps at least once).

    use std::cell::Cell;
    use std::rc::Rc;

    use super::{BooleanWeight, ClauseWeight};
    use crate::index::lucene::codec::field_infos::FieldInfo;
    use crate::index::lucene::search::api::{
        BinaryValues, DocIdSetIterator, Explanation, LeafReaderView, NO_MORE_DOCS, NumericValues,
        Occur, Scorer, SearchError, SortedSetValues, SortedValues, TermsEnum, Weight,
    };
    use crate::index::lucene::search::scoring::similarity::normalization::normalization_norm;
    use crate::index::lucene::segment_reader::StoredDocument;

    type Received = Rc<Cell<(f32, f32)>>;

    /// The one leaf, `docBase` 0: the fixed scorers ignore it.
    struct Leaf;

    impl LeafReaderView for Leaf {
        fn max_doc(&self) -> i32 {
            12
        }
        fn doc_base(&self) -> i32 {
            0
        }
        fn is_live(&self, _doc: i32) -> bool {
            true
        }
        fn field(&self, _name: &str) -> Option<&FieldInfo> {
            None
        }
        fn terms(&self, _field: &str) -> Result<Option<Box<dyn TermsEnum + '_>>, SearchError> {
            Ok(None)
        }
        fn norms(&self, _field: &str) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
            Ok(None)
        }
        fn numeric_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn NumericValues + '_>>, SearchError> {
            Ok(None)
        }
        fn binary_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn BinaryValues + '_>>, SearchError> {
            Ok(None)
        }
        fn sorted_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn SortedValues + '_>>, SearchError> {
            Ok(None)
        }
        fn sorted_set_doc_values(
            &self,
            _field: &str,
        ) -> Result<Option<Box<dyn SortedSetValues + '_>>, SearchError> {
            Ok(None)
        }
        fn document(&self, _doc: i32) -> Result<StoredDocument, SearchError> {
            Err(SearchError::NotBuilt("no stored fields in the fake leaf"))
        }
    }

    /// `FixedQuery`'s weight; records the `normalize` arguments.
    struct FixedWeight {
        value: f32,
        cost: i64,
        docs: Vec<i32>,
        scores: Vec<f32>,
        received: Received,
    }

    impl Weight for FixedWeight {
        fn value_for_normalization(&self) -> f32 {
            self.value
        }
        fn normalize(&mut self, norm: f32, top_level_boost: f32) {
            self.received.set((norm, top_level_boost));
        }
        fn scorer<'a>(
            &'a self,
            _leaf: &'a dyn LeafReaderView,
            _in_order: bool,
            _top_scorer: bool,
        ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError> {
            Ok(Some(Box::new(FixedScorer {
                weight: self,
                at: -1,
            })))
        }
        fn scores_out_of_order(&self) -> bool {
            false
        }
        fn explain(
            &self,
            _leaf: &dyn LeafReaderView,
            _doc: i32,
        ) -> Result<Explanation, SearchError> {
            Err(SearchError::NotBuilt("FixedQuery has no explanation"))
        }
    }

    /// `FixedQuery.FixedScorer`.
    struct FixedScorer<'a> {
        weight: &'a FixedWeight,
        at: i32,
    }

    impl DocIdSetIterator for FixedScorer<'_> {
        fn doc_id(&self) -> i32 {
            if self.at < 0 {
                -1
            } else if self.at as usize >= self.weight.docs.len() {
                NO_MORE_DOCS
            } else {
                self.weight.docs[self.at as usize]
            }
        }
        fn next_doc(&mut self) -> Result<i32, SearchError> {
            self.at += 1;
            Ok(self.doc_id())
        }
        fn advance(&mut self, target: i32) -> Result<i32, SearchError> {
            loop {
                let doc = self.next_doc()?;
                if doc >= target {
                    return Ok(doc);
                }
            }
        }
        fn cost(&self) -> i64 {
            self.weight.cost
        }
    }

    impl Scorer for FixedScorer<'_> {
        fn score(&mut self) -> Result<f32, SearchError> {
            Ok(self.weight.scores[self.at as usize])
        }
        fn freq(&self) -> i32 {
            1
        }
    }

    fn float(hex: &str) -> f32 {
        f32::from_bits(u32::from_str_radix(hex, 16).expect("float bits"))
    }

    fn bits(value: f32) -> String {
        format!("{:08x}", value.to_bits())
    }

    fn occur(symbol: &str) -> Occur {
        match symbol {
            "+" => Occur::Must,
            "-" => Occur::MustNot,
            _ => Occur::Should,
        }
    }

    fn fixed(value: f32, cost: i64, docs: Vec<i32>, scores: Vec<f32>) -> (FixedWeight, Received) {
        let received = Rc::new(Cell::new((f32::NAN, f32::NAN)));
        let weight = FixedWeight {
            value,
            cost,
            docs,
            scores,
            received: received.clone(),
        };
        (weight, received)
    }

    /// `occur/value/cost[/doc=score|...]`.
    fn clause(text: &str) -> ClauseWeight<'static> {
        let mut parts = text.splitn(4, '/');
        let symbol = parts.next().expect("occur");
        let value = float(parts.next().expect("value"));
        let cost = parts.next().expect("cost").parse().expect("cost");
        let (mut docs, mut scores) = (Vec::new(), Vec::new());
        if let Some(list) = parts.next() {
            for pair in list.split('|') {
                let (doc, score) = pair.split_once('=').expect("doc=score");
                docs.push(doc.parse().expect("doc"));
                scores.push(float(score));
            }
        }
        ClauseWeight {
            weight: Box::new(fixed(value, cost, docs, scores).0),
            occur: occur(symbol),
            text: text.to_owned(),
        }
    }

    /// `IndexSearcher.search(query, recorder)` over the fixed leaf:
    /// `createNormalizedWeight`, then the scorer's documents in collection
    /// order.
    fn replay_boolean(input: &str) -> String {
        let mut fields = input.splitn(4, ';');
        let mode = fields.next().expect("mode");
        let disable_coord = fields.next().expect("disableCoord") == "true";
        let msm = fields.next().expect("msm").parse().expect("msm");
        let clauses = fields
            .next()
            .expect("clauses")
            .split(' ')
            .map(clause)
            .collect();
        let mut weight = BooleanWeight::from_weights(clauses, disable_coord, msm, 1.0);
        let norm = normalization_norm(weight.value_for_normalization());
        weight.normalize(norm, 1.0);
        let in_order = match mode {
            "in" => true,
            "out" => false,
            other => panic!("mode {other}"),
        };
        let mut collected = Vec::new();
        if let Some(mut scorer) = weight.scorer(&Leaf, in_order, true).expect("scorer") {
            loop {
                let doc = scorer.next_doc().expect("next_doc");
                if doc == NO_MORE_DOCS {
                    break;
                }
                let score = scorer.score().expect("score");
                collected.push(format!("{doc}={}", bits(score)));
            }
        }
        if collected.is_empty() {
            "-".to_owned()
        } else {
            collected.join(",")
        }
    }

    /// `top-boost;occur:value,...;sub-boost;occur:value,...`: the nested
    /// weight is the top's last clause.
    fn replay_boolean_norm(input: &str) -> String {
        let parts: Vec<&str> = input.split(';').collect();
        let mut received = Vec::new();
        let mut leaves = |text: &str| -> Vec<ClauseWeight<'static>> {
            text.split(',')
                .map(|leaf| {
                    let (symbol, value) = leaf.split_once(':').expect("occur:value");
                    let (weight, cell) = fixed(float(value), 1, Vec::new(), Vec::new());
                    received.push(cell);
                    ClauseWeight {
                        weight: Box::new(weight),
                        occur: occur(symbol),
                        text: leaf.to_owned(),
                    }
                })
                .collect()
        };
        let mut top = leaves(parts[1]);
        let sub = BooleanWeight::from_weights(leaves(parts[3]), false, 0, float(parts[2]));
        top.push(ClauseWeight {
            weight: Box::new(sub),
            occur: Occur::Should,
            text: String::new(),
        });
        let mut weight = BooleanWeight::from_weights(top, false, 0, float(parts[0]));
        let v = weight.value_for_normalization();
        let norm = normalization_norm(v);
        weight.normalize(norm, 1.0);
        let mut out = vec![bits(v), bits(received[0].get().0)];
        out.extend(received.iter().map(|cell| bits(cell.get().1)));
        out.join(";")
    }

    #[test]
    fn every_boolean_row_reproduces_bit_for_bit() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lucene-scoring-vectors.tsv");
        let text = std::fs::read_to_string(&path).expect("the scoring vectors");
        let mut counts = [0_usize; 2];
        let mut failures = Vec::new();
        for (at, line) in text.lines().enumerate() {
            let mut fields = line.split('\t');
            let (Some(kind), Some(input), Some(expected)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let actual = match kind {
                "boolean" => {
                    counts[0] += 1;
                    replay_boolean(input)
                }
                "boolean-norm" => {
                    counts[1] += 1;
                    replay_boolean_norm(input)
                }
                _ => continue,
            };
            if actual != expected {
                failures.push(format!(
                    "line {}: {input}\n  expected {expected}\n  got      {actual}",
                    at + 1
                ));
            }
        }
        assert!(
            failures.is_empty(),
            "{} rows diverge:\n{}",
            failures.len(),
            failures
                .iter()
                .take(10)
                .cloned()
                .collect::<Vec<_>>()
                .join("\n")
        );
        assert_eq!(counts, [1200, 300]);
    }

    /// The vectors' `minimumNumberShouldMatch` stops at 2, so `mmStack`
    /// holds one scorer; with `mm = 3` and costly scorers that run out
    /// first, its shifting and refilling from the heap must still yield
    /// exactly the documents at least three lists hold, with their counts.
    #[test]
    fn min_should_match_refills_its_stack() {
        let lists: [(i64, &[i32]); 5] = [
            (50, &[1, 2]),
            (40, &[2, 3, 7]),
            (30, &[1, 2, 3, 5, 7, 9]),
            (20, &[2, 3, 5, 7, 9, 11]),
            (10, &[1, 3, 5, 9, 11, 13]),
        ];
        let weights: Vec<FixedWeight> = lists
            .iter()
            .map(|(cost, docs)| fixed(1.0, *cost, docs.to_vec(), vec![1.0; docs.len()]).0)
            .collect();
        let scorers = weights
            .iter()
            .map(|weight| weight.scorer(&Leaf, true, false).expect("s").expect("s"))
            .collect();
        let mut scorer = super::disjunction::MinShouldMatchSumScorer::new(scorers, 3, None);
        let mut found = Vec::new();
        while scorer.next_doc().expect("next") != NO_MORE_DOCS {
            found.push((scorer.doc_id(), scorer.freq()));
        }
        let mut expected = Vec::new();
        for doc in 0..16 {
            let count = lists.iter().filter(|(_, docs)| docs.contains(&doc)).count() as i32;
            if count >= 3 {
                expected.push((doc, count));
            }
        }
        assert_eq!(found, expected);
    }

    /// A weight whose explanation is a fixed value on its documents.
    struct Explained(FixedWeight, f32);

    impl Weight for Explained {
        fn value_for_normalization(&self) -> f32 {
            1.0
        }
        fn normalize(&mut self, _norm: f32, _top_level_boost: f32) {}
        fn scorer<'a>(
            &'a self,
            leaf: &'a dyn LeafReaderView,
            in_order: bool,
            top_scorer: bool,
        ) -> Result<Option<Box<dyn Scorer + 'a>>, SearchError> {
            self.0.scorer(leaf, in_order, top_scorer)
        }
        fn scores_out_of_order(&self) -> bool {
            false
        }
        fn explain(
            &self,
            _leaf: &dyn LeafReaderView,
            doc: i32,
        ) -> Result<Explanation, SearchError> {
            let value = if self.0.docs.contains(&doc) {
                self.1
            } else {
                0.0
            };
            Ok(super::plain(value, format!("leaf {value}"), Vec::new()))
        }
    }

    #[test]
    fn explain_follows_boolean_weight() {
        let leaf = |docs: &[i32], value: f32, occur| ClauseWeight {
            weight: Box::new(Explained(fixed(1.0, 1, docs.to_vec(), Vec::new()).0, value)),
            occur,
            text: format!("q{value}"),
        };
        let weight = BooleanWeight::from_weights(
            vec![
                leaf(&[1, 2], 0.5, Occur::Should),
                leaf(&[2], 0.25, Occur::Should),
                leaf(&[3], 1.0, Occur::MustNot),
            ],
            false,
            0,
            1.0,
        );
        let one = weight.explain(&Leaf, 1).expect("explain");
        assert_eq!((one.value, one.description.as_str()), (0.25, "product of:"));
        assert_eq!(one.matched, Some(true));
        assert_eq!(one.details[0].description, "sum of:");
        assert_eq!(one.details[0].value, 0.5);
        assert_eq!(one.details[1].description, "coord(1/2)");
        let two = weight.explain(&Leaf, 2).expect("explain");
        assert_eq!((two.value, two.description.as_str()), (0.75, "sum of:"));
        let three = weight.explain(&Leaf, 3).expect("explain");
        assert_eq!(three.matched, Some(false));
        assert_eq!(
            three.description,
            "Failure to meet condition(s) of required/prohibited clause(s)"
        );
        assert_eq!(
            three.details[0].description,
            "match on prohibited clause (q1)"
        );
        let none = weight.explain(&Leaf, 0).expect("explain");
        assert_eq!((none.value, none.matched), (0.0, Some(false)));
        assert_eq!(none.details[1].description, "coord(0/2)");
    }
}
