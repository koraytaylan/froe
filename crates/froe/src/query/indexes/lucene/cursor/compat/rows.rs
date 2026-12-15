//! The cursors of compatVersion 1: `LuceneIndex`'s row iterator and
//! `LucenePathCursor`, `AggregationCursor` with Sling's node aggregator,
//! and the intersection and concatenation cursors `AggregateIndex`
//! combines per-term cursors with (QE §6.6).
//!
//! Ported from oak-lucene 1.90.0's `LuceneIndex.query` (the anonymous
//! `LuceneResultRowIterator`, `LucenePathCursor`), and oak-core 1.90.0's
//! `AggregationCursor`, `SimpleNodeAggregator`, `IntersectionCursor`,
//! `ConcatCursor` and `PathCursor` (Apache-2.0, `jackrabbit-oak-1.90.0`).
//!
//! **What `loadDocs` catches.** Only `IOException`: the rows queued before
//! it stay, and `lastDoc` moves past the hits handled. Everything else —
//! the request's exceptions, `TooManyClauses`, a sentinel hit's
//! `IllegalArgumentException` — escapes to the engine, unlike
//! `LucenePropertyIndex`, which catches every `Exception`.

use std::collections::{HashSet, VecDeque};

use crate::content::node::NodeState;
use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::search::api::{LeafReaderView, Query, SearchError};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::searcher::{IndexSearcher, ScoreDoc};
use crate::index::lucene::writer::StoredValue;
use crate::query::QueryError;
use crate::query::indexes::property::{
    ILLEGAL_ARGUMENT_EXCEPTION, ILLEGAL_STATE_EXCEPTION, check_memory_limit, check_read_limit,
    parent_path, unreadable,
};
use crate::query::model::index_api::{Cursor, FailingColumn, IndexRow, QueryContext};
use crate::query::model::values::{PropertyType, PropertyValue, Value};

use super::super::{ancestor_path, null_string_column, search_exception};
use super::features;
use super::name_of;
use super::request::LuceneRequest;

/// `QueryConstants.JCR_SCORE`.
const SCORE_COLUMN: &str = "jcr:score";

/// `QueryConstants.REP_EXCERPT`.
const EXCERPT_COLUMN: &str = "rep:excerpt";

/// `QueryConstants.REP_SPELLCHECK`.
const SPELLCHECK_COLUMN: &str = "rep:spellcheck()";

/// `QueryConstants.REP_SUGGEST`.
const SUGGEST_COLUMN: &str = "rep:suggest()";

/// The largest batch: `Math.min(nextBatchSize * 2L, 100000)`.
const LARGEST_BATCH: i64 = 100_000;

/// `LucenePathCursor.TRAVERSING_WARNING` (`oak.traversing.warning`, unset
/// in the image): the read limit is checked every this many rows.
const TRAVERSING_WARNING: u64 = 10_000;

/// `FieldNames.PATH`.
const PATH_FIELD: &str = ":path";

/// `java.io.IOException`: the class of what `loadDocs` catches.
pub(super) const IO_EXCEPTION: &str = "java.io.IOException";

/// The one rule of Sling's aggregator
/// (`OakSlingRepositoryManager.getNodeAggregator`): `nt:file` aggregates
/// its `jcr:content`.
const AGGREGATING_TYPE: &str = "nt:file";

/// That rule's one include.
const AGGREGATED_CHILD: &str = "jcr:content";

/// `LuceneResultRow`: a hit, or the one virtual row of a spellcheck or
/// suggest request.
#[derive(Clone, Debug)]
pub(super) struct ResultRow {
    /// `path`: `/` for the virtual row.
    pub(super) path: String,
    /// `score`: the hit's, `1.0` for the virtual row.
    pub(super) score: f64,
    /// `excerpt`, computed when `rep:excerpt` is restricted to IS NOT NULL.
    pub(super) excerpt: Option<String>,
    /// `suggestWords`, `Some` for the virtual row.
    pub(super) words: Option<Vec<String>>,
}

impl ResultRow {
    /// `new LuceneResultRow(path, doc.score, excerpt)`.
    fn hit(path: String, score: f32, excerpt: Option<String>) -> Self {
        Self {
            path,
            score: f64::from(score),
            excerpt,
            words: None,
        }
    }

    /// `new LuceneResultRow(suggestWords)`.
    fn suggestions(words: Vec<String>) -> Self {
        Self {
            path: "/".to_owned(),
            score: 1.0,
            excerpt: None,
            words: Some(words),
        }
    }

    /// The row `LucenePathCursor` answers: `jcr:score`
    /// (`PropertyValues.newDouble(score)`); `rep:spellcheck()` and
    /// `rep:suggest()` (`IterableUtils.toString(suggestWords)`, `[a, b]`,
    /// and `[]` for a hit, whose `suggestWords` is `Collections.emptySet()`);
    /// and `rep:excerpt` (`PropertyValues.newString(excerpt)`), which
    /// throws Oak's message-less `NullPointerException` when read on a row
    /// without one: a hit of a query whose `rep:excerpt` restriction is
    /// not IS NOT NULL (a selected `rep:excerpt` column restricts it to
    /// EQUAL), or the virtual row. Probed in the image
    /// (`tests/fixtures/query-lucene-review/out/v1old.tsv`, `c1/*`, `c2/*`).
    fn into_index_row(self, path: String) -> IndexRow {
        let string = |text: String| {
            Some(PropertyValue::single(
                PropertyType::String,
                Value::String(text.into()),
            ))
        };
        let mut columns = vec![(
            SCORE_COLUMN.to_owned(),
            Some(PropertyValue::single(
                PropertyType::Double,
                Value::Double(self.score),
            )),
        )];
        let mut failing_columns = Vec::new();
        match self.excerpt {
            Some(excerpt) => columns.push((EXCERPT_COLUMN.to_owned(), string(excerpt))),
            None => failing_columns.push((
                FailingColumn::Named(EXCERPT_COLUMN.to_owned()),
                null_string_column(),
            )),
        }
        let is_virtual = self.words.is_some();
        let text = format!("[{}]", self.words.unwrap_or_default().join(", "));
        columns.push((SPELLCHECK_COLUMN.to_owned(), string(text.clone())));
        columns.push((SUGGEST_COLUMN.to_owned(), string(text)));
        IndexRow {
            path,
            columns,
            is_virtual,
            failing_columns,
        }
    }
}

/// `LucenePathCursor` over `LuceneIndex`'s row iterator, which is built
/// on the index's own `getLuceneRequest`.
pub(super) struct LuceneRows<'a> {
    /// `:data`, its reader reopened per batch (Oak's index node per
    /// `loadDocs`); `None` without it (an empty searcher).
    pub(super) directory: Option<OakDirectory<'a>>,
    /// `:suggest-data` of a suggest-enabled definition, which the index
    /// node opens its lookup over.
    pub(super) suggest_directory: Option<OakDirectory<'a>>,
    /// `getDefinition().getAnalyzer()`; `None` without an index node.
    pub(super) analyzer: Option<Analyzer>,
    /// The request, built once over the immutable head, or what building
    /// it threw, which the first `loadDocs` raises.
    pub(super) request: Result<LuceneRequest, QueryError>,
    /// The relative parent of the full-text condition (`""` for none).
    pub(super) parent: String,
    /// `getDepth(parent)`.
    pub(super) parent_depth: usize,
    /// Whether `rep:excerpt` is restricted to IS NOT NULL.
    pub(super) add_excerpt: bool,
    /// The query's context.
    pub(super) cx: QueryContext<'a>,
    /// `queue`.
    pub(super) queue: VecDeque<ResultRow>,
    /// `seenPaths`: the parent paths returned so far.
    pub(super) seen_paths: HashSet<String>,
    /// `lastDoc`.
    pub(super) last_doc: Option<ScoreDoc>,
    /// `nextBatchSize`.
    pub(super) next_batch_size: i32,
    /// `noDocs`: a spellcheck or suggest request answered.
    pub(super) no_docs: bool,
    /// `endOfData()` reached.
    pub(super) ended: bool,
    /// `PathCursor`'s distinct set.
    pub(super) known: HashSet<String>,
    /// `readCount`.
    pub(super) read: u64,
    /// The rows returned.
    pub(super) rows: u64,
}

impl LuceneRows<'_> {
    /// `computeNext`: the queue, refilled by `loadDocs`.
    fn pull(&mut self) -> Result<Option<ResultRow>, QueryError> {
        loop {
            if let Some(row) = self.queue.pop_front() {
                return Ok(Some(row));
            }
            if self.ended || !self.load_docs()? {
                self.ended = true;
                return Ok(None);
            }
        }
    }

    /// `loadDocs()`: `true` when it queued a row.
    fn load_docs(&mut self) -> Result<bool, QueryError> {
        if self.no_docs {
            return Ok(false);
        }
        let request = match &self.request {
            Ok(request) => request.clone(),
            Err(error) => return Err(error.clone().while_iterating()),
        };
        let mut last_to_record = None;
        let outcome = match &request {
            LuceneRequest::Query(query) => self.search(query, &mut last_to_record),
            LuceneRequest::Spellcheck(text) => {
                self.no_docs = true;
                self.suggestions(|reader, _, analyzer, limit| {
                    features::spellcheck(reader, analyzer, text, limit)
                })
            }
            LuceneRequest::Suggest(text) => {
                self.no_docs = true;
                self.suggestions(|reader, suggester, analyzer, limit| {
                    features::suggest(suggester, reader, analyzer, text.as_deref(), limit)
                })
            }
        };
        if let Err(error) = outcome
            && (error.java_class != IO_EXCEPTION || error.refusal.is_some())
        {
            return Err(error.while_iterating());
        }
        if let Some(last) = last_to_record {
            self.last_doc = Some(last);
        }
        Ok(!self.queue.is_empty())
    }

    /// The searcher's reader over `:data`, `None` for the empty one.
    fn reader<'d>(
        directory: Option<&'d OakDirectory<'_>>,
    ) -> Result<Option<IndexReaderView<'d>>, QueryError> {
        let Some(directory) = directory else {
            return Ok(None);
        };
        IndexReaderView::open(directory)
            .map_err(|error| reopen_failure(&error))?
            .ok_or_else(|| unreadable(&"the Lucene index has no commit"))
            .map(Some)
    }

    /// A spellcheck or suggest branch: `answer` over the reader, the
    /// lookup's reader and the analyzer, its words queued as the virtual
    /// row.
    fn suggestions(
        &mut self,
        answer: impl FnOnce(
            Option<&IndexReaderView<'_>>,
            Option<&IndexReaderView<'_>>,
            &Analyzer,
            usize,
        ) -> Result<Vec<String>, QueryError>,
    ) -> Result<(), QueryError> {
        let Some(analyzer) = &self.analyzer else {
            return Ok(());
        };
        let reader = Self::reader(self.directory.as_ref())?;
        let suggester = match &self.suggest_directory {
            Some(directory) => {
                IndexReaderView::open(directory).map_err(|error| reopen_failure(&error))?
            }
            None => None,
        };
        let words = answer(
            reader.as_ref(),
            suggester.as_ref(),
            analyzer,
            self.cx.settings.boolean_clause_limit,
        )?;
        drop((reader, suggester));
        self.queue.push_back(ResultRow::suggestions(words));
        Ok(())
    }

    /// The `Query` branch: a batch, then the next while a non-empty batch
    /// queued nothing.
    fn search(
        &mut self,
        query: &Query,
        last_to_record: &mut Option<ScoreDoc>,
    ) -> Result<(), QueryError> {
        let Some(reader) = Self::reader(self.directory.as_ref())? else {
            return Ok(());
        };
        let searcher = IndexSearcher::new(&reader, self.cx.settings.boolean_clause_limit);
        loop {
            let n = self.next_batch_size;
            let docs = searcher
                .search(query, self.last_doc.as_ref(), n)
                .map_err(|error| failure(&error))?
                .score_docs;
            self.next_batch_size =
                i32::try_from((i64::from(n) * 2).min(LARGEST_BATCH)).unwrap_or(i32::MAX);
            for doc in &docs {
                let excerpt = match (&self.analyzer, self.add_excerpt) {
                    (Some(analyzer), true) => {
                        Some(features::excerpt(analyzer, &searcher, *doc, query)?)
                    }
                    _ => None,
                };
                let parent = (self.parent.as_str(), self.parent_depth);
                if let Some((path, score)) =
                    Self::convert_to_row(&searcher, *doc, parent, &mut self.seen_paths)?
                {
                    self.queue.push_back(ResultRow::hit(path, score, excerpt));
                }
                *last_to_record = Some(*doc);
            }
            if self.queue.is_empty() && !docs.is_empty() {
                self.last_doc = *last_to_record;
            } else {
                return Ok(());
            }
        }
    }

    /// `convertToRow(doc, searcher, excerpt)`: the stored `:path` (`""` is
    /// `/`), its ancestor at the parent's depth for a relative condition,
    /// a repeated one dropped.
    fn convert_to_row(
        searcher: &IndexSearcher<'_, '_>,
        doc: ScoreDoc,
        (parent, parent_depth): (&str, usize),
        seen_paths: &mut HashSet<String>,
    ) -> Result<Option<(String, f32)>, QueryError> {
        // `BaseCompositeReader.document` of a sentinel hit.
        let (leaf, local) = searcher.leaf_of(doc.doc).ok_or_else(|| {
            QueryError::new(
                ILLEGAL_ARGUMENT_EXCEPTION,
                format!(
                    "docID must be >= 0 and < maxDoc={} (got docID={})",
                    searcher.reader().max_doc(),
                    doc.doc
                ),
            )
        })?;
        let document = leaf.document(local).map_err(|error| failure(&error))?;
        // `PathStoredFieldVisitor`: every `:path` field read, a string one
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
        if !parent.is_empty() {
            path = ancestor_path(&path, parent_depth);
            if !seen_paths.insert(path.clone()) {
                return Ok(None);
            }
        }
        Ok(Some((path, doc.score)))
    }
}

impl Cursor for LuceneRows<'_> {
    /// `LucenePathCursor.next()` through `PathCursor`'s distinct filter.
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        loop {
            let Some(row) = self.pull()? else {
                return Ok(None);
            };
            let path = row.path.clone();
            self.read += 1;
            if self.read.is_multiple_of(TRAVERSING_WARNING) {
                check_read_limit(
                    i64::try_from(self.read).unwrap_or(i64::MAX),
                    self.cx.settings,
                )
                .map_err(QueryError::while_iterating)?;
            }
            check_memory_limit(
                i64::try_from(self.known.len()).unwrap_or(i64::MAX),
                self.cx.settings,
            )
            .map_err(QueryError::while_iterating)?;
            if !self.known.insert(path.clone()) {
                continue;
            }
            let path = if path.starts_with('/') {
                path
            } else {
                format!("/{path}")
            };
            self.rows += 1;
            return Ok(Some(row.into_index_row(path)));
        }
    }

    fn read_count(&self) -> u64 {
        self.rows
    }
}

/// A search error as `loadDocs` meets it: an `IOException` (a corrupt
/// index is one in Lucene) is caught there; froe's refusals and the
/// runtime exceptions escape.
pub(super) fn failure(error: &SearchError) -> QueryError {
    match error {
        SearchError::Corrupt(message) => QueryError::new(IO_EXCEPTION, message.clone()),
        error => search_exception(error),
    }
}

/// A reader that does not reopen as the planner opened it: a refusal, or
/// a store that fails underneath.
fn reopen_failure(error: &SearchError) -> QueryError {
    let exception = search_exception(error);
    if exception.refusal.is_some() {
        return exception;
    }
    unreadable(error)
}

/// `AggregationCursor` with Sling's `SimpleNodeAggregator`: each row's
/// path, then the `nt:file` ancestors aggregating it, each path once.
pub(super) struct Aggregation<'a> {
    /// The cursor aggregated.
    inner: Box<dyn Cursor + 'a>,
    /// The query's root.
    root: NodeState<'a>,
    /// The current row, whose columns every path of it carries.
    current: Option<IndexRow>,
    /// Its paths not returned yet.
    pending: VecDeque<String>,
    /// `seenPaths`.
    seen: HashSet<String>,
    /// The rows returned.
    rows: u64,
}

impl<'a> Aggregation<'a> {
    /// `new AggregationCursor(cursor, aggregator, root)`.
    pub(super) fn new(inner: Box<dyn Cursor + 'a>, root: NodeState<'a>) -> Self {
        Self {
            inner,
            root,
            current: None,
            pending: VecDeque::new(),
            seen: HashSet::new(),
            rows: 0,
        }
    }
}

impl Cursor for Aggregation<'_> {
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        loop {
            if let Some(current) = &self.current {
                while let Some(path) = self.pending.pop_front() {
                    if !self.seen.insert(path.clone()) {
                        continue;
                    }
                    self.rows += 1;
                    if path == current.path {
                        return Ok(Some(current.clone()));
                    }
                    // `getValue(columnName)` reads the current row's,
                    // so a column that throws there throws here too.
                    return Ok(Some(IndexRow {
                        path,
                        columns: current.columns.clone(),
                        is_virtual: false,
                        failing_columns: current.failing_columns.clone(),
                    }));
                }
            }
            let Some(row) = self.inner.next_row()? else {
                self.current = None;
                return Ok(None);
            };
            // A virtual row is skipped: `fetchNext` aggregates only real
            // rows and moves on without returning it.
            if row.is_virtual {
                continue;
            }
            self.pending.push_back(row.path.clone());
            self.pending.extend(
                aggregated_parents(&self.root, &row.path).map_err(QueryError::while_iterating)?,
            );
            self.current = Some(row);
        }
    }

    fn read_count(&self) -> u64 {
        self.rows
    }
}

/// `SimpleNodeAggregator.getParents(root, path)` for Sling's rule: while
/// the path is named `jcr:content` and its parent is an `nt:file`, that
/// parent (`levelsUp` is 1, so only the parent is tested).
pub(super) fn aggregated_parents(
    root: &NodeState<'_>,
    path: &str,
) -> Result<Vec<String>, QueryError> {
    let mut parents = Vec::new();
    let mut path = path.to_owned();
    while name_of(&path) == AGGREGATED_CHILD && depth(&path) >= 1 {
        let parent = parent_path(&path).to_owned();
        if !is_node_type(root, &parent)? {
            break;
        }
        parents.push(parent.clone());
        path = parent;
    }
    Ok(parents)
}

/// `PathUtils.getDepth(path)`.
fn depth(path: &str) -> usize {
    path.split('/')
        .filter(|element| !element.is_empty())
        .count()
}

/// `isNodeType(root, path, {nt:file})`: the node exists and its
/// `jcr:primaryType`, read as a STRING, is `nt:file`.
///
/// `ps.getValue(STRING)` of a `SegmentPropertyState`: a multi-valued
/// property fails `Validate.checkState(type.isArray())` with a bare
/// `IllegalStateException`, which nothing on the cursor's path catches; a
/// single BINARY is its record read by `SegmentReader.readString`
/// (`stored_text`): an inline blob's content as UTF-8 text, an external
/// one the `IllegalStateException` "String is too long: …" (probe
/// follow-up 2 of plan 0013).
fn is_node_type(root: &NodeState<'_>, path: &str) -> Result<bool, QueryError> {
    let mut node = *root;
    for element in path.split('/').filter(|element| !element.is_empty()) {
        match node
            .child_node(element)
            .map_err(|error| unreadable(&error))?
        {
            Some(child) => node = child,
            None => return Ok(false),
        }
    }
    let Some(property) = node
        .property("jcr:primaryType")
        .map_err(|error| unreadable(&error))?
    else {
        return Ok(false);
    };
    match &property.values {
        crate::content::node::PropertyValues::Single(value) => Ok(
            crate::query::indexes::property::stored::stored_text(&node, value)? == AGGREGATING_TYPE,
        ),
        crate::content::node::PropertyValues::Multiple(_) => {
            Err(QueryError::java(ILLEGAL_STATE_EXCEPTION, None))
        }
    }
}

/// Per-stage state for [`Intersection`].
#[derive(Default)]
struct IntersectionStage {
    /// `secondSet`: this stage's cursor paths read ahead.
    second_set: HashSet<String>,
    /// `seen`: paths already matched at this stage.
    seen: HashSet<String>,
}

impl IntersectionStage {
    /// Returns `true` if `path` matches `cursor` for the first time at this
    /// stage, updating `second_set` and `seen` with memory-limit checks.
    fn matches(
        &mut self,
        cursor: &mut dyn Cursor,
        path: &str,
        cx: &QueryContext<'_>,
    ) -> Result<bool, QueryError> {
        if self.seen.contains(path) {
            return Ok(false);
        }
        if self.second_set.remove(path) {
            self.mark_seen(path, cx)?;
            return Ok(true);
        }
        while let Some(other) = cursor.next_row()? {
            if other.path == path {
                self.mark_seen(path, cx)?;
                return Ok(true);
            }
            self.second_set.insert(other.path);
            memory(self.second_set.len(), cx)?;
        }
        Ok(false)
    }

    /// `markSeen(path)`.
    fn mark_seen(&mut self, path: &str, cx: &QueryContext<'_>) -> Result<(), QueryError> {
        self.seen.insert(path.to_owned());
        memory(self.seen.len(), cx)
    }
}

/// `IntersectionCursor`: the first cursor's rows every subsequent cursor
/// also holds, left to right, each path once.
pub(super) struct Intersection<'a> {
    /// The intersected cursors, left to right.
    cursors: Vec<Box<dyn Cursor + 'a>>,
    /// Per-stage `secondSet` and `seen` state for `cursors[1..]`.
    stages: Vec<IntersectionStage>,
    /// The query's context (its memory limit).
    cx: QueryContext<'a>,
    /// `closed`.
    closed: bool,
    /// The rows returned.
    rows: u64,
}

impl<'a> Intersection<'a> {
    /// Multi-way `IntersectionCursor` over `cursors` in left-to-right order.
    pub(super) fn new(cursors: Vec<Box<dyn Cursor + 'a>>, cx: QueryContext<'a>) -> Self {
        let stage_count = cursors.len().saturating_sub(1);
        let stages = (0..stage_count)
            .map(|_| IntersectionStage::default())
            .collect();
        Self {
            cursors,
            stages,
            cx,
            closed: false,
            rows: 0,
        }
    }
}

impl Drop for Intersection<'_> {
    fn drop(&mut self) {
        while self.cursors.pop().is_some() {}
    }
}

/// `FilterIterators.checkMemoryLimit(count, settings)`.
fn memory(count: usize, cx: &QueryContext<'_>) -> Result<(), QueryError> {
    check_memory_limit(i64::try_from(count).unwrap_or(i64::MAX), cx.settings)
        .map_err(QueryError::while_iterating)
}

impl Cursor for Intersection<'_> {
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        if self.closed {
            return Ok(None);
        }
        let Some((first, rest)) = self.cursors.split_first_mut() else {
            self.closed = true;
            return Ok(None);
        };
        loop {
            let Some(row) = first.next_row()? else {
                self.closed = true;
                return Ok(None);
            };
            let mut matched = true;
            for (cursor, stage) in rest.iter_mut().zip(&mut self.stages) {
                if !stage.matches(&mut **cursor, &row.path, &self.cx)? {
                    matched = false;
                    break;
                }
            }
            if matched {
                self.rows += 1;
                return Ok(Some(row));
            }
        }
    }

    fn read_count(&self) -> u64 {
        self.rows
    }
}

/// `ConcatCursor`: each cursor's rows in turn, each path once.
pub(super) struct Concat<'a> {
    /// The cursors not exhausted yet.
    cursors: VecDeque<Box<dyn Cursor + 'a>>,
    /// `seen`.
    seen: HashSet<String>,
    /// The query's context (its memory limit).
    cx: QueryContext<'a>,
    /// The rows returned.
    rows: u64,
}

impl<'a> Concat<'a> {
    /// `Cursors.newConcatCursor(cursors, settings)`.
    pub(super) fn new(cursors: Vec<Box<dyn Cursor + 'a>>, cx: QueryContext<'a>) -> Self {
        Self {
            cursors: cursors.into(),
            seen: HashSet::new(),
            cx,
            rows: 0,
        }
    }
}

impl Cursor for Concat<'_> {
    fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
        loop {
            let Some(cursor) = self.cursors.front_mut() else {
                return Ok(None);
            };
            let Some(row) = cursor.next_row()? else {
                self.cursors.pop_front();
                continue;
            };
            if self.seen.contains(&row.path) {
                continue;
            }
            self.seen.insert(row.path.clone());
            memory(self.seen.len(), &self.cx)?;
            self.rows += 1;
            return Ok(Some(row));
        }
    }

    fn read_count(&self) -> u64 {
        self.rows
    }
}

#[cfg(test)]
mod node_type_tests {
    use super::is_node_type;
    use crate::content::NodeState;
    use crate::content::property::PropertyType;
    use crate::writer::content_edit::fixture::writer;
    use crate::writer::memory_segments::MemorySegments;
    use crate::writer::record_writer::{
        ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter,
    };

    fn typed(
        writer: &mut RecordWriter<MemorySegments>,
        value: crate::segment::record::RecordIdentifier,
    ) -> crate::segment::record::RecordIdentifier {
        writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Zero,
                &[PropertyToWrite {
                    name: "jcr:primaryType".to_owned(),
                    property_type: PropertyType::Binary,
                    values: PropertyValuesToWrite::Single(value),
                }],
            )
            .unwrap()
    }

    /// An aggregate's `jcr:primaryType` held as an external binary is read
    /// as a string, which throws the image's `IllegalStateException` (probe
    /// follow-up 2 of plan 0013); an inline one is its UTF-8 text.
    #[test]
    fn a_binary_primary_type_is_read_as_a_string() {
        let mut writer = writer();
        let external = writer
            .write_external_binary_identifier(
                "024a11bc12d8709eed579a08725b40e62e958c70c085f7948132ca93df5760a8#20000",
            )
            .unwrap();
        let inline = writer.write_binary_content(b"nt:file").unwrap();
        let a = typed(&mut writer, external);
        let b = typed(&mut writer, inline);
        let root = writer
            .write_node(
                None,
                &[],
                &ChildNodesToWrite::Many(vec![("a".to_owned(), a), ("b".to_owned(), b)]),
                &[],
            )
            .unwrap();
        let segments = writer.finish().unwrap();
        let root = NodeState::new(&segments, root);
        let error = is_node_type(&root, "/a").expect_err("readString throws");
        assert_eq!(
            error.to_string(),
            "java.lang.IllegalStateException: String is too long: 2325599249768739249; possibly \
             trying to read a BLOB using getString; can not convert BLOB to String"
        );
        assert_eq!(is_node_type(&root, "/b"), Ok(true));
    }
}

#[cfg(test)]
mod intersection_tests {
    use std::collections::VecDeque;

    use super::Intersection;
    use crate::java_hash::GenericJavaHashSet;
    use crate::query::QueryError;
    use crate::query::model::index_api::{Cursor, IndexRow, NodeTypeInfo, QueryContext};
    use crate::query::model::settings::Settings;
    use crate::query::model::values::{PropertyType, PropertyValue, Value};
    use crate::store::Repository;
    use crate::writer::content_edit::fixture::{Node, disk_store, standard_types};
    use crate::writer::content_edit::operation_tests::Scratch;

    struct NoTypes;

    impl NodeTypeInfo for NoTypes {
        fn exists(&self, _: &str) -> bool {
            false
        }
        fn is_mixin(&self, _: &str) -> bool {
            false
        }
        fn supertypes(&self, _: &str) -> GenericJavaHashSet<String> {
            GenericJavaHashSet::new()
        }
        fn primary_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
            GenericJavaHashSet::new()
        }
        fn mixin_subtypes(&self, _: &str) -> GenericJavaHashSet<String> {
            GenericJavaHashSet::new()
        }
        fn named_single_valued_properties(&self, _: &str) -> Vec<String> {
            Vec::new()
        }
    }

    struct VecCursor {
        rows: VecDeque<IndexRow>,
        read: u64,
    }

    impl VecCursor {
        fn boxed(items: Vec<(&str, f64)>) -> Box<dyn Cursor> {
            let rows = items
                .into_iter()
                .map(|(path, score)| IndexRow {
                    path: path.to_owned(),
                    columns: vec![(
                        "jcr:score".to_owned(),
                        Some(PropertyValue::single(
                            PropertyType::Double,
                            Value::Double(score),
                        )),
                    )],
                    is_virtual: false,
                    failing_columns: Vec::new(),
                })
                .collect();
            Box::new(Self { rows, read: 0 })
        }
    }

    impl Cursor for VecCursor {
        fn next_row(&mut self) -> Result<Option<IndexRow>, QueryError> {
            let next = self.rows.pop_front();
            if next.is_some() {
                self.read += 1;
            }
            Ok(next)
        }

        fn read_count(&self) -> u64 {
            self.read
        }
    }

    #[test]
    fn multi_way_intersection_512_runs_and_drops_on_small_stack() {
        let scratch = Scratch::new("intersection-512");
        disk_store(
            &scratch.0,
            &standard_types(),
            vec![("content", Node::typed("nt:unstructured"))],
        );

        std::thread::scope(|scope| {
            std::thread::Builder::new()
                .stack_size(256 * 1024)
                .spawn_scoped(scope, || {
                    let repository = Repository::open(&scratch.0).expect("store");
                    let root = repository.content_root().expect("root");
                    let cx = QueryContext {
                        provider: &repository,
                        root,
                        settings: &Settings::IMAGE,
                        node_types: &NoTypes,
                        data_store: None,
                    };
                    let mut cursors = Vec::with_capacity(512);
                    // First cursor sets row order and score, plus a duplicate `/hit1`.
                    cursors.push(VecCursor::boxed(vec![
                        ("/only0", 9.0),
                        ("/hit2", 7.0),
                        ("/hit1", 5.0),
                        ("/hit1", 4.0),
                        ("/miss_last", 3.0),
                    ]));
                    for i in 1..512 {
                        let extra = format!("/extra_{i}");
                        if i == 511 {
                            cursors.push(VecCursor::boxed(vec![("/hit1", 1.0), ("/hit2", 1.0)]));
                        } else {
                            cursors.push(VecCursor::boxed(vec![
                                (&extra, 1.0),
                                ("/hit1", 1.0),
                                ("/hit2", 1.0),
                                ("/miss_last", 1.0),
                            ]));
                        }
                    }
                    let mut intersection = Intersection::new(cursors, cx);
                    let mut results = Vec::new();
                    while let Some(row) = intersection.next_row().expect("row") {
                        let score = row.columns[0].1.as_ref().unwrap().values[0].clone();
                        results.push((row.path, score));
                    }
                    assert_eq!(
                        results,
                        vec![
                            ("/hit2".to_owned(), Value::Double(7.0)),
                            ("/hit1".to_owned(), Value::Double(5.0)),
                        ]
                    );
                    assert_eq!(intersection.read_count(), 2);
                    drop(intersection);
                })
                .expect("spawn")
                .join()
                .expect("completed without stack overflow");
        });
    }

    #[test]
    fn multi_way_intersection_enforces_per_stage_memory_limit() {
        let scratch = Scratch::new("intersection-mem");
        disk_store(
            &scratch.0,
            &standard_types(),
            vec![("content", Node::typed("nt:unstructured"))],
        );
        let repository = Repository::open(&scratch.0).expect("store");
        let root = repository.content_root().expect("root");
        let settings = Settings {
            limit_in_memory: 2,
            ..Settings::IMAGE
        };
        let cx = QueryContext {
            provider: &repository,
            root,
            settings: &settings,
            node_types: &NoTypes,
            data_store: None,
        };
        let cursors = vec![
            VecCursor::boxed(vec![("/target", 1.0)]),
            VecCursor::boxed(vec![("/a", 1.0), ("/b", 1.0), ("/c", 1.0)]),
        ];
        let mut intersection = Intersection::new(cursors, cx);
        let err = intersection.next_row().expect_err("memory limit");
        assert_eq!(err.java_class, "java.lang.UnsupportedOperationException");
    }
}
