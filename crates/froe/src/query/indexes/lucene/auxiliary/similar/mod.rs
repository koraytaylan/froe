//! Lucene similarity: the `rep:similar` and `mlt?` more-like-this
//! queries the index builds, through `LuceneFeature::query`, and the
//! feature-vector rerank of their first batch.
//!
//! QI §6.6, QI §6.6.1, QI §6.6.2 and QI §8.5 #13–#14 specify it; task 1363
//! `find-similar-nodes` of plan 0013 fills it. The Java is oak-lucene
//! 1.90.0's `LucenePropertyIndex` (`getLuceneRequest`'s `mlt?` branch and
//! `loadDocs`' rerank step), `util/MoreLikeThisHelper`,
//! `search/MoreLikeThisHelperUtil`, `util/fv/SimSearchUtils` and the
//! `lucene-queries` 4.7.2 `MoreLikeThis` it calls, all read from the pinned
//! image's sources.
//!
//! # The request
//!
//! `getLuceneRequest` reads the definition's function restriction (as the
//! suggest branch does), and a value starting with `mlt?` has every `mlt?`
//! removed (`String.replace`). Without a reader — the plan text — the
//! branch builds nothing. Otherwise, when some defined rule has similarity
//! properties (`useInSimilarity`, in tree order), `SimSearchUtils
//! .getSimilarityQuery` builds the query (the `vectors` child); else
//! `MoreLikeThisHelper.getMoreLikeThis` does (this module). A `null` query
//! adds nothing. Either helper wraps every exception into a
//! `RuntimeException` with its own message and no cause, which
//! `getLuceneRequest` lets through to `loadDocs`, which catches it: no rows.
//!
//! # `MoreLikeThisHelper.getMoreLikeThis`
//!
//! The parameters are `MoreLikeThisHelperUtil.getParamMapFromMltQuery`'s
//! `HashMap`: `split("&")`, each part `split("=")` into exactly two, the
//! last value of a key winning; no part at all is an error too. They are
//! applied **in the map's iteration order**, which decides between
//! `mlt.maxdf` and `mlt.maxdfp` (both set `maxDocFreq`, the latter from
//! `numDocs` at that moment). `mlt.fl` is `split(",")`; with `stream.body`
//! absent there is no query, and with `mlt.fl` absent or empty `fields[0]`
//! throws.
//!
//! When the first field is `:path`, the document is the top hit of
//! `TermQuery(:path, text)` — every `:path` hit scores the same, so the
//! first live one in document order. Found, the fields are the names of
//! its stored fields but `:path`, one per stored value, and
//! `like(docNum)` analyzes, for each name (repeats repeat the work), every
//! stored value of that name with a string value (`Field.stringValue`:
//! text, or a stored number's `toString`). Not found, or with another
//! first field, `like(new StringReader(text), fields[0])` analyzes the text
//! itself. Oak documents carry no term vectors.
//!
//! `addTermFrequencies` counts each token of a value up to
//! `maxNumTokensParsed` (the counter is checked after the increment), drops
//! words shorter than `minWordLen` or longer than `maxWordLen` (UTF-16
//! units, when positive), and keeps the counts in a `HashMap<String, Int>`
//! (a new word counts 1). `createQueue` walks that map in its iteration
//! order: a word below `minTermFreq` is skipped; its `docFreq` is the
//! highest `IndexReader.docFreq` over the field names (deleted documents
//! counted), its field the first reaching it; a `docFreq` below a positive
//! `minDocFreq`, above `maxDocFreq` or zero is skipped; the score is
//! `tf * DefaultSimilarity.idf(docFreq, numDocs)` in `float`, and the word
//! goes into `FreqQ`, a Lucene `PriorityQueue` sized to the map whose
//! `lessThan` is `a.score > b.score`. `createQuery` pops it — best first,
//! ties as the heap yields them — into `SHOULD` `TermQuery`s of a new
//! `BooleanQuery` (coord on), boosted `boostFactor * score / best` with
//! `mlt.boost`, stopping at `maxQueryTerms` (when positive) or at
//! `BooleanQuery.TooManyClauses`.

#![allow(
    dead_code,
    reason = "the Lucene request (1355) and cursor (1357) construct the feature per definition and call it"
)]

#[cfg(test)]
mod tests;
mod vectors;

use super::spellcheck::java_error;
use super::suggest::{java_split_units, replace_all_units};
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::analysis::custom::{AnalysisError, StreamStage, unsupported_rule};
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings, DEFAULT_MAXIMUM_FIELD_LENGTH};
use crate::index::lucene::documents::rules::{IndexingRules, PropertyDefinition};
use crate::index::lucene::search::api::{
    LeafReaderView, NO_MORE_DOCS, Occur, PostingsFlags, Query, SearchError, Term,
};
use crate::index::lucene::search::reader::segment::index_error;
use crate::index::lucene::search::scoring::similarity::idf;
use crate::index::lucene::writer::StoredValue;
use crate::java_hash::JavaHashMap;
use crate::java_number::{double_to_string, float_to_string, parse_float, parse_int_str};
use crate::query::QueryError;
use crate::query::indexes::lucene::{LuceneFeature, LuceneHit};
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{IndexPlan, QueryContext};
use crate::query::model::values::JavaText;

/// The prefix of a more-like-this native query (`getLuceneRequest`).
const MLT_PREFIX: &str = "mlt?";

/// `FieldNames.PATH`.
const PATH_FIELD: &str = ":path";

/// `MoreLikeThisHelperUtil.MLT_STREAM_BODY`.
const STREAM_BODY: &str = "stream.body";

/// The class of the wrapper exceptions both helpers throw.
const RUNTIME_EXCEPTION: &str = "java.lang.RuntimeException";

/// What a helper threw before its wrapper caught it.
#[derive(Debug)]
enum Thrown {
    /// A Java exception of the helper's own code (a malformed parameter,
    /// a number that does not parse, an index out of bounds), with its
    /// class and message.
    Java(&'static str, String),
    /// Reading the index failed, or Lucene threw (`TooManyClauses`).
    Search(SearchError),
    /// The definition's analyzer threw while `MoreLikeThis` consumed it,
    /// or froe cannot decide what it does.
    Analysis(AnalysisError),
}

impl From<SearchError> for Thrown {
    fn from(error: SearchError) -> Self {
        Self::Search(error)
    }
}

impl Thrown {
    /// `java.lang.ArrayIndexOutOfBoundsException` for `index` of an array
    /// of `length`.
    fn out_of_bounds(index: usize, length: usize) -> Self {
        Self::Java(
            "java.lang.ArrayIndexOutOfBoundsException",
            format!("Index {index} out of bounds for length {length}"),
        )
    }

    /// The exception the cursor sees: a refusal stays one; a
    /// `java.lang.Error` of the analyzer passes the helper's `catch
    /// (Exception e)` unchanged (and `loadDocs`' after it); anything else
    /// is the helper's wrapper `RuntimeException(message)`, without its
    /// cause, which `loadDocs` catches.
    fn into_query_error(self, message: impl Into<JavaText>) -> QueryError {
        let message = message.into();
        match &self {
            Self::Search(error) => {
                refusal(error).unwrap_or_else(|| QueryError::new(RUNTIME_EXCEPTION, message))
            }
            Self::Java(..) => QueryError::new(RUNTIME_EXCEPTION, message),
            Self::Analysis(AnalysisError::Java(exception)) => {
                if exception.is_checked_or_runtime() {
                    QueryError::new(RUNTIME_EXCEPTION, message)
                } else {
                    java_error(exception)
                }
            }
            Self::Analysis(
                AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason),
            ) => QueryError::refused(unsupported_rule(reason), reason.clone()),
        }
    }
}

/// A refusal carried by a search error, if it is one: an external chunk
/// froe cannot read (`R-query-external-blob`) or one of froe's own bounds.
fn refusal(error: &SearchError) -> Option<QueryError> {
    if let SearchError::Refused { rule, message } = error {
        return Some(QueryError::refused(rule, message.clone()));
    }
    match index_error(error) {
        Some(IndexError::Refused { rule, reason, .. }) => {
            Some(QueryError::refused(rule, reason.clone()))
        }
        _ => None,
    }
}

/// The similarity feature of one Lucene definition: its function name,
/// its analyzer and its similarity properties.
pub(crate) struct Similar {
    /// `getFunctionName()` (`"native*" + functionName`), `None` when
    /// `hasFunctionDefined()` is false.
    function_name: Option<String>,
    /// `definition.getAnalyzer()`, which `MoreLikeThis` analyzes with.
    analyzer: Analyzer,
    /// Every defined rule's `getSimilarityProperties()`, rule after rule.
    similarity_properties: Vec<PropertyDefinition>,
}

impl Similar {
    /// The feature of `definition`, whose rules are `rules` and whose
    /// `getFunctionName()` is `function_name` (`None` when the definition
    /// has no function; the planner settles it, QI §6.1).
    ///
    /// # Errors
    ///
    /// The definition's `analyzers/default` cannot be built, which Oak's
    /// `LuceneIndexDefinition` refuses before any query.
    pub(crate) fn new(
        definition: &IndexDefinition,
        rules: &IndexingRules,
        function_name: Option<String>,
    ) -> Result<Self, QueryError> {
        Ok(Self {
            function_name,
            analyzer: definition_analyzer(rules, &definition.path)?,
            similarity_properties: rules
                .rules
                .iter()
                .flat_map(|rule| rule.similarity_properties.iter().cloned())
                .collect(),
        })
    }

    /// The function restriction's value when it asks for similar nodes.
    ///
    /// The request is a Java string: its `stream.body` is analysed
    /// exactly, an unpaired surrogate reaching the analyzer as Oak's does.
    fn request(&self, filter: &Filter) -> Option<JavaText> {
        let name = self.function_name.as_ref()?;
        let value = filter.native_value(name)?;
        value.lossy().starts_with(MLT_PREFIX).then_some(value)
    }

    /// `loadDocs`' rerank step (QI §6.6.2) for a batch of `hits`, best
    /// first: `None` when Oak skips it — the native string does not start
    /// with `mlt?`, the batch has one hit or none, or no similarity
    /// property has `similarityRerank`. Otherwise the reranked hits, at
    /// most 15, each with its new score; Oak emits them and ends the
    /// cursor (`earlyStop`), so the cursor (1357) calls this for every
    /// batch it loads and stops after the first that answers `Some`.
    ///
    /// # Errors
    ///
    /// What `bruteForceFVRerank` throws (a hit's vector shorter than the
    /// first hit's), which `loadDocs` catches, or a refusal.
    pub(crate) fn rerank(
        &self,
        plan: &IndexPlan,
        hits: &[LuceneHit],
        leaves: &[&dyn LeafReaderView],
    ) -> Result<Option<Vec<LuceneHit>>, QueryError> {
        if hits.len() <= 1 || self.request(&plan.filter).is_none() {
            return Ok(None);
        }
        let properties: Vec<&PropertyDefinition> = self
            .similarity_properties
            .iter()
            .filter(|definition| definition.similarity_rerank)
            .collect();
        if properties.is_empty() {
            return Ok(None);
        }
        vectors::rerank(&properties, hits, leaves).map(Some)
    }
}

impl LuceneFeature for Similar {
    fn wants(&self, filter: &Filter) -> bool {
        self.request(filter).is_some()
    }

    fn query(
        &self,
        plan: &IndexPlan,
        leaves: Option<&[&dyn LeafReaderView]>,
        cx: &QueryContext<'_>,
    ) -> Result<Option<Query>, QueryError> {
        let Some(request) = self.request(&plan.filter) else {
            return Ok(None);
        };
        // `if (reader != null)`: the plan text builds nothing.
        let Some(leaves) = leaves else {
            return Ok(None);
        };
        let parameters = JavaText::from_units(&replace_all_units(&request.units(), MLT_PREFIX));
        let limit = cx.settings.boolean_clause_limit;
        if self.similarity_properties.is_empty() {
            more_like_this_query(leaves, &self.analyzer, &parameters, limit)
        } else {
            // Feature vectors and field names: no unpaired surrogate
            // changes what they read.
            let parameters = parameters.into_lossy();
            vectors::similarity_query(&self.similarity_properties, leaves, &parameters, limit)
                .map_err(|thrown| {
                    thrown
                        .into_query_error(format!("could not handle similarity query {parameters}"))
                })
        }
    }
}

/// `definition.getAnalyzer()` as the index node holds it: the default (or
/// custom) chain, `:ancestors` routed when path restrictions are
/// evaluated, under the `maxFieldLength` cap. `suggestAnalyzed` is set so
/// that `:suggest` keeps the definition's chain too — the routing to the
/// suggest helper's analyzer is the writer's, not the definition's.
/// `:spellcheck`'s writer routing cannot be turned off, but Oak never
/// stores that field, so `MoreLikeThis` never analyzes it.
pub(crate) fn definition_analyzer(
    rules: &IndexingRules,
    path: &str,
) -> Result<Analyzer, QueryError> {
    let analyzer = Analyzer::new(AnalyzerSettings {
        maximum_field_length: rules.maximum_field_length.map_or_else(
            || Some(DEFAULT_MAXIMUM_FIELD_LENGTH),
            |length| usize::try_from(length).ok(),
        ),
        index_original_term: rules.index_original_term,
        evaluate_path_restrictions: rules.evaluate_path_restrictions,
        suggest_analyzed: true,
    });
    match &rules.analyzers {
        Some(node) => {
            match crate::index::lucene::documents::custom_analyzers::build_default(node, path)
                .map_err(|error| QueryError::new(RUNTIME_EXCEPTION, error.to_string()))?
            {
                Some(custom) => Ok(analyzer.with_custom_default(custom)),
                None => Ok(analyzer),
            }
        }
        None => Ok(analyzer),
    }
}

/// `String.split` with a one-character delimiter: no match gives the
/// whole string, and trailing empty strings are dropped.
fn java_split(text: &str, delimiter: char) -> Vec<&str> {
    if !text.contains(delimiter) {
        return vec![text];
    }
    let mut parts: Vec<&str> = text.split(delimiter).collect();
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
}

/// `IndexSearcher.search(new TermQuery(new Term(":path", text)), 1)`: the
/// leaf and leaf-local id of the first live document holding the path —
/// every `:path` hit scores the same (one `DOCS_ONLY` term, no norms), so
/// the lowest document wins.
fn source_document(
    leaves: &[&dyn LeafReaderView],
    path: &str,
) -> Result<Option<(usize, i32)>, SearchError> {
    for (ord, leaf) in leaves.iter().enumerate() {
        let Some(mut terms) = leaf.terms(PATH_FIELD)? else {
            continue;
        };
        if !terms.seek_exact(path.as_bytes())? {
            continue;
        }
        let doc = terms.postings(PostingsFlags::Documents)?.next_doc()?;
        if doc != NO_MORE_DOCS {
            return Ok(Some((ord, doc)));
        }
    }
    Ok(None)
}

/// `reader.document(doc)`: every stored field, in stored order, by name.
fn stored_fields(
    leaf: &dyn LeafReaderView,
    doc: i32,
) -> Result<Vec<(String, StoredValue)>, SearchError> {
    leaf.document(doc)?
        .fields
        .into_iter()
        .map(|(number, value)| {
            let field = leaf.field_by_number(number).ok_or_else(|| {
                SearchError::Corrupt(format!("a stored field numbered {number} has no field"))
            })?;
            Ok((field.name.clone(), value))
        })
        .collect()
}

/// `Field.stringValue()`: a string, or a stored number's `toString`; a
/// binary value has none.
fn string_value(value: &StoredValue) -> Option<String> {
    match value {
        StoredValue::Text(text) => Some(text.clone()),
        StoredValue::Binary(_) => None,
        StoredValue::Integer(number) => Some(number.to_string()),
        StoredValue::Long(number) => Some(number.to_string()),
        StoredValue::Float(number) => Some(float_to_string(*number)),
        StoredValue::Double(number) => Some(double_to_string(*number)),
    }
}

/// `Document.getValues(name)`: the string values of the fields named
/// `name`, in stored order.
fn string_values(fields: &[(String, StoredValue)], name: &str) -> Vec<String> {
    fields
        .iter()
        .filter(|(field, _)| field == name)
        .filter_map(|(_, value)| string_value(value))
        .collect()
}

/// `BooleanQuery.add`: `TooManyClauses` once `limit` clauses are there.
fn add_clause(
    clauses: &mut Vec<(Query, Occur)>,
    query: Query,
    limit: usize,
) -> Result<(), SearchError> {
    if clauses.len() >= limit {
        return Err(SearchError::TooManyClauses);
    }
    clauses.push((query, Occur::Should));
    Ok(())
}

/// A `BooleanQuery` of `clauses`, boost 1, no minimum.
fn boolean(clauses: Vec<(Query, Occur)>, disable_coord: bool) -> Query {
    Query::Boolean {
        clauses,
        disable_coord,
        minimum_should_match: 0,
        boost: 1.0,
    }
}

/// `MoreLikeThisHelper.getMoreLikeThis(reader, analyzer, parameters)` as
/// its caller sees it: the query, or its wrapper `RuntimeException`
/// (`could not handle MLT query <parameters>`, no cause), or a refusal.
/// compatVersion 1's `LuceneIndex` calls it for every `mlt?` request.
///
/// # Errors
///
/// The wrapper exception, or a refusal.
pub(crate) fn more_like_this_query(
    leaves: &[&dyn LeafReaderView],
    analyzer: &Analyzer,
    parameters: &JavaText,
    limit: usize,
) -> Result<Option<Query>, QueryError> {
    more_like_this(leaves, analyzer, parameters, limit).map_err(|thrown| {
        let mut message = JavaText::from("could not handle MLT query ");
        message.push_text(parameters);
        thrown.into_query_error(message)
    })
}

/// `MoreLikeThisHelper.getMoreLikeThis(reader, analyzer, parameters)`.
///
/// The parameters are a Java string. The `stream.body` text is analysed
/// exactly; the other values are numbers, flags and field names, read
/// as Rust text (an unpaired surrogate as U+FFFD).
fn more_like_this(
    leaves: &[&dyn LeafReaderView],
    analyzer: &Analyzer,
    parameters: &JavaText,
    limit: usize,
) -> Result<Option<Query>, Thrown> {
    let mut mlt = MoreLikeThis::new(leaves, analyzer, limit);
    let mut text: Option<JavaText> = None;
    let mut fields: Vec<String> = Vec::new();
    for (key, value) in parameter_map(parameters)?.iter() {
        let java_value = value;
        let value = &java_value.lossy().to_owned();
        let int = |value: &str| {
            parse_int_str(value, 10)
                .map_err(|error| Thrown::Java("java.lang.NumberFormatException", error.to_string()))
        };
        match key {
            STREAM_BODY => text = Some(java_value.clone()),
            "mlt.fl" => {
                fields = java_split(value, ',')
                    .into_iter()
                    .map(str::to_owned)
                    .collect();
            }
            "mlt.mindf" => mlt.min_doc_freq = int(value)?,
            "mlt.mintf" => mlt.min_term_freq = int(value)?,
            "mlt.boost" => mlt.boost = value.eq_ignore_ascii_case("true"),
            "mlt.qf" => {
                mlt.boost_factor = parse_float(value).map_err(|error| {
                    Thrown::Java("java.lang.NumberFormatException", error.to_string())
                })?;
            }
            "mlt.maxdf" => mlt.max_doc_freq = int(value)?,
            // `setMaxDocFreqPct`: `maxPercentage * ir.numDocs() / 100`.
            "mlt.maxdfp" => mlt.max_doc_freq = int(value)?.wrapping_mul(mlt.num_docs) / 100,
            "mlt.maxntp" => mlt.max_num_tokens_parsed = int(value)?,
            "mlt.maxqt" => mlt.max_query_terms = int(value)?,
            "mlt.maxwl" => mlt.max_word_len = int(value)?,
            "mlt.minwl" => mlt.min_word_len = int(value)?,
            _ => {}
        }
    }
    let Some(text) = text else {
        return Ok(None);
    };
    let Some(first) = fields.first().cloned() else {
        return Err(Thrown::out_of_bounds(0, 0));
    };
    let units = text.units().into_owned();
    // The `:path` term's UTF-8 bytes read an unpaired surrogate as U+FFFD.
    let text = text.lossy();
    if first != PATH_FIELD {
        mlt.field_names = fields;
        return mlt.like_text(&units, &first).map(Some);
    }
    match source_document(leaves, text)? {
        None => {
            mlt.field_names = fields;
            mlt.like_text(&units, &first).map(Some)
        }
        Some((ord, doc)) => {
            let stored = stored_fields(leaves[ord], doc)?;
            mlt.field_names = stored
                .iter()
                .filter(|(name, _)| name != PATH_FIELD)
                .map(|(name, _)| name.clone())
                .collect();
            mlt.like_document(&stored).map(Some)
        }
    }
}

/// `MoreLikeThisHelperUtil.getParamMapFromMltQuery`.
///
/// The values stay Java strings; a key is read as Rust text (no key the
/// helper reads holds an unpaired surrogate).
fn parameter_map(parameters: &JavaText) -> Result<JavaHashMap<JavaText>, Thrown> {
    let mut map = JavaHashMap::new();
    let units = parameters.units();
    for part in java_split_units(&units, u16::from(b'&')) {
        match java_split_units(part, u16::from(b'=')).as_slice() {
            [key, value] => {
                map.insert(String::from_utf16_lossy(key), JavaText::from_units(value));
            }
            _ => {
                return Err(Thrown::Java(
                    RUNTIME_EXCEPTION,
                    format!(
                        "Error while parsing native MLT query: {}",
                        parameters.lossy()
                    ),
                ));
            }
        }
    }
    if map.is_empty() {
        return Err(Thrown::Java(
            RUNTIME_EXCEPTION,
            format!(
                "No params found while parsing the MLT query : {}",
                parameters.lossy()
            ),
        ));
    }
    Ok(map)
}

/// One `FreqQ` entry: the word (Java's string), its top field and score.
#[derive(Clone, Debug)]
struct Interesting {
    word: Vec<u16>,
    field: String,
    score: f32,
}

/// `MoreLikeThis.FreqQ`: Lucene 4.7.2's `util/PriorityQueue`, a binary
/// min-heap by `lessThan(a, b) = a.score > b.score`, so its top is the
/// best score. `heap[0]` is Lucene's `heap[1]`.
struct FreqQueue {
    heap: Vec<Interesting>,
    max_size: usize,
}

impl FreqQueue {
    fn new(max_size: usize) -> Self {
        Self {
            heap: Vec::with_capacity(max_size),
            max_size,
        }
    }

    /// `FreqQ.lessThan`.
    fn less(a: &Interesting, b: &Interesting) -> bool {
        a.score > b.score
    }

    /// `insertWithOverflow`.
    fn insert_with_overflow(&mut self, element: Interesting) {
        if self.heap.len() < self.max_size {
            self.heap.push(element);
            self.up_heap();
        } else if !self.heap.is_empty() && !Self::less(&element, &self.heap[0]) {
            self.heap[0] = element;
            self.down_heap();
        }
    }

    /// `pop`: the top, the last element moved up in its place.
    fn pop(&mut self) -> Option<Interesting> {
        if self.heap.is_empty() {
            return None;
        }
        let top = self.heap.swap_remove(0);
        self.down_heap();
        Some(top)
    }

    /// `upHeap`, over one-based positions.
    fn up_heap(&mut self) {
        let mut i = self.heap.len();
        let mut j = i >> 1;
        while j > 0 && Self::less(&self.heap[i - 1], &self.heap[j - 1]) {
            self.heap.swap(i - 1, j - 1);
            i = j;
            j = i >> 1;
        }
    }

    /// `downHeap`, over one-based positions.
    fn down_heap(&mut self) {
        let size = self.heap.len();
        let mut i = 1;
        let mut j = i << 1;
        let mut k = j + 1;
        if k <= size && Self::less(&self.heap[k - 1], &self.heap[j - 1]) {
            j = k;
        }
        while j <= size && Self::less(&self.heap[j - 1], &self.heap[i - 1]) {
            self.heap.swap(i - 1, j - 1);
            i = j;
            j = i << 1;
            k = j + 1;
            if k <= size && Self::less(&self.heap[k - 1], &self.heap[j - 1]) {
                j = k;
            }
        }
    }
}

/// `org.apache.lucene.queries.mlt.MoreLikeThis` over the searcher's reader
/// (`DefaultSimilarity`, no stop words).
struct MoreLikeThis<'a> {
    leaves: &'a [&'a dyn LeafReaderView],
    analyzer: &'a Analyzer,
    /// `BooleanQuery.getMaxClauseCount()`.
    limit: usize,
    /// `ir.numDocs()`.
    num_docs: i32,
    min_term_freq: i32,
    min_doc_freq: i32,
    max_doc_freq: i32,
    boost: bool,
    boost_factor: f32,
    field_names: Vec<String>,
    max_num_tokens_parsed: i32,
    min_word_len: i32,
    max_word_len: i32,
    max_query_terms: i32,
}

impl<'a> MoreLikeThis<'a> {
    /// `new MoreLikeThis(reader)` with its defaults.
    fn new(leaves: &'a [&'a dyn LeafReaderView], analyzer: &'a Analyzer, limit: usize) -> Self {
        Self {
            leaves,
            analyzer,
            limit,
            num_docs: leaves
                .iter()
                .fold(0i32, |sum, leaf| sum.wrapping_add(leaf.num_docs())),
            min_term_freq: 2,
            min_doc_freq: 5,
            max_doc_freq: i32::MAX,
            boost: false,
            boost_factor: 1.0,
            field_names: vec!["contents".to_owned()],
            max_num_tokens_parsed: 5000,
            min_word_len: 0,
            max_word_len: 0,
            max_query_terms: 25,
        }
    }

    /// `like(new StringReader(text), field)`.
    fn like_text(&self, text: &[u16], field: &str) -> Result<Query, Thrown> {
        let mut words = JavaHashMap::new();
        self.add_term_frequencies(text, &mut words, field)?;
        Ok(self.create_query(self.create_queue(&words)?))
    }

    /// `like(docNum)` over the document's stored fields, without term
    /// vectors (`retrieveTerms(docNum)`).
    fn like_document(&self, stored: &[(String, StoredValue)]) -> Result<Query, Thrown> {
        let mut words = JavaHashMap::new();
        for field in &self.field_names {
            for value in string_values(stored, field) {
                let units: Vec<u16> = value.encode_utf16().collect();
                self.add_term_frequencies(&units, &mut words, field)?;
            }
        }
        Ok(self.create_query(self.create_queue(&words)?))
    }

    /// `addTermFrequencies(Reader, termFreqMap, fieldName)`.
    fn add_term_frequencies(
        &self,
        text: &[u16],
        words: &mut JavaHashMap<i32, Vec<u16>>,
        field: &str,
    ) -> Result<(), Thrown> {
        let stream = self.analyzer.tokens_units(field, text);
        // What the consuming calls throw: `tokenStream`, `reset()`, the
        // `incrementToken()` after the last token and `end()` — which runs
        // after the `break` too; `close()` is
        // `IOUtils.closeWhileHandlingException`, which swallows it.
        let thrown = || match (&stream.failure, stream.failure_stage) {
            (Some(_), StreamStage::Close) | (None, _) => Ok(()),
            (Some(failure), _) => Err(Thrown::Analysis(failure.clone())),
        };
        let mut token_count = 0i32;
        for token in &stream.tokens {
            token_count = token_count.wrapping_add(1);
            if token_count > self.max_num_tokens_parsed {
                // `break`, then `ts.end()`: a failure past this token is
                // never reached, unless `end()` itself throws.
                return if stream.failure_stage == StreamStage::End {
                    thrown()
                } else {
                    Ok(())
                };
            }
            if self.is_noise_word(&token.term_utf16) {
                continue;
            }
            match words.get_mut(token.term_utf16.as_slice()) {
                Some(count) => *count = count.wrapping_add(1),
                None => {
                    words.insert(token.term_utf16.clone(), 1);
                }
            }
        }
        // The loop calls `incrementToken` once more after the last token,
        // which is where a failing analyzer throws, then `end()`.
        thrown()
    }

    /// `isNoiseWord`: by `String.length()`, UTF-16 units.
    fn is_noise_word(&self, word: &[u16]) -> bool {
        let length = i64::try_from(word.len()).unwrap_or(i64::MAX);
        (self.min_word_len > 0 && length < i64::from(self.min_word_len))
            || (self.max_word_len > 0 && length > i64::from(self.max_word_len))
    }

    /// `ir.docFreq(new Term(field, word))`: the leaves' `docFreq` summed,
    /// deleted documents counted.
    fn doc_freq(&self, field: &str, term: &[u8]) -> Result<i32, SearchError> {
        let mut doc_freq = 0i32;
        for leaf in self.leaves {
            let Some(mut terms) = leaf.terms(field)? else {
                continue;
            };
            if terms.seek_exact(term)? {
                doc_freq = doc_freq.wrapping_add(terms.doc_freq());
            }
        }
        Ok(doc_freq)
    }

    /// `createQueue`, in the word map's iteration order.
    fn create_queue(&self, words: &JavaHashMap<i32, Vec<u16>>) -> Result<FreqQueue, Thrown> {
        // `new FreqQ(words.size())`.
        let mut queue = FreqQueue::new(words.values().count());
        for (word, &tf) in words.iter() {
            if self.min_term_freq > 0 && tf < self.min_term_freq {
                continue;
            }
            let Some(first) = self.field_names.first() else {
                return Err(Thrown::out_of_bounds(0, 0));
            };
            // `new Term(field, word)`: `UnicodeUtil.UTF16toUTF8`, a lone
            // surrogate becoming U+FFFD.
            let bytes = String::from_utf16_lossy(word).into_bytes();
            let mut top_field = first;
            let mut doc_freq = 0i32;
            for field in &self.field_names {
                let freq = self.doc_freq(field, &bytes)?;
                if freq > doc_freq {
                    top_field = field;
                    doc_freq = freq;
                }
            }
            if (self.min_doc_freq > 0 && doc_freq < self.min_doc_freq)
                || doc_freq > self.max_doc_freq
                || doc_freq == 0
            {
                continue;
            }
            let idf = idf(i64::from(doc_freq), i64::from(self.num_docs));
            #[expect(
                clippy::cast_precision_loss,
                reason = "Java's int-to-float conversion rounds the same way"
            )]
            let score = tf as f32 * idf;
            queue.insert_with_overflow(Interesting {
                word: word.to_vec(),
                field: top_field.clone(),
                score,
            });
        }
        Ok(queue)
    }

    /// `createQuery`.
    fn create_query(&self, mut queue: FreqQueue) -> Query {
        let mut clauses = Vec::new();
        let mut query_terms = 0i32;
        let mut best_score = 0f32;
        while let Some(entry) = queue.pop() {
            let mut boost = 1.0;
            if self.boost {
                if query_terms == 0 {
                    best_score = entry.score;
                }
                boost = self.boost_factor * entry.score / best_score;
            }
            let term = Query::Term {
                term: Term {
                    field: entry.field.into(),
                    bytes: String::from_utf16_lossy(&entry.word).into_bytes(),
                },
                boost,
            };
            // `catch (BooleanQuery.TooManyClauses ignore) { break; }`
            if add_clause(&mut clauses, term, self.limit).is_err() {
                break;
            }
            query_terms = query_terms.wrapping_add(1);
            if self.max_query_terms > 0 && query_terms >= self.max_query_terms {
                break;
            }
        }
        boolean(clauses, false)
    }
}
