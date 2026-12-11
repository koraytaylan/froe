//! `LucenePropertyIndex` and compatVersion 1's `LuceneIndex`: discovery
//! and planning, the property and full-text Lucene queries, paging and
//! the cursor, and the auxiliary features (excerpts, facets, spellcheck,
//! suggest, similar and native queries).
//!
//! QI §3, §4 and §6 and QE §6.5–§6.6 specify it. Each child is filled by
//! the task of plan 0013 its module comment names:
//!
//! * `planner` — which definitions apply to a filter, their statistics,
//!   costs and plans (QI §3.1–§3.4, QE §6.5.1–§6.5.3; 1354);
//! * `request` — the Lucene query of the property restrictions, the sort
//!   and native queries (QI §3.5, §3.6.1, §6.7; 1355, 1364);
//! * `fulltext` — the Lucene query of a full-text constraint
//!   (QI §4.3–§4.5; 1356);
//! * `cursor` — `LucenePropertyIndex` as a `QueryIndex`: the plan text,
//!   batches, paths, the hybrid property rows, the score and explanation
//!   columns, and compatVersion 1 (QI §3.6–§3.9, §6.8; 1357, 1358);
//! * `auxiliary` — the [`LuceneFeature`]s: excerpts, facets, spellcheck,
//!   suggest and similar (QI §6.2–§6.6; 1311, 1359–1363).
//!
//! This module holds the one interface of the layer, [`LuceneFeature`],
//! frozen by task 1310: the cursor and the request builder reach each
//! auxiliary feature through it without depending on the feature.

use crate::index::lucene::search::api::{LeafReaderView, Query};
use crate::query::QueryError;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{IndexPlan, IndexRow, QueryContext};

pub(crate) mod auxiliary;
pub(crate) mod cursor;
pub(crate) mod fulltext;
pub(crate) mod planner;
pub(crate) mod request;

/// One document the Lucene query matched, as the cursor collected it:
/// Oak's `ScoreDoc` split into the reader leaf and the leaf's document.
#[allow(
    dead_code,
    reason = "frozen by task 1310; the cursor (1357) and the auxiliary features (1359–1363) use it"
)]
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LuceneHit {
    /// The leaf's ordinal in the searcher's reader, in `segments_N` order
    /// (QI §5.1, §6.9).
    pub(crate) leaf: usize,
    /// The document within that leaf; Oak's top-level `ScoreDoc.doc` is
    /// this plus the leaf's [`LeafReaderView::doc_base`].
    pub(crate) doc: i32,
    /// `ScoreDoc.score`, the Java `float` the scorer produced (QI §5).
    pub(crate) score: f32,
}

/// An auxiliary result feature of the Lucene index (QI §6): how the
/// cursor and the request builder reach excerpts, facets, spellcheck,
/// suggest, similar and native queries without depending on them.
///
/// The query engine asks for a feature through the restrictions it adds
/// to the filter (QI §6.1): `rep:excerpt` and `rep:facet` with the column
/// name, and `native*lucene` with `spellcheck?term=…`, `suggest?term=…`,
/// `mlt?…` or a native query string. A feature answers only filters it
/// [`wants`](LuceneFeature::wants); every other hook is called only for
/// those, and a hook the feature does not serve keeps its default, which
/// does nothing.
///
/// The filter of every hook but `wants` is the plan's
/// ([`IndexPlan::filter`]), as Oak's `LucenePropertyIndex` reads
/// `plan.getFilter()`. `leaves` is the searcher's reader over `:data`, its
/// leaves in `segments_N` order (QI §6.9); a [`LuceneHit::leaf`] indexes it.
#[allow(
    dead_code,
    reason = "frozen by task 1310; the request (1355), the cursor (1357) and the auxiliary features (1359–1364) implement and call it"
)]
pub(crate) trait LuceneFeature {
    /// Whether the feature serves `filter`: its restriction is present
    /// (QI §6.1).
    fn wants(&self, filter: &Filter) -> bool;

    /// The Lucene query the feature contributes to `getLuceneRequest`:
    /// `mlt?` (similar, QI §6.6) and a native query (QI §6.7). The request
    /// builder combines it with the full-text constraint as Oak does.
    ///
    /// `leaves` is `None` where Oak passes a `null` reader: the plan text
    /// of `getFulltextRequestString` (QI §6.1). There the `mlt?`,
    /// `spellcheck?` and `suggest?` branches contribute nothing (`Ok(None)`)
    /// and a native parse error is returned, failing the `EXPLAIN`. During
    /// execution the cursor turns an error into no rows, as Oak's
    /// `loadDocs` catches it (QI §3.7, §6.4–§6.7).
    fn query(
        &self,
        plan: &IndexPlan,
        leaves: Option<&[&dyn LeafReaderView]>,
        cx: &QueryContext<'_>,
    ) -> Result<Option<Query>, QueryError> {
        let _ = (plan, leaves, cx);
        Ok(None)
    }

    /// The rows of a feature that answers without searching `:data` for
    /// documents: spellcheck (QI §6.4) and suggest (QI §6.5), each row
    /// virtual (`IndexRow::is_virtual`), in the feature's order, as one
    /// batch. `None` when the feature does not replace the search.
    ///
    /// An error is turned into no rows by the cursor, as Oak's `loadDocs`
    /// catches it.
    fn virtual_rows(
        &self,
        plan: &IndexPlan,
        leaves: &[&dyn LeafReaderView],
        cx: &QueryContext<'_>,
    ) -> Result<Option<Vec<IndexRow>>, QueryError> {
        let _ = (plan, leaves, cx);
        Ok(None)
    }

    /// Adds the feature's per-hit columns to `row`: the excerpt columns
    /// (QI §6.2). `query` is the Lucene query the hits came from, as Oak
    /// hands it to the highlighters.
    fn decorate(
        &self,
        hit: &LuceneHit,
        query: &Query,
        plan: &IndexPlan,
        leaves: &[&dyn LeafReaderView],
        row: &mut IndexRow,
        cx: &QueryContext<'_>,
    ) -> Result<(), QueryError> {
        let _ = (hit, query, plan, leaves, row, cx);
        Ok(())
    }

    /// Adds the feature's columns computed over every match of `query`,
    /// not one hit: the facet columns (QI §6.3), the same value on every
    /// row. Oak counts them with its own collector over the whole query
    /// (`FacetHelper.getFacets`), not over the batches the cursor pages.
    fn summarize(
        &self,
        query: &Query,
        plan: &IndexPlan,
        leaves: &[&dyn LeafReaderView],
        row: &mut IndexRow,
        cx: &QueryContext<'_>,
    ) -> Result<(), QueryError> {
        let _ = (query, plan, leaves, row, cx);
        Ok(())
    }
}
