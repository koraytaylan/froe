//! Lucene excerpts: the `rep:excerpt` values the index highlights for
//! each hit, through the postings or weighted-span highlighter, as
//! `LuceneFeature::decorate`.
//!
//! QI §6.2, QI §6.2.2 and QI §8.5 specify it. Task 1359
//! `return-lucene-excerpts` of plan 0013 fills this module, a port of
//! `LucenePropertyIndex.getExcerpt` (oak-lucene 1.90.0, Apache-licensed)
//! and of the per-batch setup in `loadDocs`:
//!
//! 1. the restriction values (column names) become field names: `.` for
//!    `rep:excerpt` and `rep:excerpt(.)`, the text inside the parentheses
//!    otherwise, cut with Java's `substring`;
//! 2. the postings highlighter over the document's stored `full:` fields
//!    when the merged field infos have positions and offsets — only those
//!    a property column names unless a node column is asked for;
//! 3. when that answered nothing, the fallback highlighter over every
//!    stored `:fulltext` and `full:` field in document order;
//! 4. a node column joins every excerpt found with `...`, in `HashMap`
//!    order, and only the requested columns are kept.
//!
//! Every map and set is Java's `HashMap`/`HashSet` in the image's
//! iteration order, the `null` key included, since that order decides
//! which highlight a node column keeps and how it is joined.
//!
//! # Errors as Oak meets them
//!
//! `getExcerpt` runs inside `loadDocs`' `try … catch (Exception e)`: an
//! exception it lets out ends the cursor's rows (the rows queued before it
//! stay), a `java.lang.Error` escapes. Inside it the postings step catches
//! every `Exception`, and the fallback step catches
//! `InvalidTokenOffsetsException` per field; the multi-term rewrite's
//! `BooleanQuery.TooManyClauses` and an analyzer's exception leave
//! `getExcerpt`. froe's refusals always escape.
//!
//! # What Oak reads lazily
//!
//! Oak's `FulltextIndex.FulltextPathCursor` row reads
//! `resultRow.excerpts.get(columnName)` for any column starting
//! `rep:excerpt`, when the column is read. `excerpts` is `null` on a
//! Lucene document row of a filter without a `rep:excerpt` restriction
//! (an excerpt column only in a condition or an order, never selected)
//! and on every spellcheck and suggest row: that read throws a
//! `NullPointerException`. froe's `IndexRow` cannot yet carry a column
//! that throws when read, so such a row reads every excerpt column as
//! null. The hook is the engine's read of an index row's column,
//! `RowView::index_column` in `query/engine/selection/row.rs` (and
//! `query/engine/driver/columns.rs`, which looks columns up the same
//! way): it must throw there for a `rep:excerpt…` name when the row
//! marks its excerpt map as null, which `IndexRow` must be extended to
//! carry (the engine follow-up to task 1338). Rows this feature
//! decorates have a map: a column absent from it reads as null.

use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::{AnalysisError, unsupported_rule};
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::search::api::{LeafReaderView, Query, SearchError};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::multi_term::MultiTermRewriter;
use crate::index::lucene::search::text::fallback_highlight::{HighlightError, best_fragment};
use crate::index::lucene::search::text::postings_highlight::{
    PostingsHighlightError, highlight_fields,
};
use crate::index::lucene::writer::StoredValue;
use crate::java_hash::{GenericJavaHashMap, JavaHashSet, JavaHashed, JavaKey};
use crate::query::QueryError;
use crate::query::indexes::lucene::cursor::search_exception;
use crate::query::indexes::lucene::{LuceneFeature, LuceneHit};
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{IndexPlan, IndexRow, QueryContext};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

use super::similar::definition_analyzer;
use super::spellcheck::java_error;

#[cfg(test)]
mod tests;

/// `QueryConstants.REP_EXCERPT`: the restriction an excerpt column adds,
/// and the node column.
pub(crate) const REP_EXCERPT: &str = "rep:excerpt";

/// `FulltextIndexConstants.EXCERPT_NODE_FIELD_NAME`.
const NODE_FIELD: &str = ".";

/// `FieldNames.ANALYZED_FIELD_PREFIX`.
const ANALYZED_PREFIX: &str = "full:";

/// `FieldNames.FULLTEXT`.
const FULLTEXT: &str = ":fulltext";

/// `"<b>"`, the postings formatter's pre tag Oak tests for.
const BOLD: &str = "<b>";

/// `String.join`'s delimiter for a node column.
const NODE_JOIN: &str = "...";

/// The class of the Java exception a `substring` range raises.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";

/// A key of `columnNameToExcerpts`: a column, a stored field's name, or
/// Java's `null` (a postings field no property column names).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Key(Option<String>);

impl JavaHashed for Key {
    /// `HashMap.hash(null)` is 0.
    fn java_hash_code(&self) -> i32 {
        self.0.as_deref().map_or(0, JavaKey::hash_code)
    }

    fn java_equals(&self, other: &Self) -> bool {
        self == other
    }

    fn java_compare_to(&self, other: &Self) -> Option<std::cmp::Ordering> {
        match (&self.0, &other.0) {
            (Some(left), Some(right)) => Some(left.as_str().compare_to(right)),
            _ => None,
        }
    }
}

/// `columnNameToExcerpts`, values as UTF-16 (a snippet cut at
/// `maxLength`, or a fragment whose token offsets split a pair, holds
/// half a surrogate pair).
type Excerpts = GenericJavaHashMap<Key, Vec<u16>>;

/// What the columns ask for: `excerptFieldNames`,
/// `fieldNameToColumnNameMap` and `requireNodeLevelExcerpt`.
struct Columns<'c> {
    field_names: &'c JavaHashSet<String>,
    field_to_column: &'c GenericJavaHashMap<Key, String>,
    node_level: bool,
}

/// `indexNode.getDefinition().getAnalyzer()` when `filter` asks for an
/// excerpt (`addExcerpt`), else `None`: the analyzer the fallback
/// highlighter analyzes each stored value with.
///
/// # Errors
///
/// The definition's analyzer cannot be built, which planning rules out.
pub(crate) fn excerpt_analyzer(
    filter: &Filter,
    rules: &IndexingRules,
    path: &str,
) -> Result<Option<Analyzer>, QueryError> {
    if filter.property_restrictions_of(REP_EXCERPT).is_empty() {
        return Ok(None);
    }
    definition_analyzer(rules, path).map(Some)
}

/// The excerpt feature of one batch's reader: `loadDocs`' setup (the
/// columns, the merged field infos, the index analyzer) and `getExcerpt`
/// per hit.
pub(crate) struct LuceneExcerpts<'r, 'd> {
    /// The searcher's reader, which both highlighters read.
    reader: &'r IndexReaderView<'d>,
    /// `indexNode.getDefinition().getAnalyzer()`.
    analyzer: &'r Analyzer,
    /// `excerptFields`: the `rep:excerpt` restrictions' values.
    columns: JavaHashSet<String>,
    /// `fieldInfos.hasProx() && fieldInfos.hasOffsets()` of
    /// `MultiFields.getMergedFieldInfos(reader)`.
    postings: bool,
    /// `BooleanQuery.getMaxClauseCount()`, the multi-term rewrite's limit.
    clause_limit: usize,
}

impl<'r, 'd> LuceneExcerpts<'r, 'd> {
    /// The feature of `filter` over `reader`, or `None` when the filter
    /// asks for no excerpt (`addExcerpt` is false).
    pub(crate) fn new(
        filter: &Filter,
        reader: &'r IndexReaderView<'d>,
        analyzer: &'r Analyzer,
        clause_limit: usize,
    ) -> Option<Self> {
        let mut columns = JavaHashSet::new();
        for restriction in filter.property_restrictions_of(REP_EXCERPT) {
            // `pr.first.getValue(Type.STRING)`; the engine adds the column
            // name as a string.
            if let Some(Value::String(column)) = restriction
                .first
                .as_ref()
                .and_then(|value| value.values.first())
            {
                // A column name of the statement, which the model holds
                // as Rust text.
                columns.insert(column.clone().into_lossy());
            }
        }
        if columns.is_empty() {
            return None;
        }
        Some(Self {
            reader,
            analyzer,
            columns,
            postings: merged_prox_and_offsets(reader),
            clause_limit,
        })
    }

    /// `getExcerpt(query, excerptFields, analyzer, searcher, doc,
    /// mergedFieldInfos)` for the top-level document `doc`: the columns
    /// and their excerpts, in `HashMap` order.
    ///
    /// # Errors
    ///
    /// What leaves `getExcerpt` (see the module comment), and froe's
    /// refusals.
    pub(crate) fn excerpts(
        &self,
        query: &Query,
        doc: i32,
    ) -> Result<Vec<(String, Vec<u16>)>, QueryError> {
        let mut field_names = JavaHashSet::<String>::new();
        let mut field_to_column = GenericJavaHashMap::<Key, String>::new();
        let mut node_columns = JavaHashSet::<String>::new();
        for column in self.columns.iter() {
            let field = if column == REP_EXCERPT {
                NODE_FIELD.to_owned()
            } else {
                substring(column, REP_EXCERPT.len() + 1)?
            };
            if field == NODE_FIELD {
                node_columns.insert(column.to_owned());
            } else {
                field_names.insert(field.clone());
                field_to_column.insert(Key(Some(field)), column.to_owned());
            }
        }
        let node_level = !node_columns.is_empty();

        let fields = self.stored_fields(doc)?;
        let mut excerpts = Excerpts::new();

        // The postings highlighter.
        let mut names: Vec<String> = Vec::new();
        if self.postings {
            names.extend(
                fields
                    .iter()
                    .filter(|(name, _)| name.starts_with(ANALYZED_PREFIX))
                    .map(|(name, _)| name.clone()),
            );
        }
        if !node_level {
            names.retain(|name| field_names.contains(name));
        }
        if !names.is_empty() {
            let passages = vec![1; names.len()];
            match highlight_fields(&names, query, self.reader, &[doc], &passages) {
                Ok(highlights) => {
                    for (field, snippets) in highlights.iter() {
                        let value = arrays_to_string(snippets);
                        if contains(&value, BOLD) {
                            let column = field_to_column.get(&Key(Some(field.to_owned()))).cloned();
                            excerpts.insert(Key(column), value);
                        }
                    }
                }
                Err(error) => postings_failure(error)?,
            }
        }

        // The fallback highlighter, only when the postings step found
        // nothing.
        if excerpts.is_empty() {
            let columns = Columns {
                field_names: &field_names,
                field_to_column: &field_to_column,
                node_level,
            };
            self.fallback(query, &fields, &columns, &mut excerpts)?;
        }

        if node_level {
            let mut joined = Vec::new();
            for (at, value) in excerpts.values().enumerate() {
                if at > 0 {
                    joined.extend(NODE_JOIN.encode_utf16());
                }
                joined.extend_from_slice(value);
            }
            for column in node_columns.iter() {
                excerpts.insert(Key(Some(column.to_owned())), joined.clone());
            }
        }

        // `keySet().retainAll(excerptFields)`.
        Ok(excerpts
            .iter()
            .filter_map(|(key, value)| {
                let column = key.0.as_ref()?;
                self.columns
                    .contains(column)
                    .then(|| (column.clone(), value.clone()))
            })
            .collect())
    }

    /// The fallback step: `highlighter.getBestTextFragments(tokenStream,
    /// text, true, 1)` over each stored `:fulltext` and `full:` field in
    /// document order, the fragment kept under the field's column (the
    /// field's own name for a node column); a pure node request stops at
    /// the first field with a fragment.
    ///
    /// # Errors
    ///
    /// What the fallback lets out of `getExcerpt` ([`fallback_failure`]).
    fn fallback(
        &self,
        query: &Query,
        fields: &[(String, StoredValue)],
        columns: &Columns<'_>,
        excerpts: &mut Excerpts,
    ) -> Result<(), QueryError> {
        for (name, value) in fields {
            if !(name.starts_with(FULLTEXT) || name.starts_with(ANALYZED_PREFIX)) {
                continue;
            }
            let text = string_value(value)?;
            let stream = self.analyzer.tokens(name, &text);
            let mut rewrite = |query: &Query, leaf: &dyn LeafReaderView| {
                let leaves = [leaf];
                MultiTermRewriter::new(&leaves, self.clause_limit).scoring_boolean(query)
            };
            let fragment = match best_fragment(query, &stream, &text, &mut rewrite) {
                Ok(fragment) => fragment,
                // Logged and skipped.
                Err(HighlightError::InvalidTokenOffsets(_)) => continue,
                Err(error) => return Err(fallback_failure(error)),
            };
            let Some(fragment) = fragment else {
                continue;
            };
            let mut column = name
                .strip_prefix(ANALYZED_PREFIX)
                .and_then(|field| columns.field_to_column.get(&Key(Some(field.to_owned()))))
                .cloned();
            if column.is_none() && columns.node_level {
                column = Some(name.clone());
            }
            if column.is_some() {
                excerpts.insert(Key(column), fragment.text);
            }
            if columns.field_names.is_empty() {
                break;
            }
        }
        Ok(())
    }

    /// `searcher.getIndexReader().document(docID).getFields()`: each
    /// stored field's name and value, in the document's order.
    fn stored_fields(&self, doc: i32) -> Result<Vec<(String, StoredValue)>, QueryError> {
        let read = |error: &SearchError| search_exception(error);
        let document = self.reader.document(doc).map_err(|error| read(&error))?;
        let (ord, _) = self
            .reader
            .composite()
            .leaf_of(doc)
            .ok_or_else(|| read(&SearchError::Corrupt(format!("no leaf holds {doc}"))))?;
        let infos = self.reader.composite().leaves()[ord].field_infos();
        document
            .fields
            .into_iter()
            .map(|(number, value)| {
                let info = infos.by_number(number).ok_or_else(|| {
                    read(&SearchError::Corrupt(format!(
                        "a stored field numbered {number} the segment does not declare"
                    )))
                })?;
                Ok((info.info.name.clone(), value))
            })
            .collect()
    }
}

impl LuceneFeature for LuceneExcerpts<'_, '_> {
    fn wants(&self, filter: &Filter) -> bool {
        !filter.property_restrictions_of(REP_EXCERPT).is_empty()
    }

    fn decorate(
        &self,
        hit: &LuceneHit,
        query: &Query,
        _plan: &IndexPlan,
        leaves: &[&dyn LeafReaderView],
        row: &mut IndexRow,
        _cx: &QueryContext<'_>,
    ) -> Result<(), QueryError> {
        let base = leaves.get(hit.leaf).map_or(0, |leaf| leaf.doc_base());
        for (column, value) in self.excerpts(query, base + hit.doc)? {
            // `PropertyValues.newString(excerpt)`: a highlight that splits
            // a surrogate pair keeps its unpaired halves.
            row.columns.push((
                column,
                Some(PropertyValue::single(
                    PropertyType::String,
                    Value::String(JavaText::from_units(&value)),
                )),
            ));
        }
        Ok(())
    }
}

/// `columnName.substring(begin, columnName.length() - 1)` over UTF-16
/// units.
///
/// # Errors
///
/// Java's `StringIndexOutOfBoundsException`, worded as the image's JVM
/// words a `substring` range (`rep:excerptX` and the like).
fn substring(column: &str, begin: usize) -> Result<String, QueryError> {
    let units: Vec<u16> = column.encode_utf16().collect();
    match units.len().checked_sub(1) {
        Some(end) if begin <= end => Ok(String::from_utf16_lossy(&units[begin..end])),
        _ => Err(QueryError::new(
            STRING_INDEX_OUT_OF_BOUNDS,
            format!(
                "Range [{begin}, {}) out of bounds for length {}",
                i64::try_from(units.len()).unwrap_or(i64::MAX) - 1,
                units.len()
            ),
        )),
    }
}

/// `FieldInfos.hasProx() && hasOffsets()` of the merged field infos: some
/// field, its index options merged over the leaves as
/// `FieldInfo.update` downgrades them, is indexed with positions, and some
/// with offsets.
fn merged_prox_and_offsets(reader: &IndexReaderView<'_>) -> bool {
    // Per name, in first-seen order: whether indexed, and the options.
    let mut merged: Vec<(&str, Option<IndexOptions>)> = Vec::new();
    for segment in reader.composite().leaves() {
        for field in segment.field_infos().iter() {
            let info = &field.info;
            let options = info.indexed.then_some(info.options);
            match merged.iter_mut().find(|(name, _)| *name == info.name) {
                None => merged.push((&info.name, options)),
                Some((_, current)) => {
                    if let Some(options) = options {
                        *current = Some(current.map_or(options, |current| current.min(options)));
                    }
                }
            }
        }
    }
    let at_least = |wanted: IndexOptions| {
        merged
            .iter()
            .any(|(_, options)| options.is_some_and(|options| options >= wanted))
    };
    at_least(IndexOptions::DocumentsAndFrequenciesAndPositions)
        && at_least(IndexOptions::DocumentsAndFrequenciesAndPositionsAndOffsets)
}

/// `Arrays.toString(String[])`: `[a, b]`, `null` for a null element.
fn arrays_to_string(snippets: &[Option<Vec<u16>>]) -> Vec<u16> {
    let mut text: Vec<u16> = vec![u16::from(b'[')];
    for (at, snippet) in snippets.iter().enumerate() {
        if at > 0 {
            text.extend(", ".encode_utf16());
        }
        match snippet {
            Some(snippet) => text.extend_from_slice(snippet),
            None => text.extend("null".encode_utf16()),
        }
    }
    text.push(u16::from(b']'));
    text
}

/// `String.contains` over UTF-16 units.
fn contains(text: &[u16], needle: &str) -> bool {
    let needle: Vec<u16> = needle.encode_utf16().collect();
    text.windows(needle.len()).any(|window| window == needle)
}

/// `field.stringValue()` of a stored `:fulltext` or `full:` field, which
/// Oak always stores as a string.
///
/// # Errors
///
/// Any other stored value, which Oak's writer never produces there.
fn string_value(value: &StoredValue) -> Result<String, QueryError> {
    match value {
        StoredValue::Text(text) => Ok(text.clone()),
        _ => Err(search_exception(&SearchError::Corrupt(
            "a full-text field stored as a non-string value, which Oak never writes".to_owned(),
        ))),
    }
}

/// The postings step's `catch (Exception e)`: every exception is logged
/// and the step contributes nothing; froe's refusals escape.
///
/// # Errors
///
/// A refusal carried by a read error.
fn postings_failure(error: PostingsHighlightError) -> Result<(), QueryError> {
    match error {
        PostingsHighlightError::Search(error) => {
            let exception = search_exception(&error);
            if exception.refusal.is_some() {
                return Err(exception);
            }
            Ok(())
        }
        PostingsHighlightError::IllegalArgument(_)
        | PostingsHighlightError::UnsupportedOperation => Ok(()),
    }
}

/// What the fallback step lets out of `getExcerpt`: the rewrite's
/// `TooManyClauses` and the other search failures, the analyzer's
/// exception (a `java.lang.Error` as itself), a runtime exception of the
/// span extractor, and froe's refusals.
fn fallback_failure(error: HighlightError) -> QueryError {
    match error {
        HighlightError::Search(error) => search_exception(&error),
        HighlightError::Analysis(AnalysisError::Java(exception)) => java_error(&exception),
        HighlightError::Analysis(
            AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason),
        ) => QueryError::refused(unsupported_rule(&reason), reason),
        HighlightError::Runtime { class, message } => QueryError::new(class, message),
        HighlightError::InvalidTokenOffsets(message) => QueryError::new(
            "org.apache.lucene.search.highlight.InvalidTokenOffsetsException",
            message,
        ),
    }
}
