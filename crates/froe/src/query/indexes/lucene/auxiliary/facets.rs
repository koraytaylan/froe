//! Lucene facets: the `rep:facet` counts over every match of the
//! query, as `LuceneFeature::summarize`.
//!
//! QI §6.3, QI §6.3.1, QI §6.3.2–§6.3.3 and QI §8.5 specify it; task 1360
//! `count-facets` of plan 0013 fills it. The Java is oak-search 1.90.0's
//! `FulltextIndexPlanner.getPlanBuilder` (the `rep:facet` branch),
//! `FulltextIndex` (`parseFacetField`, `IndexResultRow.getValue`) and
//! `IndexDefinition.SecureFacetConfiguration`, oak-lucene 1.90.0's
//! `util/FacetHelper`, `util/SecureSortedSetDocValuesFacetCounts`,
//! `util/StatisticalSortedSetDocValuesFacetCounts` and
//! `LucenePropertyIndex.DelayedLuceneFacetProvider`, oak-commons'
//! `JsopBuilder`, and the inlined `lucene-facet` 4.7.2
//! (`FacetsCollector`, `DefaultSortedSetDocValuesReaderState`,
//! `SortedSetDocValuesFacetCounts`, `TopOrdAndIntQueue`, `MultiFacets`,
//! `FacetsConfig.stringToPath`).
//!
//! # Planning
//!
//! The planner reduces each `rep:facet` restriction's value (the column,
//! `rep:facet(tags)`) to the property with [`parse_facet_field`]; a
//! property the rule does not configure with `facets = true` opts the
//! index out. The properties, in restriction order, are the plan
//! attribute `oak.facet.fields` ([`plan_facet_fields`]), which the
//! feature is built with ([`Facets::new`]).
//!
//! # Counting
//!
//! On the first facet column a row reads, `DelayedLuceneFacetProvider`
//! acquires the index node anew and runs `FacetHelper.getFacets` once for
//! every plan field, caching each column. Per field: the reader state over
//! `<field>_facet` (an `IllegalArgumentException`, caught and logged,
//! when no leaf has that sorted-set field or a term is not `dim␟label`:
//! the field then has no facets), then `FacetsCollector.search(searcher,
//! query, null, 1, INDEXORDER, fc)` — the set of **every live document the
//! query matches**, whatever the query engine later filters, pages or
//! de-duplicates — and the counts per global ordinal (the merged, byte
//! ordered term space of the leaves).
//!
//! `getTopChildren(topChildren, dim)` answers `null` for a field without
//! facets, a dimension without terms, no counted label, `topN <= 0` or,
//! once a label is counted, `topN` past `MAX_ARRAY_LENGTH`
//! (`IllegalArgumentException`, caught). A `topN` whose queue would
//! exhaust the image's heap is refused (`R-query-heap`). Otherwise the labels by count
//! descending, then ordinal (label byte order) ascending, cut at `topN`.
//!
//! The mode (`facets/secure`, default SECURE) changes nothing for the
//! admin session froe answers as, every path being accessible, except
//! what it reads: SECURE, and STATISTICAL with fewer hits than its sample
//! size, read every matching document's stored `:path` once the top
//! labels are known — a document without one is a `NullPointerException`.
//! STATISTICAL with as many hits as its sample reads a random sample
//! (`Random(seed)`, the seed random unless the definition sets `seed`)
//! and froe reads none: an Oak-written document always stores `:path`.
//!
//! # The column
//!
//! `IndexResultRow.getValue` writes the facets with `JsopBuilder` —
//! `{"label":count,…}`, no whitespace, keys escaped as
//! [`jsop_encode`] does — and every row carries the same value. A `null`
//! facet list leaves the column to the path row, which has none: the
//! column is absent from the row. An exception counting is rethrown as
//! `new RuntimeException(e)`.

#![allow(
    dead_code,
    reason = "the Lucene planner (1354) calls `plan_facet_fields` and the cursor (1357) constructs the feature per plan"
)]

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};

use crate::content::node::{NodeState, PropertyValues};
use crate::content::property::PropertyType as ContentType;
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::INDEX_DATA_CHILD_NAME;
use crate::index::lucene::documents::config_util::Reader;
use crate::index::lucene::documents::facets::facet_field_name;
use crate::index::lucene::search::api::{
    Collector, LeafReaderView, NO_MORE_ORDS, Query, Scorer, SearchError,
};
use crate::index::lucene::search::reader::segment::index_error;
use crate::index::lucene::search::reader::view::{IndexReaderView, open_index_directory};
use crate::index::lucene::search::scoring::searcher::IndexSearcher;
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{IndexPlan, IndexRow, QueryContext};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

/// `QueryConstants.REP_FACET`: the restriction a facet column adds, and
/// every facet column's prefix.
pub(crate) const REP_FACET: &str = "rep:facet";

/// `IndexDefinition.DEFAULT_FACET_COUNT`, `topChildren`'s default.
const DEFAULT_FACET_COUNT: i32 = 10;

/// `FulltextIndexConstants.STATISTICAL_FACET_SAMPLE_SIZE_DEFAULT`; the
/// image sets no `oak.facet.statistical.sampleSize`.
const DEFAULT_SAMPLE_SIZE: i32 = 1000;

/// `FacetsConfig.DELIM_CHAR`.
const DELIMITER: u16 = 0x1f;

/// `FacetsConfig.ESCAPE_CHAR`.
const ESCAPE: u16 = 0x1e;

/// `FieldNames.PATH`.
const PATH_FIELD: &str = ":path";

/// The `NullPointerException` text of `document.getField(PATH)
/// .stringValue()` on a document without `:path`, as the image's JVM
/// words it (`tests/fixtures/query-facets`, case `nopath`).
const NO_PATH_MESSAGE: &str = "Cannot invoke \"org.apache.lucene.index.IndexableField.stringValue()\" because the return value of \"org.apache.lucene.document.Document.getField(String)\" is null";

/// oak-lucene's `ArrayUtil.MAX_ARRAY_LENGTH` (`Integer.MAX_VALUE - 256`,
/// not Lucene 4.7.2's): `PriorityQueue(maxSize)` past it throws
/// `IllegalArgumentException("maxSize must be <= 2147483391; got: …")`
/// rather than allocate, whatever the heap.
const MAX_ARRAY_LENGTH: i32 = i32::MAX - 256;

/// `topN` above which froe refuses (`R-query-heap`) rather than answer:
/// Lucene's `TopOrdAndIntQueue` is `new Object[topN + 1]`, and the point
/// where that throws `OutOfMemoryError: Java heap space` (an `Error`, which
/// `IndexResultRow.getValue` does not catch, so the query fails) depends
/// on the JVM's ergonomic heap. The probe `tests/fixtures/query-facets/heap`
/// (`run.sh`, `out.txt`) measured the pinned image on an 8 GiB podman
/// machine: `MaxHeapSize` 2 074 083 328 bytes, compressed oops, G1; in an
/// otherwise empty heap `topN` 516 947 963 allocates and 516 947 964 runs
/// out of heap, every `topN` up to `MAX_ARRAY_LENGTH` failing the same way
/// and none reaching the VM's array-size limit. A running Sling holds part
/// of that heap, so the bound is 2^26 (a 256 MiB array), an eighth of the
/// empty-heap failure point. Task 1373 confirmed the bound against Sling's
/// live heap in the same image (plan 0013 STATUS, "From 1373"): out of
/// memory near 517 MB, a peak live heap of about 300 MB.
const TOP_N_HEAP_LIMIT: i32 = 1 << 26;

/// `SecureFacetConfiguration.MODE`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FacetMode {
    /// `SECURE`, the default.
    Secure,
    /// `STATISTICAL`.
    Statistical,
    /// `INSECURE`.
    Insecure,
}

/// The facet settings of a definition: `getSecureFacetConfiguration()`
/// and `getNumberOfTopFacets()`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FacetSettings {
    /// `getMode()`.
    pub(crate) mode: FacetMode,
    /// `getStatisticalFacetSampleSize()` (meaningful in STATISTICAL).
    pub(crate) sample_size: i32,
    /// `getNumberOfTopFacets()`: `facets/topChildren`, default 10.
    pub(crate) top_children: i32,
}

impl Default for FacetSettings {
    /// A definition without a `facets` child.
    fn default() -> Self {
        Self {
            mode: FacetMode::Secure,
            sample_size: -1,
            top_children: DEFAULT_FACET_COUNT,
        }
    }
}

impl FacetSettings {
    /// The settings of the definition node `definition` at `path`, read
    /// as `IndexDefinition`'s constructor reads them.
    ///
    /// # Errors
    ///
    /// A setting Oak cannot convert; Oak's definition fails to build
    /// then, before any query (`definition_settings::check`).
    pub(crate) fn read(definition: &NodeState<'_>, path: &str) -> Result<Self, QueryError> {
        let failed = |error: IndexError| runtime(error.to_string());
        let Some(facets) = definition
            .child_node("facets")
            .map_err(|e| failed(e.into()))?
        else {
            return Ok(Self::default());
        };
        let reader = Reader::constructor(path);
        // `SecureFacetConfiguration.getMode`: a single BOOLEAN is read as
        // one, anything else through `getValue(Type.STRING)`; absent, the
        // image's unset `oak.facets.secure` gives "default".
        let mode_text = match facets.property("secure").map_err(|e| failed(e.into()))? {
            Some(secure)
                if secure.property_type == ContentType::Boolean
                    && matches!(secure.values, PropertyValues::Single(_)) =>
            {
                let secure = reader.direct_boolean(&facets, &secure).map_err(failed)?;
                Some(if secure { "secure" } else { "insecure" }.to_owned())
            }
            Some(secure) => Some(reader.direct_string(&facets, &secure).map_err(failed)?),
            None => None,
        };
        let mode = match mode_text.as_deref() {
            Some("insecure") => FacetMode::Insecure,
            Some("statistical") => FacetMode::Statistical,
            _ => FacetMode::Secure,
        };
        let sample_size = if mode == FacetMode::Statistical {
            // `getStatisticalFacetSampleSize`: a positive `sampleSize`,
            // else the JVM default.
            let size = reader
                .int(&facets, "sampleSize", DEFAULT_SAMPLE_SIZE)
                .map_err(failed)?;
            if size > 0 { size } else { DEFAULT_SAMPLE_SIZE }
        } else {
            -1
        };
        let top_children = reader
            .int(&facets, "topChildren", DEFAULT_FACET_COUNT)
            .map_err(failed)?;
        Ok(Self {
            mode,
            sample_size,
            top_children,
        })
    }
}

/// `FulltextIndex.parseFacetField(column)`: `column.substring(10,
/// column.length() - 1)` over UTF-16 units, the property of
/// `rep:facet(property)`.
///
/// A lone surrogate the cut leaves (a column ending in a supplementary
/// character) becomes U+FFFD: no property name holds one, so the planner
/// opts out either way.
///
/// # Errors
///
/// A column shorter than `rep:facet()`: Java's
/// `StringIndexOutOfBoundsException`, worded as the image's JVM words a
/// `substring` range.
pub(crate) fn parse_facet_field(column: &str) -> Result<String, QueryError> {
    let units: Vec<u16> = column.encode_utf16().collect();
    let begin = REP_FACET.len() + 1;
    let end = units.len().checked_sub(1);
    match end {
        Some(end) if begin <= end => Ok(String::from_utf16_lossy(&units[begin..end])),
        _ => Err(QueryError::new(
            "java.lang.StringIndexOutOfBoundsException",
            format!(
                "Range [{begin}, {}) out of bounds for length {}",
                i64::try_from(units.len()).unwrap_or(i64::MAX) - 1,
                units.len()
            ),
        )),
    }
}

/// `FulltextIndex.convertFacetFieldNameToColumnName`.
pub(crate) fn facet_column(field: &str) -> String {
    format!("{REP_FACET}({field})")
}

/// The `rep:facet` restrictions' columns, in the filter's order (one
/// key's list of `filter.getPropertyRestrictions()`).
fn facet_restriction_columns(filter: &Filter) -> Vec<String> {
    filter
        .property_restrictions
        .get(&REP_FACET.to_owned())
        .iter()
        .filter_map(
            |restriction| match restriction.first.as_ref()?.values.first()? {
                // A column name of the statement, as above.
                Value::String(text) => Some(text.clone().into_lossy()),
                _ => None,
            },
        )
        .collect()
}

/// The facet part of `FulltextIndexPlanner.getPlanBuilder`, run when the
/// rule has `propertyIndexEnabled`: each `rep:facet` restriction's
/// property, in restriction order, or `None` (opt out) at the first whose
/// property `is_facet` rejects (`indexingRule.getConfig(prop)` is `null`
/// or not `facets = true`). An empty list sets no `oak.facet.fields`.
///
/// # Errors
///
/// [`parse_facet_field`]'s.
pub(crate) fn plan_facet_fields(
    filter: &Filter,
    mut is_facet: impl FnMut(&str) -> bool,
) -> Result<Option<Vec<String>>, QueryError> {
    let mut fields = Vec::new();
    for column in facet_restriction_columns(filter) {
        let field = parse_facet_field(&column)?;
        if !is_facet(&field) {
            return Ok(None);
        }
        fields.push(field);
    }
    Ok(Some(fields))
}

/// Facet columns and their values, in the order read.
type Columns = Vec<(String, Option<PropertyValue>)>;

/// The facet feature of one plan: the definition, its facet settings
/// and the plan's `oak.facet.fields`.
///
/// One per executed plan, as Oak's `DelayedLuceneFacetProvider` is one per
/// cursor: it caches the columns once counted.
pub(crate) struct Facets<'definition> {
    definition: &'definition IndexDefinition,
    settings: FacetSettings,
    /// `plan.getAttribute(ATTR_FACET_FIELDS)`, empty when unset.
    fields: Vec<String>,
    /// The columns, once counted.
    cache: RefCell<Option<Columns>>,
}

impl<'definition> Facets<'definition> {
    /// The feature of `definition` with `settings` for a plan whose
    /// `oak.facet.fields` are `fields`.
    pub(crate) fn new(
        definition: &'definition IndexDefinition,
        settings: FacetSettings,
        fields: Vec<String>,
    ) -> Self {
        Self {
            definition,
            settings,
            fields,
            cache: RefCell::new(None),
        }
    }

    /// The node of the definition under the query's root.
    fn definition_node<'a>(&self, cx: &QueryContext<'a>) -> Result<NodeState<'a>, QueryError> {
        let mut node = cx.root;
        for name in self
            .definition
            .path
            .split('/')
            .filter(|name| !name.is_empty())
        {
            node = node
                .child_node(name)
                .map_err(|error| runtime(error.to_string()))?
                .ok_or_else(|| {
                    runtime(format!("no index definition at {}", self.definition.path))
                })?;
        }
        Ok(node)
    }

    /// Every facet column of `filter` with its value, counted over a
    /// fresh searcher (`acquireIndexNode`).
    fn columns(
        &self,
        query: &Query,
        filter: &Filter,
        cx: &QueryContext<'_>,
    ) -> Result<Columns, QueryError> {
        let node = self.definition_node(cx)?;
        let directory = open_index_directory(
            cx.provider,
            &node,
            self.definition,
            INDEX_DATA_CHILD_NAME,
            cx.data_store,
        )
        .map_err(|error| wrapped(&error))?;
        let reader = match &directory {
            Some(directory) => IndexReaderView::open(directory).map_err(|error| wrapped(&error))?,
            None => None,
        };
        // The cursor searched this reader already; without one there is
        // nothing to count.
        let Some(reader) = reader else {
            return Ok(Vec::new());
        };
        let searcher = IndexSearcher::new(&reader, cx.settings.boolean_clause_limit);
        facet_columns(
            &searcher,
            query,
            &self.fields,
            self.settings,
            &facet_restriction_columns(filter),
        )
    }
}

impl LuceneFeature for Facets<'_> {
    fn wants(&self, filter: &Filter) -> bool {
        !filter
            .property_restrictions
            .get(&REP_FACET.to_owned())
            .is_empty()
    }

    fn summarize(
        &self,
        query: &Query,
        plan: &IndexPlan,
        _leaves: &[&dyn LeafReaderView],
        row: &mut IndexRow,
        cx: &QueryContext<'_>,
    ) -> Result<(), QueryError> {
        let cached = self.cache.borrow().clone();
        let columns = if let Some(columns) = cached {
            columns
        } else {
            // An exception is not cached: Oak counts again on the next
            // row's read.
            let columns = self.columns(query, &plan.filter, cx)?;
            *self.cache.borrow_mut() = Some(columns.clone());
            columns
        };
        for (column, value) in columns {
            if value.is_some() {
                row.columns.push((column, value));
            }
        }
        Ok(())
    }
}

/// The value of every column in `columns` (de-duplicated, in order), as
/// `IndexResultRow.getValue` reads it through the provider's cache over
/// `fields`.
///
/// # Errors
///
/// What counting raises, as `new RuntimeException(e)`; a refusal stays
/// one.
pub(crate) fn facet_columns(
    searcher: &IndexSearcher<'_, '_>,
    query: &Query,
    fields: &[String],
    settings: FacetSettings,
    columns: &[String],
) -> Result<Columns, QueryError> {
    let facets = if fields.is_empty() {
        None
    } else {
        Some(count_facets(searcher, query, fields).map_err(|error| wrapped(&error))?)
    };
    // `fillFacetCache`: every plan column, in order.
    let mut cache: HashMap<String, Option<String>> = HashMap::new();
    if let Some(facets) = &facets {
        for field in fields {
            let labels = facets
                .top_children(searcher, settings, field)
                .map_err(|error| wrapped(&error))?;
            cache.insert(facet_column(field), labels.as_deref().map(facet_json));
        }
    }
    let mut values = Vec::new();
    for column in columns {
        if values.iter().any(|(seen, _)| seen == column) {
            continue;
        }
        let json = if let Some(json) = cache.get(column) {
            json.clone()
        } else {
            // `getFacetsUncached(numberOfFacets, column)`.
            let field = parse_facet_field(column).map_err(|error| {
                let mut message = JavaText::from(format!("{}: ", error.java_class));
                message.push_text(&error.message);
                QueryError::new(RUNTIME_EXCEPTION, message).caused_by(error)
            })?;
            let labels = match &facets {
                Some(facets) => facets
                    .top_children(searcher, settings, &field)
                    .map_err(|error| wrapped(&error))?,
                None => None,
            };
            labels.as_deref().map(facet_json)
        };
        let value = json
            .map(|json| PropertyValue::single(PropertyType::String, Value::String(json.into())));
        values.push((column.clone(), value));
    }
    Ok(values)
}

// ---------------------------------------------------------------------------
// Counting.

/// One label's count: `LabelAndValue`, the label in UTF-16 units.
pub(crate) type LabelCount = (Vec<u16>, i32);

/// `MultiFacets` over the plan fields whose reader state could be built.
pub(crate) struct MultiFacets {
    fields: HashMap<String, FieldCounts>,
}

/// `SortedSetDocValuesFacetCounts` of one field, with what the secure
/// and statistical counts read.
struct FieldCounts {
    /// Each global ordinal's `stringToPath` components (`dim`, `label`).
    terms: Vec<(Vec<u16>, Vec<u16>)>,
    /// `prefixToOrdRange`: the dimension's first and last ordinal.
    ranges: HashMap<Vec<u16>, (usize, usize)>,
    /// `counts`, per global ordinal.
    counts: Vec<i32>,
    /// The matching documents, per leaf in order.
    matches: std::rc::Rc<Vec<Vec<i32>>>,
}

/// `FacetHelper.getFacets` for `fields` (not empty).
///
/// # Errors
///
/// What reading the doc values or searching raises.
pub(crate) fn count_facets(
    searcher: &IndexSearcher<'_, '_>,
    query: &Query,
    fields: &[String],
) -> Result<MultiFacets, SearchError> {
    let mut matches: Option<std::rc::Rc<Vec<Vec<i32>>>> = None;
    let mut counted = HashMap::new();
    for field in fields {
        // `new DefaultSortedSetDocValuesReaderState(reader, field_facet)`:
        // an `IllegalArgumentException` skips the field.
        let Some(state) = reader_state(searcher, &facet_field_name(field))? else {
            continue;
        };
        // `FacetsCollector.search`: every field searches anew, with the
        // same matches; froe searches once.
        let matches = if let Some(matches) = &matches {
            std::rc::Rc::clone(matches)
        } else {
            let found = std::rc::Rc::new(matching_documents(searcher, query)?);
            matches = Some(std::rc::Rc::clone(&found));
            found
        };
        let counts = count(searcher, &state, &matches)?;
        counted.insert(
            field.clone(),
            FieldCounts {
                terms: state.terms,
                ranges: state.ranges,
                counts,
                matches,
            },
        );
    }
    Ok(MultiFacets { fields: counted })
}

/// `DefaultSortedSetDocValuesReaderState`: the global term space and the
/// segment-to-global ordinal maps.
struct ReaderState {
    /// The doc-values field, `<property>_facet`.
    field: String,
    terms: Vec<(Vec<u16>, Vec<u16>)>,
    ranges: HashMap<Vec<u16>, (usize, usize)>,
    /// Per leaf, each segment ordinal's global ordinal; `None` for a leaf
    /// without the field.
    global: Vec<Option<Vec<usize>>>,
}

/// The reader state of `field`, `None` for Lucene's
/// `IllegalArgumentException`s: no leaf with sorted-set doc values for it
/// (`SlowCompositeReaderWrapper` answers `null`), more than
/// `Integer.MAX_VALUE` terms, or a term that is not `dim␟label`.
fn reader_state(
    searcher: &IndexSearcher<'_, '_>,
    field: &str,
) -> Result<Option<ReaderState>, SearchError> {
    let mut per_leaf: Vec<Option<Vec<Vec<u8>>>> = Vec::new();
    for leaf in searcher.leaves() {
        let Some(values) = leaf.sorted_set_doc_values(field)? else {
            per_leaf.push(None);
            continue;
        };
        let mut terms = Vec::new();
        for ord in 0..values.value_count().max(0) {
            terms.push(values.lookup_ord(ord)?);
        }
        per_leaf.push(Some(terms));
    }
    if per_leaf.iter().all(Option::is_none) {
        return Ok(None);
    }
    // `OrdinalMap`: the leaves' terms merged in byte order, one global
    // ordinal each (a single leaf's ordinals are already that).
    let merged: BTreeSet<&[u8]> = per_leaf
        .iter()
        .flatten()
        .flat_map(|terms| terms.iter().map(Vec::as_slice))
        .collect();
    if i32::try_from(merged.len()).is_err() {
        return Ok(None);
    }
    let merged: Vec<&[u8]> = merged.into_iter().collect();
    let global = per_leaf
        .iter()
        .map(|terms| {
            terms.as_ref().map(|terms| {
                terms
                    .iter()
                    .map(|term| merged.binary_search(&term.as_slice()).unwrap_or(0))
                    .collect()
            })
        })
        .collect();
    let mut terms = Vec::with_capacity(merged.len());
    let mut ranges = HashMap::new();
    let mut last: Option<(Vec<u16>, usize)> = None;
    for (ord, bytes) in merged.iter().enumerate() {
        let mut components = string_to_path(&utf8_to_utf16(bytes)?);
        if components.len() != 2 {
            return Ok(None);
        }
        let label = components.pop().unwrap_or_default();
        let dim = components.pop().unwrap_or_default();
        match &last {
            Some((last_dim, _)) if *last_dim == dim => {}
            _ => {
                if let Some((last_dim, start)) = last.take() {
                    ranges.insert(last_dim, (start, ord - 1));
                }
                last = Some((dim.clone(), ord));
            }
        }
        terms.push((dim, label));
    }
    if let Some((last_dim, start)) = last {
        ranges.insert(last_dim, (start, merged.len() - 1));
    }
    Ok(Some(ReaderState {
        field: field.to_owned(),
        terms,
        ranges,
        global,
    }))
}

/// `FacetsCollector`: per leaf, the live documents the query matches,
/// ascending (its `FixedBitSet`).
struct MatchingDocs {
    leaves: Vec<Vec<i32>>,
}

impl Collector for MatchingDocs {
    fn set_next_reader(&mut self, _leaf: &dyn LeafReaderView) -> Result<(), SearchError> {
        self.leaves.push(Vec::new());
        Ok(())
    }

    fn collect(&mut self, doc: i32, _scorer: &mut dyn Scorer) -> Result<(), SearchError> {
        if let Some(docs) = self.leaves.last_mut() {
            docs.push(doc);
        }
        Ok(())
    }

    /// `MultiCollector` of the out-of-order `TopFieldCollector` and a
    /// `FacetsCollector` that keeps no scores: both accept.
    fn accepts_docs_out_of_order(&self) -> bool {
        true
    }
}

/// The documents `query` matches, per leaf, ascending.
fn matching_documents(
    searcher: &IndexSearcher<'_, '_>,
    query: &Query,
) -> Result<Vec<Vec<i32>>, SearchError> {
    let mut collector = MatchingDocs { leaves: Vec::new() };
    searcher.search_collector(query, &mut collector)?;
    for docs in &mut collector.leaves {
        docs.sort_unstable();
        docs.dedup();
    }
    Ok(collector.leaves)
}

/// `SortedSetDocValuesFacetCounts.count`: each matching document's
/// ordinals, mapped to global ones (`int` counts, which wrap as Java's).
fn count(
    searcher: &IndexSearcher<'_, '_>,
    state: &ReaderState,
    matches: &[Vec<i32>],
) -> Result<Vec<i32>, SearchError> {
    let mut counts = vec![0_i32; state.terms.len()];
    for ((leaf, docs), global) in searcher.leaves().iter().zip(matches).zip(&state.global) {
        let Some(global) = global else {
            continue;
        };
        let Some(mut values) = leaf.sorted_set_doc_values(&state.field)? else {
            continue;
        };
        for &doc in docs {
            values.set_document(doc)?;
            loop {
                let ord = values.next_ord()?;
                if ord == NO_MORE_ORDS {
                    break;
                }
                let global = usize::try_from(ord)
                    .ok()
                    .and_then(|ord| global.get(ord))
                    .ok_or_else(|| {
                        SearchError::Corrupt(format!("sorted-set ordinal {ord} out of range"))
                    })?;
                counts[*global] = counts[*global].wrapping_add(1);
            }
        }
    }
    Ok(counts)
}

impl MultiFacets {
    /// `getTopChildren(topN, dim)` through `MultiFacets` and the
    /// provider's `IllegalArgumentException` catch: `None` for a field
    /// without facets, `topN <= 0`, a dimension without terms or without
    /// a counted label, and a `topN` past `MAX_ARRAY_LENGTH`.
    ///
    /// # Errors
    ///
    /// The secure count's stored-field read; `R-query-heap` past froe's
    /// bound on `topN`.
    pub(crate) fn top_children(
        &self,
        searcher: &IndexSearcher<'_, '_>,
        settings: FacetSettings,
        dim: &str,
    ) -> Result<Option<Vec<LabelCount>>, SearchError> {
        let Some(field) = self.fields.get(dim) else {
            return Ok(None);
        };
        let top_n = settings.top_children;
        if top_n <= 0 {
            return Ok(None);
        }
        let dim_units: Vec<u16> = dim.encode_utf16().collect();
        let Some(&(start, end)) = field.ranges.get(&dim_units) else {
            return Ok(None);
        };
        // `getDim`: the counted ordinals of the range, by count
        // descending, then ordinal ascending; `TopOrdAndIntQueue` keeps
        // the first `topN` of that order.
        let mut counted: Vec<(i32, usize)> = (start..=end)
            .filter(|&ord| field.counts[ord] > 0)
            .map(|ord| (field.counts[ord], ord))
            .collect();
        if counted.is_empty() {
            return Ok(None);
        }
        // `new TopOrdAndIntQueue(topN)`, created once a label is counted:
        // past `MAX_ARRAY_LENGTH` an `IllegalArgumentException`, caught
        // like `topN <= 0`, before any stored field is read.
        if top_n > MAX_ARRAY_LENGTH {
            return Ok(None);
        }
        if top_n > TOP_N_HEAP_LIMIT {
            return Err(SearchError::Refused {
                rule: "R-query-heap",
                message: format!("a facet queue of {top_n} entries (topChildren)"),
            });
        }
        counted.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        counted.truncate(usize::try_from(top_n).unwrap_or(usize::MAX));
        let labels = counted
            .into_iter()
            .map(|(count, ord)| (field.terms[ord].1.clone(), count))
            .collect();
        // SECURE, and STATISTICAL below its sample size, read each
        // matching document's stored `:path` (`filterFacet`,
        // `getAccessibleSampleCount`); every path is accessible.
        let hits: usize = field.matches.iter().map(Vec::len).sum();
        let reads = match settings.mode {
            FacetMode::Secure => true,
            FacetMode::Statistical => {
                i64::try_from(hits).unwrap_or(i64::MAX) < i64::from(settings.sample_size)
            }
            FacetMode::Insecure => false,
        };
        if reads {
            read_paths(searcher, &field.matches)?;
        }
        Ok(Some(labels))
    }
}

/// `reader.document(docId).getField(PATH).stringValue()` for every
/// matching document.
fn read_paths(searcher: &IndexSearcher<'_, '_>, matches: &[Vec<i32>]) -> Result<(), SearchError> {
    for (leaf, docs) in searcher.leaves().iter().zip(matches) {
        let path = leaf.field(PATH_FIELD).map(|info| info.number);
        for &doc in docs {
            let document = leaf.document(doc)?;
            let stored = path
                .is_some_and(|number| document.fields.iter().any(|(field, _)| *field == number));
            if !stored {
                return Err(SearchError::Corrupt(NO_PATH_MARKER.to_owned()));
            }
        }
    }
    Ok(())
}

/// The [`SearchError::Corrupt`] detail that stands for the missing
/// `:path` `NullPointerException`.
const NO_PATH_MARKER: &str = "facet document without :path";

// ---------------------------------------------------------------------------
// Text.

/// `FacetsConfig.stringToPath`: split on U+001F, U+001E escaping the next
/// unit; an empty string has no component.
fn string_to_path(units: &[u16]) -> Vec<Vec<u16>> {
    if units.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut part = Vec::new();
    let mut escaped = false;
    for &unit in units {
        if escaped {
            part.push(unit);
            escaped = false;
        } else if unit == ESCAPE {
            escaped = true;
        } else if unit == DELIMITER {
            parts.push(std::mem::take(&mut part));
        } else {
            part.push(unit);
        }
    }
    parts.push(part);
    parts
}

/// Lucene 4.7's `UnicodeUtil.UTF8toUTF16` (`BytesRef.utf8ToString`): the
/// lead byte decides the length, continuation bytes give their low six
/// bits whatever they are, and a four-byte sequence is a surrogate pair
/// from `0xFFFF` up.
///
/// # Errors
///
/// A sequence cut by the end of the term: Java reads on into the
/// `BytesRef`'s buffer, which froe does not reproduce.
fn utf8_to_utf16(bytes: &[u8]) -> Result<Vec<u16>, SearchError> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut at = 0;
    let continuation = |at: usize| -> Result<u32, SearchError> {
        bytes
            .get(at)
            .map(|byte| u32::from(byte & 0x3f))
            .ok_or_else(|| SearchError::Corrupt("a cut UTF-8 sequence".to_owned()))
    };
    #[expect(
        clippy::cast_possible_truncation,
        reason = "Java's (char) casts, which keep the low sixteen bits"
    )]
    while let Some(&lead) = bytes.get(at) {
        let lead = u32::from(lead);
        at += 1;
        if lead < 0xc0 {
            units.push(lead as u16);
        } else if lead < 0xe0 {
            units.push((((lead & 0x1f) << 6) + continuation(at)?) as u16);
            at += 1;
        } else if lead < 0xf0 {
            units.push(
                (((lead & 0xf) << 12) + (continuation(at)? << 6) + continuation(at + 1)?) as u16,
            );
            at += 2;
        } else {
            let code = ((lead & 0x7) << 18)
                + (continuation(at)? << 12)
                + (continuation(at + 1)? << 6)
                + continuation(at + 2)?;
            at += 3;
            if code < 0xffff {
                units.push(code as u16);
            } else {
                let half = i64::from(code) - 0x1_0000;
                units.push(((half >> 10) + 0xd800) as u16);
                units.push(((half & 0x3ff) + 0xdc00) as u16);
            }
        }
    }
    Ok(units)
}

/// `JsopBuilder.encode` of one string: quoted, with `"`, `\`, `\b`,
/// `\f`, `\n`, `\r`, `\t` escaped as such, other units below U+0020 and
/// a broken surrogate as `\u%04x` — but only when some unit needs it
/// (`shouldEscape`: `"`, `\`, below U+0020, or a high surrogate); a lone
/// low surrogate alone is kept raw.
pub(crate) fn jsop_encode(units: &[u16], out: &mut Vec<u16>) {
    let should_escape = |unit: u16| {
        unit == u16::from(b'"')
            || unit == u16::from(b'\\')
            || unit < 0x20
            || (0xd800..=0xdbff).contains(&unit)
    };
    out.push(u16::from(b'"'));
    if !units.iter().any(|&unit| should_escape(unit)) {
        out.extend_from_slice(units);
        out.push(u16::from(b'"'));
        return;
    }
    let ascii = |out: &mut Vec<u16>, text: &str| out.extend(text.encode_utf16());
    let mut at = 0;
    while at < units.len() {
        let unit = units[at];
        match unit {
            0x22 => ascii(out, "\\\""),
            0x5c => ascii(out, "\\\\"),
            0x08 => ascii(out, "\\b"),
            0x0c => ascii(out, "\\f"),
            0x0a => ascii(out, "\\n"),
            0x0d => ascii(out, "\\r"),
            0x09 => ascii(out, "\\t"),
            _ if unit < 0x20 => ascii(out, &format!("\\u{unit:04x}")),
            0xd800..=0xdfff => {
                let pair = (0xd800..=0xdbff).contains(&unit)
                    && units
                        .get(at + 1)
                        .is_some_and(|next| (0xdc00..=0xdfff).contains(next));
                if pair {
                    out.push(unit);
                    out.push(units[at + 1]);
                    at += 1;
                } else {
                    ascii(out, &format!("\\u{unit:04x}"));
                }
            }
            _ => out.push(unit),
        }
        at += 1;
    }
    out.push(u16::from(b'"'));
}

/// The column value: `JsopBuilder().object()`, `key(label).value(count)`
/// per facet, `endObject()`.
///
/// A lone low surrogate `JsopBuilder` keeps raw (only invalid index bytes
/// can produce one) becomes U+FFFD.
pub(crate) fn facet_json(facets: &[LabelCount]) -> String {
    let mut out: Vec<u16> = vec![u16::from(b'{')];
    for (index, (label, count)) in facets.iter().enumerate() {
        if index > 0 {
            out.push(u16::from(b','));
        }
        jsop_encode(label, &mut out);
        out.push(u16::from(b':'));
        out.extend(count.to_string().encode_utf16());
    }
    out.push(u16::from(b'}'));
    String::from_utf16_lossy(&out)
}

// ---------------------------------------------------------------------------
// Errors.

/// `java.lang.RuntimeException`.
const RUNTIME_EXCEPTION: &str = "java.lang.RuntimeException";

/// An exception outside the facet count proper.
fn runtime(message: String) -> QueryError {
    QueryError::new(RUNTIME_EXCEPTION, message)
}

/// A counting error as `IndexResultRow.getValue` throws it: `new
/// RuntimeException(e)`, whose message is `e.toString()`. A refusal stays
/// one.
fn wrapped(error: &SearchError) -> QueryError {
    if let SearchError::Refused { rule, message } = error {
        return QueryError::refused(rule, message.clone());
    }
    if let Some(IndexError::Refused { rule, reason, .. }) = index_error(error) {
        return QueryError::refused(rule, reason.clone());
    }
    let (class, message) = match error {
        SearchError::Corrupt(detail) if detail == NO_PATH_MARKER => {
            ("java.lang.NullPointerException", NO_PATH_MESSAGE.to_owned())
        }
        SearchError::TooManyClauses => (
            "org.apache.lucene.search.BooleanQuery$TooManyClauses",
            "maxClauseCount is set to 1024".to_owned(),
        ),
        other => ("java.io.IOException", other.to_string()),
    };
    QueryError::new(RUNTIME_EXCEPTION, format!("{class}: {message}"))
        .caused_by(QueryError::new(class, message))
}
