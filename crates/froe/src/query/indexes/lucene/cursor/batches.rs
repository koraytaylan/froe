//! `LuceneResultRowIterator.loadDocs` and `convertToRow` (QI §3.7.1,
//! §5.2): the request, the batches of 50, 100, 200 … 100000 hits paged
//! with `searchAfter`, each hit's stored `:path`, its transformation and
//! the path restriction, the explanation and the features' per-hit and
//! per-batch hooks.
//!
//! Ported from oak-lucene 1.90.0's `LucenePropertyIndex.query` (the
//! anonymous `LuceneResultRowIterator`), `getLuceneRequest`'s order of
//! work and `PathStoredFieldVisitor`, and oak-search's
//! `FulltextIndex.shouldInclude` and `getPathRestriction` (Apache-2.0,
//! `jackrabbit-oak-1.90.0`).
//!
//! **What `loadDocs` catches.** Everything inside its `try` — building the
//! request, searching, the rerank, the explanation, reading a document —
//! is caught by `catch (Exception e)`, logged, and ends the batch: the rows
//! queued before stay queued and `lastDoc` becomes the last hit handled,
//! so a later call searches on after it; a call that queues nothing ends
//! the cursor. A `java.lang.Error` is not an `Exception` and escapes, and
//! froe's refusals are raised too ([`super::escapes`]).
//!
//! **Sentinels.** A page can end in `HitQueue` sentinels (doc
//! `Integer.MAX_VALUE`, score `-Infinity`; QI §5.7.1). Oak explains them
//! when asked (QI §5.8: over one leaf that can throw
//! `ArrayIndexOutOfBoundsException`), and `convertToRow` reads the
//! document, which `BaseCompositeReader.document` rejects with an
//! `IllegalArgumentException`: either is caught as above.

use std::collections::{HashSet, VecDeque};

use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::search::api::{ConstantScoreInner, LeafReaderView, Query, SearchError};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::searcher::{
    FieldDoc, IndexSearcher, ScoreDoc, SortField,
};
use crate::index::lucene::writer::StoredValue;
use crate::query::QueryError;
use crate::query::indexes::lucene::auxiliary::facets::Facets;
use crate::query::indexes::lucene::auxiliary::similar::Similar;
use crate::query::indexes::lucene::auxiliary::spellcheck::Spellcheck;
use crate::query::indexes::lucene::auxiliary::suggest::Suggest;
use crate::query::indexes::lucene::fulltext::full_text_query;
use crate::query::indexes::lucene::planner::PlanResult;
use crate::query::indexes::lucene::request::native::Native;
use crate::query::indexes::lucene::request::{
    Features as RequestFeatures, RequestInput, RequestReader, lucene_request,
};
use crate::query::indexes::lucene::{LuceneFeature, LuceneHit};
use crate::query::indexes::property::{
    ILLEGAL_ARGUMENT_EXCEPTION, is_ancestor, parent_path, relativize, unreadable,
};
use crate::query::model::filter::PathRestriction;
use crate::query::model::index_api::{IndexPlan, IndexRow, QueryContext};
use crate::query::model::values::PropertyValue;
use crate::query::model::values::conversion::BinaryContent;

use super::{
    Definition, EXPLANATION_COLUMN, Features, PathTransform, ResultRow, escapes, open_data,
    search_exception,
};

/// `LUCENE_QUERY_BATCH_SIZE`.
const FIRST_BATCH: i32 = 50;

/// The largest batch: `Math.min(nextBatchSize * 2L, 100000)`.
const LARGEST_BATCH: i64 = 100_000;

/// `FieldNames.PATH`.
const PATH_FIELD: &str = ":path";

/// The full-text parse thread's stack beyond its nesting: the caller's own
/// frames.
const STACK_BASE: usize = 4 * 1024 * 1024;

/// The stack per nesting level of the standard parser, its processors and
/// the outer tree (`Settings::nesting_depth_limit` levels).
const STACK_PER_LEVEL: usize = 256 * 1024;

/// The request a plan executes, built once (module docs of [`super`]).
enum Prepared {
    /// A `Query` to page.
    Query(Query),
    /// A spellcheck or suggest request: the feature's virtual rows, one
    /// batch.
    Virtual,
    /// An index without `:data`, whose searcher is empty: no hits.
    Nothing,
}

/// Where the next `searchAfter` starts: the last hit handled.
#[derive(Clone)]
enum After {
    /// An unsorted search's `ScoreDoc`.
    Score(ScoreDoc),
    /// A sorted search's `FieldDoc`.
    Field(FieldDoc),
}

/// One `ScoreDoc` of a batch.
struct Hit {
    /// The global document.
    doc: i32,
    /// Its score.
    score: f32,
    /// The hit as `searchAfter` takes it.
    after: After,
}

/// The paging state of the row iterator.
struct Paging {
    /// `lastDoc`.
    last_doc: Option<After>,
    /// `nextBatchSize`.
    next_batch_size: i32,
    /// `noDocs`.
    no_docs: bool,
    /// `seenPaths`: the transformed paths returned so far.
    seen_paths: HashSet<String>,
}

/// The `LuceneResultRowIterator` of one executed plan.
pub(super) struct Pager<'a> {
    /// The plan, detached from the planner's result.
    plan: IndexPlan,
    /// The plan's definition.
    definition: Definition<'a>,
    /// `:data`, reopened per batch; `None` without it.
    directory: Option<OakDirectory<'a>>,
    /// The request, or what building it threw.
    prepared: Result<Prepared, QueryError>,
    /// `getSort(plan)`.
    sort: Option<Vec<SortField>>,
    /// The native feature, whose per-hit hook the batches call.
    native: Native,
    /// The similarity feature: its per-hit hook and its rerank.
    similar: Similar,
    /// The facet feature's settings and `oak.facet.fields`, when the
    /// filter asks for facets.
    facets: Option<(
        crate::query::indexes::lucene::auxiliary::facets::FacetSettings,
        Vec<String>,
    )>,
    /// The facet columns, once counted.
    facet_cache: Option<Vec<(String, Option<PropertyValue>)>>,
    /// `transformPath`.
    transform: PathTransform,
    /// Whether `oak:scoreExplanation` is restricted to IS NOT NULL.
    add_explain: bool,
    /// The paging state.
    paging: Paging,
    /// The query's context.
    cx: QueryContext<'a>,
}

impl<'a> Pager<'a> {
    /// The iterator of `plan`, whose definition is `definition`, sorted by
    /// `sort`.
    ///
    /// # Errors
    ///
    /// The definition's analyzer cannot be built, or `:data` cannot be
    /// reopened, both of which the planner's opening of the index rules out
    /// but for a failing store; an exception building the request is kept
    /// for the first `loadDocs`.
    pub(super) fn new(
        plan: &IndexPlan,
        definition: Definition<'a>,
        sort: Option<Vec<SortField>>,
        result: &PlanResult,
        cx: &QueryContext<'a>,
        binaries: &dyn BinaryContent,
    ) -> Result<Self, QueryError> {
        let plan = detach(plan);
        let directory = open_data(&definition, cx)?;
        let (prepared, native, similar, facet_settings) = {
            let features = definition.features(&plan.filter)?;
            let prepared = prepare(
                &plan,
                &definition,
                &features,
                directory.as_ref(),
                binaries,
                cx,
            )?;
            let Features {
                native,
                similar,
                facets,
                ..
            } = features;
            (prepared, native, similar, facets)
        };
        let restriction = plan.filter.property_restriction(EXPLANATION_COLUMN);
        let add_explain = restriction
            .is_some_and(crate::query::model::filter::PropertyRestriction::is_not_null_restriction);
        Ok(Self {
            transform: PathTransform::of(result),
            facets: facet_settings.map(|settings| (settings, result.facet_fields.clone())),
            facet_cache: None,
            add_explain,
            plan,
            definition,
            directory,
            prepared,
            sort,
            native,
            similar,
            paging: Paging {
                last_doc: None,
                next_batch_size: FIRST_BATCH,
                no_docs: false,
                seen_paths: HashSet::new(),
            },
            cx: *cx,
        })
    }

    /// `loadDocs()`: queues the next batch's rows, `true` when it queued
    /// any.
    ///
    /// # Errors
    ///
    /// What escapes `loadDocs`' `catch (Exception e)`: a `java.lang.Error`
    /// or froe's refusal.
    pub(super) fn load_docs(
        &mut self,
        queue: &mut VecDeque<ResultRow>,
    ) -> Result<bool, QueryError> {
        if self.paging.no_docs {
            return Ok(false);
        }
        let mut last_doc_to_record = None;
        let outcome = match &self.prepared {
            Err(error) => Err(error.clone()),
            Ok(Prepared::Nothing) => Ok(()),
            Ok(Prepared::Virtual) => {
                self.paging.no_docs = true;
                self.virtual_rows(queue)
            }
            Ok(Prepared::Query(query)) => {
                let query = query.clone();
                self.search(&query, queue, &mut last_doc_to_record)
            }
        };
        if let Err(error) = outcome
            && escapes(&error)
        {
            return Err(error.while_iterating());
        }
        if let Some(last) = last_doc_to_record {
            self.paging.last_doc = Some(last);
        }
        Ok(!queue.is_empty())
    }

    /// The reader over `:data`, opened afresh (Oak's index node per
    /// batch); `None` without `:data`.
    fn reader(&self) -> Result<Option<IndexReaderView<'_>>, QueryError> {
        let Some(directory) = &self.directory else {
            return Ok(None);
        };
        IndexReaderView::open(directory).map_err(|error| reopen_failure(&error))
    }

    /// The spellcheck or suggest feature's rows (`loadDocs`' other two
    /// branches): virtual, in the feature's order.
    fn virtual_rows(&self, queue: &mut VecDeque<ResultRow>) -> Result<(), QueryError> {
        let reader = self.reader()?;
        let leaves: Vec<_> = reader.iter().flat_map(IndexReaderView::leaves).collect();
        let leaves: Vec<&dyn LeafReaderView> = leaves
            .iter()
            .map(|leaf| leaf as &dyn LeafReaderView)
            .collect();
        let lucene = &self.definition.lucene;
        let function = || lucene.function_name.clone();
        let spellcheck = Spellcheck::new(&lucene.definition, &lucene.rules, function())?;
        let suggest = Suggest::new(&lucene.definition, &lucene.rules, function())?;
        for feature in [&spellcheck as &dyn LuceneFeature, &suggest] {
            if !feature.wants(&self.plan.filter) {
                continue;
            }
            if let Some(rows) = feature.virtual_rows(&self.plan, &leaves, &self.cx)? {
                queue.extend(rows.into_iter().map(|row| ResultRow {
                    row,
                    faceted: false,
                }));
            }
            break;
        }
        Ok(())
    }

    /// The `Query` branch of `loadDocs`: search, then search on after the
    /// last hit while a non-empty batch queues nothing.
    fn search(
        &mut self,
        query: &Query,
        queue: &mut VecDeque<ResultRow>,
        last_doc_to_record: &mut Option<After>,
    ) -> Result<(), QueryError> {
        let Some(directory) = &self.directory else {
            return Ok(());
        };
        let reader = IndexReaderView::open(directory)
            .map_err(|error| reopen_failure(&error))?
            .ok_or_else(|| reopen_failure(&SearchError::Corrupt("no commit".to_owned())))?;
        let searcher = IndexSearcher::new(&reader, self.cx.settings.boolean_clause_limit);
        let leaves: Vec<&dyn LeafReaderView> = searcher
            .leaves()
            .iter()
            .map(|leaf| leaf as &dyn LeafReaderView)
            .collect();
        let paging = &mut self.paging;
        let decorators: Vec<&dyn LuceneFeature> =
            [&self.native as &dyn LuceneFeature, &self.similar]
                .into_iter()
                .filter(|feature| feature.wants(&self.plan.filter))
                .collect();
        loop {
            let n = paging.next_batch_size;
            let mut hits = page(
                &searcher,
                query,
                self.sort.as_deref(),
                paging.last_doc.as_ref(),
                n,
            )?;
            paging.next_batch_size =
                i32::try_from((i64::from(n) * 2).min(LARGEST_BATCH)).unwrap_or(i32::MAX);
            let early_stop = rerank(&self.similar, &self.plan, &searcher, &leaves, &mut hits)?;
            for hit in &hits {
                let mut extra = IndexRow {
                    path: String::new(),
                    columns: Vec::new(),
                    is_virtual: false,
                };
                if !decorators.is_empty() {
                    let lucene_hit = lucene_hit(&searcher, hit)?;
                    for feature in &decorators {
                        feature.decorate(
                            &lucene_hit,
                            query,
                            &self.plan,
                            &leaves,
                            &mut extra,
                            &self.cx,
                        )?;
                    }
                }
                let explanation = if self.add_explain {
                    Some(
                        searcher
                            .explain(query, hit.doc)
                            .map_err(|error| search_exception(&error))?
                            .to_string(),
                    )
                } else {
                    None
                };
                let converted = convert_to_row(
                    &searcher,
                    hit,
                    explanation,
                    &self.plan,
                    &self.transform,
                    &mut paging.seen_paths,
                )?;
                if let Some(mut row) = converted {
                    row.row.columns.extend(extra.columns);
                    queue.push_back(row);
                }
                *last_doc_to_record = Some(hit.after.clone());
            }
            if early_stop {
                paging.no_docs = true;
                return Ok(());
            }
            if queue.is_empty() && !hits.is_empty() {
                paging.last_doc.clone_from(last_doc_to_record);
            } else {
                return Ok(());
            }
        }
    }

    /// Adds the facet columns to a Lucene document's `row`
    /// (`IndexResultRow.getValue` through the facet provider), counting
    /// them on the first row and copying them after, as Oak's provider
    /// caches them. An error is not cached: the next row counts again.
    ///
    /// # Errors
    ///
    /// What counting raises (`RuntimeException` around the cause).
    pub(super) fn facet_columns(
        &mut self,
        row: &mut IndexRow,
        cx: &QueryContext<'_>,
    ) -> Result<(), QueryError> {
        let Some((settings, fields)) = &self.facets else {
            return Ok(());
        };
        if self.facet_cache.is_none() {
            let Ok(Prepared::Query(query)) = &self.prepared else {
                return Ok(());
            };
            let facets = Facets::new(
                &self.definition.lucene.definition,
                *settings,
                fields.clone(),
            );
            let mut counted = IndexRow {
                path: String::new(),
                columns: Vec::new(),
                is_virtual: false,
            };
            facets.summarize(query, &self.plan, &[], &mut counted, cx)?;
            self.facet_cache = Some(counted.columns);
        }
        row.columns
            .extend(self.facet_cache.iter().flatten().cloned());
        Ok(())
    }
}

/// One batch: `searcher.search(query, n)` or `searchAfter(lastDoc, query,
/// n)`, with `sort` when the plan has one (`TopFieldDocs` without scores,
/// so `NaN`).
///
/// # Errors
///
/// What the search throws.
fn page(
    searcher: &IndexSearcher<'_, '_>,
    query: &Query,
    sort: Option<&[SortField]>,
    last: Option<&After>,
    n: i32,
) -> Result<Vec<Hit>, QueryError> {
    Ok(match sort {
        None => {
            let after = match last {
                Some(After::Score(after)) => Some(after),
                _ => None,
            };
            searcher
                .search(query, after, n)
                .map_err(|error| search_exception(&error))?
                .score_docs
                .into_iter()
                .map(|hit| Hit {
                    doc: hit.doc,
                    score: hit.score,
                    after: After::Score(hit),
                })
                .collect()
        }
        Some(sort) => {
            let after = match last {
                Some(After::Field(after)) => Some(after),
                _ => None,
            };
            searcher
                .search_sorted(query, after, n, sort)
                .map_err(|error| search_exception(&error))?
                .score_docs
                .into_iter()
                .map(|hit| Hit {
                    doc: hit.doc,
                    score: hit.score,
                    after: After::Field(hit),
                })
                .collect()
        }
    })
}

/// A copy of `plan` without its private data, which the cursor keeps
/// beyond the plan's borrow. The features read only its public fields.
fn detach(plan: &IndexPlan) -> IndexPlan {
    IndexPlan {
        simple_cost: plan.simple_cost,
        cost_per_execution: plan.cost_per_execution,
        cost_per_entry: plan.cost_per_entry,
        estimated_entry_count: plan.estimated_entry_count,
        sort_order: plan.sort_order.clone(),
        plan_name: plan.plan_name.clone(),
        path_prefix: plan.path_prefix.clone(),
        supports_path_restriction: plan.supports_path_restriction,
        is_fulltext_index: plan.is_fulltext_index,
        is_delayed: plan.is_delayed,
        includes_node_data: plan.includes_node_data,
        is_deprecated: plan.is_deprecated,
        property_restriction: plan.property_restriction.clone(),
        filter: plan.filter.clone(),
        private_data: None,
    }
}

/// A reader that does not reopen as the planner opened it: froe's
/// refusals stay refusals; anything else is a store that changed or
/// fails underneath, which froe does not answer.
fn reopen_failure(error: &SearchError) -> QueryError {
    let exception = search_exception(error);
    if exception.refusal.is_some() {
        return exception;
    }
    unreadable(error)
}

/// The request `plan` executes (`getLuceneRequest` with the live reader):
/// the full-text query first, then a spellcheck or suggest request, or the
/// `Query`.
///
/// # Errors
///
/// `:data` cannot be reopened; what the builders throw is kept.
fn prepare(
    plan: &IndexPlan,
    definition: &Definition<'_>,
    features: &Features<'_>,
    directory: Option<&OakDirectory<'_>>,
    binaries: &dyn BinaryContent,
    cx: &QueryContext<'_>,
) -> Result<Result<Prepared, QueryError>, QueryError> {
    let reader = match directory {
        Some(directory) => Some(
            IndexReaderView::open(directory)
                .map_err(|error| reopen_failure(&error))?
                .ok_or_else(|| reopen_failure(&SearchError::Corrupt("no commit".to_owned())))?,
        ),
        None => None,
    };
    let full_text = match full_text(plan, definition, cx) {
        Ok(full_text) => full_text,
        Err(error) => return Ok(Err(error)),
    };
    if features.spellcheck.wants(&plan.filter) || features.suggest.wants(&plan.filter) {
        return Ok(Ok(Prepared::Virtual));
    }
    let Some(reader) = &reader else {
        // Oak's searcher is an empty `MultiReader`: whatever the request,
        // nothing matches, and an exception building it is caught. Only
        // what escapes `loadDocs` is kept; the request is built as for the
        // plan text, which differs from a reader's only where Oak's would
        // throw or match nothing.
        return Ok(
            match build(plan, definition, features, full_text, None, binaries, cx) {
                Err(error) if escapes(&error) => Err(error),
                _ => Ok(Prepared::Nothing),
            },
        );
    };
    let leaves: Vec<_> = reader.leaves().collect();
    let leaves: Vec<&dyn LeafReaderView> = leaves
        .iter()
        .map(|leaf| leaf as &dyn LeafReaderView)
        .collect();
    let request_reader = RequestReader {
        view: reader,
        leaves: &leaves,
    };
    Ok(build(
        plan,
        definition,
        features,
        full_text,
        Some(request_reader),
        binaries,
        cx,
    )
    .map(Prepared::Query))
}

/// `getLuceneRequest`'s `Query` from the full-text query already built.
fn build(
    plan: &IndexPlan,
    definition: &Definition<'_>,
    features: &Features<'_>,
    full_text: Option<Query>,
    reader: Option<RequestReader<'_, '_>>,
    binaries: &dyn BinaryContent,
    cx: &QueryContext<'_>,
) -> Result<Query, QueryError> {
    let queries = features.queries();
    let request = lucene_request(RequestInput {
        plan,
        plan_result: &definition.facts,
        full_text,
        function: &RequestFeatures {
            features: &queries,
            cx,
        },
        reader,
        binaries,
    })?;
    let limit = cx.settings.boolean_clause_limit;
    if oversized(&request, limit) {
        return Err(QueryError::new(
            TOO_MANY_CLAUSES,
            format!("maxClauseCount is set to {limit}"),
        ));
    }
    Ok(request)
}

/// `BooleanQuery.TooManyClauses`.
const TOO_MANY_CLAUSES: &str = "org.apache.lucene.search.BooleanQuery$TooManyClauses";

/// Whether a `BooleanQuery` of `query` holds more than `limit` clauses:
/// the `TooManyClauses` that `BooleanQuery.add` throws while Oak builds the
/// request (an `IN` list of more values than the limit, QI §8.4 #14). The
/// request builders add the clauses without the check; the full-text and
/// native parsers check it themselves, so an oversized clause list here
/// is one `createQuery` and its siblings added, whose exception is the
/// bare `TooManyClauses`. The walk keeps its own stack: a full-text tree
/// nests as deep as the parser's bound.
fn oversized(query: &Query, limit: usize) -> bool {
    let mut pending = vec![query];
    while let Some(query) = pending.pop() {
        match query {
            Query::Boolean { clauses, .. } => {
                if clauses.len() > limit {
                    return true;
                }
                pending.extend(clauses.iter().map(|(clause, _)| clause));
            }
            Query::ConstantScore {
                inner: ConstantScoreInner::Query(inner) | ConstantScoreInner::MultiTermFilter(inner),
                ..
            } => pending.push(inner),
            _ => {}
        }
    }
    false
}

/// `getLuceneRequest(plan, augmentor, null)`: the request the plan text
/// prints (QI §3.8).
///
/// # Errors
///
/// What the builders throw, which fails the `EXPLAIN`.
pub(super) fn request(
    plan: &IndexPlan,
    definition: &Definition<'_>,
    features: &Features<'_>,
    binaries: &dyn BinaryContent,
    cx: &QueryContext<'_>,
) -> Result<Query, QueryError> {
    let full_text = full_text(plan, definition, cx)?;
    build(plan, definition, features, full_text, None, binaries, cx)
}

/// `getFullTextQuery(plan, ft, analyzer, augmentor)` when the filter has a
/// full-text constraint, on a thread whose stack holds the parser's
/// nesting bound; the definition's analyzer is built there.
///
/// # Errors
///
/// What the builder throws or refuses.
fn full_text(
    plan: &IndexPlan,
    definition: &Definition<'_>,
    cx: &QueryContext<'_>,
) -> Result<Option<Query>, QueryError> {
    let Some(expression) = &plan.filter.full_text_constraint else {
        return Ok(None);
    };
    let settings = cx.settings;
    let facts = &definition.facts;
    let rules = &definition.lucene.rules;
    let path = definition.lucene.path.as_str();
    let work = move || {
        let analyzer =
            crate::query::indexes::lucene::auxiliary::similar::definition_analyzer(rules, path)?;
        full_text_query(expression, facts, &analyzer, settings).map(Some)
    };
    let stack =
        STACK_BASE.saturating_add(settings.nesting_depth_limit.saturating_mul(STACK_PER_LEVEL));
    std::thread::scope(|scope| {
        match std::thread::Builder::new()
            .name("froe-fulltext".to_owned())
            .stack_size(stack)
            .spawn_scoped(scope, work)
        {
            Ok(worker) => worker
                .join()
                .unwrap_or_else(|panic| std::panic::resume_unwind(panic)),
            Err(_) => work(),
        }
    })
}

/// `SimSearchUtils.bruteForceFVRerank` when the similarity feature asks
/// for it (QI §6.6.2): the batch's hits replaced by the reranked ones,
/// `true` when Oak then stops the cursor (`earlyStop`).
///
/// # Errors
///
/// What the rerank throws, or a hit outside the reader.
fn rerank(
    similar: &Similar,
    plan: &IndexPlan,
    searcher: &IndexSearcher<'_, '_>,
    leaves: &[&dyn LeafReaderView],
    hits: &mut Vec<Hit>,
) -> Result<bool, QueryError> {
    if hits.len() <= 1 || !similar.wants(&plan.filter) {
        return Ok(false);
    }
    let lucene_hits = hits
        .iter()
        .map(|hit| lucene_hit(searcher, hit))
        .collect::<Result<Vec<_>, _>>()?;
    let Some(reranked) = similar.rerank(plan, &lucene_hits, leaves)? else {
        return Ok(false);
    };
    *hits = reranked
        .into_iter()
        .map(|hit| {
            let doc = leaves[hit.leaf].doc_base() + hit.doc;
            let score_doc = ScoreDoc {
                doc,
                score: hit.score,
            };
            Hit {
                doc,
                score: hit.score,
                after: After::Score(score_doc),
            }
        })
        .collect();
    Ok(true)
}

/// A batch's hit as the features take it: its leaf and local document.
///
/// # Errors
///
/// The `IllegalArgumentException` of a hit past the reader (a sentinel).
fn lucene_hit(searcher: &IndexSearcher<'_, '_>, hit: &Hit) -> Result<LuceneHit, QueryError> {
    let (leaf, local) = searcher
        .leaf_of(hit.doc)
        .ok_or_else(|| outside(searcher, hit.doc))?;
    let ord = searcher
        .leaves()
        .iter()
        .position(|candidate| {
            candidate.doc_base() == leaf.doc_base() && candidate.max_doc() == leaf.max_doc()
        })
        .unwrap_or_default();
    Ok(LuceneHit {
        leaf: ord,
        doc: local,
        score: hit.score,
    })
}

/// `BaseCompositeReader.readerIndex`'s `IllegalArgumentException`.
fn outside(searcher: &IndexSearcher<'_, '_>, doc: i32) -> QueryError {
    QueryError::new(
        ILLEGAL_ARGUMENT_EXCEPTION,
        format!(
            "docID must be >= 0 and < maxDoc={} (got docID={doc})",
            searcher.reader().max_doc()
        ),
    )
}

/// `convertToRow(doc, searcher, excerpts, facetProvider, explanation)`:
/// the stored `:path` (`""` is `/`), transformed for a relative plan
/// (dropped when that fails or repeats a path), then kept only when
/// `shouldInclude` admits it. `None` is Oak's `null` row.
///
/// # Errors
///
/// The document cannot be read (a sentinel's `IllegalArgumentException`
/// among them), or the path restriction does not relativize.
fn convert_to_row(
    searcher: &IndexSearcher<'_, '_>,
    hit: &Hit,
    explanation: Option<String>,
    plan: &IndexPlan,
    transform: &PathTransform,
    seen_paths: &mut HashSet<String>,
) -> Result<Option<ResultRow>, QueryError> {
    let (leaf, local) = searcher
        .leaf_of(hit.doc)
        .ok_or_else(|| outside(searcher, hit.doc))?;
    let document = leaf
        .document(local)
        .map_err(|error| search_exception(&error))?;
    // `PathStoredFieldVisitor`: every `:path` field is read, a string one
    // kept; the first other field after one stops the visit.
    let mut path = None;
    let mut visited = false;
    for (number, value) in &document.fields {
        let is_path = leaf
            .field_by_number(*number)
            .is_some_and(|field| field.name == PATH_FIELD);
        if is_path {
            if let StoredValue::Text(text) = value {
                path = Some(text.clone());
                visited = true;
            }
        } else if visited {
            break;
        }
    }
    let Some(mut path) = path else {
        return Ok(None);
    };
    if path.is_empty() {
        "/".clone_into(&mut path);
    }
    if transform.is_transformed() {
        let Some(transformed) = transform.apply(&path) else {
            return Ok(None);
        };
        if !seen_paths.insert(transformed.clone()) {
            return Ok(None);
        }
        path = transformed;
    }
    if !should_include(&path, plan)? {
        return Ok(None);
    }
    Ok(Some(ResultRow::document(
        path,
        hit.score,
        explanation,
        true,
    )))
}

/// `shouldInclude(docPath, plan)`: `EXACT` is the restriction's path,
/// `DIRECT_CHILDREN` a child of it, `ALL_CHILDREN` a descendant; anything
/// else is included.
fn should_include(doc_path: &str, plan: &IndexPlan) -> Result<bool, QueryError> {
    let path = path_restriction(plan)?;
    Ok(match plan.filter.path_restriction {
        PathRestriction::Exact => path == doc_path,
        PathRestriction::DirectChildren => parent_path(doc_path) == path,
        PathRestriction::AllChildren => is_ancestor(&path, doc_path),
        PathRestriction::NoRestriction | PathRestriction::Parent => true,
    })
}

/// `getPathRestriction(plan)`: the filter's path, relative to a non-empty
/// path prefix.
fn path_restriction(plan: &IndexPlan) -> Result<String, QueryError> {
    if plan.path_prefix.is_empty() {
        return Ok(plan.filter.path.clone());
    }
    Ok(format!(
        "/{}",
        relativize(&plan.path_prefix, &plan.filter.path)?
    ))
}
