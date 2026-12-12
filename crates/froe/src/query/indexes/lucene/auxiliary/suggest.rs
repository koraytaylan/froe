//! Lucene suggest: the `rep:suggest` suggestions the index answers as
//! virtual rows from `:suggest-data`, through
//! `LuceneFeature::virtual_rows`.
//!
//! QI §6.5 and QI §8.5 #12 specify it; task 1362 `answer-suggest` of plan
//! 0013 fills it. The Java is oak-lucene 1.90.0's `LucenePropertyIndex`
//! (`getLuceneRequest`'s `suggest?` branch and `loadDocs`'s
//! `SuggestQuery` branch), `util/SuggestHelper`, and the inlined
//! `lucene-suggest` 4.7.2 `AnalyzingInfixSuggester`, all read from the
//! pinned image's jars.
//!
//! # The request
//!
//! `getLuceneRequest` reads the definition's function restriction
//! (`filter.getPropertyRestriction("native*" + functionName)`, the best of
//! several by `sortOrder`, the first on a tie), takes `String.valueOf` of
//! its `first` value and, when that starts with `suggest?`, removes every
//! `suggest?` (`String.replace`) and hands the rest to
//! `SuggestHelper.getSuggestQuery`: split on `&`, each part on `=`
//! (`String.split`, trailing empty strings dropped), a part not splitting
//! into exactly two throws, and the last `term` wins. No `term` gives
//! `null`.
//!
//! # The lookup
//!
//! `SuggestHelper.getSuggestions` asks `lookup(text, 10, true, false)` of
//! the `AnalyzingInfixSuggester` the index node opened over
//! `:suggest-data` with the definition's analyzer, when one was opened
//! (`isSuggestEnabled()` and a commit in the directory) and its `count`
//! (`numDocs()` at open) is positive; otherwise the list is empty. A
//! `null` query against a live suggester is a `NullPointerException`.
//!
//! `lookup` analyzes the text with the query analyzer under the field
//! `""`: every token but the last is a `MUST` `TermQuery("text", token)`;
//! the last is `getLastTokenQuery` — `TermQuery("textgrams", token)` when
//! its `String.length()` (UTF-16 units) is below `minPrefixChars = 3`,
//! else `PrefixQuery("text", token)` — when the largest token end offset
//! equals the stream's final offset after `end()` (no trailing separator),
//! and a `TermQuery("text", token)` otherwise. `FirstNDocsCollector(10)`
//! collects the first ten matching documents in index order, leaf by
//! leaf, and keeps each **segment-local** id (it tracks `docBase` but never
//! adds it); `createResults` then reads `text` (BINARY) and `weight`
//! (NUMERIC) through `MultiDocValues` at that id as if it were global.
//! Oak builds the suggester as one segment, where the two agree.
//!
//! # The ACL re-check and the rows
//!
//! For each result in order, `loadDocs` parses `"\"" + escape(key) +
//! "\""` with the classic `QueryParser(LUCENE_47, ":suggest", analyzer)` —
//! the definition's analyzer when `suggestAnalyzed`, else
//! `SuggestHelper`'s newline tokenizer — which, escape and unescape being
//! inverse, is `QueryBuilder.createFieldQuery` over the key, quoted; adds
//! the `:ancestors` clause (`addDescendantClauseIfRequired`); searches the
//! top 100 of `:data`; and emits `FulltextResultRow(key, weight)` for the
//! first hit whose path the filter finds accessible — every hit for the
//! admin session froe answers as. The row is virtual, its path `/`, its
//! `jcr:score` the weight as a `double`, and both `rep:suggest()` and
//! `rep:spellcheck()` read the key (`FulltextIndex.IndexResultRow.getValue`).
//!
//! `loadDocs` catches every exception, but the rows it queued before one
//! stay queued: an error during the re-check of a later suggestion keeps
//! the earlier rows ([`Suggest::virtual_rows`] returns them), while one
//! before the first row is an `Err` the cursor turns into no rows. A
//! refusal ([`QueryError::refusal`]) is always returned as an `Err`.

#![allow(
    dead_code,
    reason = "the Lucene cursor (1357) constructs the feature per definition and calls it"
)]

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use super::spellcheck::java_error;
use crate::content::node::NodeState;
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::SUGGEST_DATA_CHILD_NAME;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException, unsupported_rule};
use crate::index::lucene::analysis::{
    Analyzer, AnalyzerSettings, DEFAULT_MAXIMUM_FIELD_LENGTH, TokenStreamResult, field_names,
};
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::search::api::{
    LeafReaderView, NO_MORE_DOCS, PostingsFlags, SearchError, SeekStatus,
};
use crate::index::lucene::search::reader::segment::index_error;
use crate::index::lucene::search::reader::view::{IndexReaderView, open_index_directory};
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{IndexPlan, IndexRow, QueryContext};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

/// `SuggestImpl.SUGGEST_PREFIX`, the prefix `getLuceneRequest` tests.
const SUGGEST_PREFIX: &str = "suggest?";

/// `SuggestHelper.getSuggestions`' `num`, and `FirstNDocsCollector`'s size.
const SUGGESTIONS: usize = 10;

/// `AnalyzingInfixSuggester`'s `minPrefixChars`, as `SuggestHelper`
/// constructs it.
const MINIMUM_PREFIX_CHARACTERS: usize = 3;

/// `AnalyzingInfixSuggester.TEXT_FIELD_NAME`.
const TEXT_FIELD: &str = "text";

/// The edge n-gram field of the suggester's documents.
const TEXTGRAMS_FIELD: &str = "textgrams";

/// The suggester's weight doc values.
const WEIGHT_FIELD: &str = "weight";

/// `QueryConstants.JCR_SCORE`.
const SCORE_COLUMN: &str = "jcr:score";

/// `QueryConstants.REP_SPELLCHECK`, which `IndexResultRow.getValue`
/// answers with the suggestion too.
const SPELLCHECK_COLUMN: &str = "rep:spellcheck()";

/// `QueryConstants.REP_SUGGEST`.
const SUGGEST_COLUMN: &str = "rep:suggest()";

/// The Java class of the exceptions `loadDocs` catches and logs; only a
/// refusal or the rows queued before them ever reach the caller.
pub(super) const RUNTIME_EXCEPTION: &str = "java.lang.RuntimeException";

/// The image's `NullPointerException` text of `suggestQuery.getText()` in
/// `SuggestHelper.getSuggestions` when `getSuggestQuery` answered `null`
/// (no `term`), probed in `tests/fixtures/query-review-1375-3/out/npe.tsv`
/// (`suggest-null`).
pub(crate) const NULL_QUERY_TEXT: &str = "Cannot invoke \
     \"org.apache.jackrabbit.oak.plugins.index.lucene.util.SuggestHelper$SuggestQuery.getText()\" \
     because \"suggestQuery\" is null";

/// The suggest feature of one Lucene definition: its function name, its
/// analyzer and its `:suggest-data`.
pub(crate) struct Suggest<'definition> {
    definition: &'definition IndexDefinition,
    /// `getFunctionName()` (`"native*" + functionName`), `None` when
    /// `hasFunctionDefined()` is false.
    function_name: Option<String>,
    /// `isSuggestEnabled()`.
    enabled: bool,
    /// `evaluatePathRestrictions()`.
    evaluate_path_restrictions: bool,
    /// `definition.getAnalyzer()`, with `SuggestHelper`'s analyzer for
    /// `:suggest` unless `suggestAnalyzed`.
    analyzer: Analyzer,
}

impl<'definition> Suggest<'definition> {
    /// The feature of `definition`, whose rules are `rules` and whose
    /// `getFunctionName()` is `function_name` (`None` when the definition
    /// has no function; the planner settles it, QI §6.1).
    ///
    /// # Errors
    ///
    /// The definition's `analyzers/default` cannot be built, which Oak's
    /// `LuceneIndexDefinition` refuses before any query.
    pub(crate) fn new(
        definition: &'definition IndexDefinition,
        rules: &IndexingRules,
        function_name: Option<String>,
    ) -> Result<Self, QueryError> {
        Ok(Self {
            definition,
            function_name,
            enabled: suggest_enabled(rules),
            evaluate_path_restrictions: rules.evaluate_path_restrictions,
            analyzer: definition_analyzer(rules, &definition.path)?,
        })
    }

    /// The function restriction's value when it asks for suggestions.
    ///
    /// The request is a Java string, analysed exactly: an unpaired
    /// surrogate reaches the analyzer as Oak's does.
    fn suggest_request(&self, filter: &Filter) -> Option<JavaText> {
        let name = self.function_name.as_ref()?;
        let value = native_value(filter, name)?;
        value.lossy().starts_with(SUGGEST_PREFIX).then_some(value)
    }

    /// The `:ancestors` path `addDescendantClauseIfRequired` adds, if any.
    fn descendant_path(&self, plan: &IndexPlan) -> Result<Option<String>, QueryError> {
        if plan.filter.path_restriction != PathRestriction::AllChildren {
            return Ok(None);
        }
        let path = path_restriction(plan)?;
        // `PathUtils.denotesRoot`; without path restrictions Oak only warns.
        if path == "/" || !self.evaluate_path_restrictions {
            return Ok(None);
        }
        // `TermFactory.newAncestorTerm` → `preparePath`.
        Ok(Some(if path.starts_with('/') {
            path
        } else {
            format!("/{path}")
        }))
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
}

impl LuceneFeature for Suggest<'_> {
    fn wants(&self, filter: &Filter) -> bool {
        self.suggest_request(filter).is_some()
    }

    fn virtual_rows(
        &self,
        plan: &IndexPlan,
        leaves: &[&dyn LeafReaderView],
        cx: &QueryContext<'_>,
    ) -> Result<Option<Vec<IndexRow>>, QueryError> {
        let Some(request) = self.suggest_request(&plan.filter) else {
            return Ok(None);
        };
        // The index node opens the suggester with the reader, before any
        // query (`DefaultIndexReader`); only a suggest-enabled definition
        // has one.
        let node = self.definition_node(cx)?;
        let directory = if self.enabled {
            open_index_directory(
                cx.provider,
                &node,
                self.definition,
                SUGGEST_DATA_CHILD_NAME,
                cx.data_store,
            )
            .map_err(|error| search_error(&error))?
        } else {
            None
        };
        let reader = match &directory {
            Some(directory) => {
                IndexReaderView::open(directory).map_err(|error| search_error(&error))?
            }
            None => None,
        };
        let text = suggest_query_units(&replace_all_units(&request.units(), SUGGEST_PREFIX))?;
        let results = match (&reader, text) {
            (Some(reader), Some(text)) if reader.num_docs() > 0 => {
                lookup(reader, &self.analyzer, &text)?
            }
            (Some(reader), None) if reader.num_docs() > 0 => {
                return Err(QueryError::new(
                    RUNTIME_EXCEPTION,
                    "could not handle Suggest query null",
                )
                .caused_by(QueryError::new(
                    "java.lang.NullPointerException",
                    NULL_QUERY_TEXT,
                )));
            }
            _ => Vec::new(),
        };
        let descendant = self.descendant_path(plan)?;
        let mut rows = Vec::new();
        for result in results {
            match accessible(leaves, &self.analyzer, &result.key, descendant.as_deref()) {
                Ok(true) => rows.push(suggestion_row(&result)),
                Ok(false) => {}
                Err(error) => {
                    // `loadDocs` keeps what it queued before an exception;
                    // a `java.lang.Error` escapes it, rows and all.
                    if error.refusal.is_some()
                        || rows.is_empty()
                        || error.java_class.ends_with("Error")
                    {
                        return Err(error);
                    }
                    return Ok(Some(rows));
                }
            }
        }
        Ok(Some(rows))
    }
}

/// `isSuggestEnabled()`: a property definition of some rule, named or
/// patterned, with `useInSuggest`.
pub(crate) fn suggest_enabled(rules: &IndexingRules) -> bool {
    rules.rules.iter().any(|rule| {
        rule.properties
            .values()
            .any(|definition| definition.use_in_suggest)
            || rule
                .patterns
                .iter()
                .any(|(_, definition)| definition.use_in_suggest)
    })
}

/// `definition.getAnalyzer()` as the index node holds it, with the
/// writer's `:suggest` routing that `SuggestHelper.getAnalyzer()` and
/// `suggestAnalyzed` choose between (`analysis::Analyzer::chain_of`).
fn definition_analyzer(rules: &IndexingRules, path: &str) -> Result<Analyzer, QueryError> {
    let analyzer = Analyzer::new(AnalyzerSettings {
        maximum_field_length: rules.maximum_field_length.map_or_else(
            || Some(DEFAULT_MAXIMUM_FIELD_LENGTH),
            |length| usize::try_from(length).ok(),
        ),
        index_original_term: rules.index_original_term,
        evaluate_path_restrictions: rules.evaluate_path_restrictions,
        suggest_analyzed: rules.suggest_analyzed,
    });
    match &rules.analyzers {
        Some(node) => {
            match crate::index::lucene::documents::custom_analyzers::build_default(node, path)
                .map_err(|error| runtime(error.to_string()))?
            {
                Some(custom) => Ok(analyzer.with_custom_default(custom)),
                None => Ok(analyzer),
            }
        }
        None => Ok(analyzer),
    }
}

/// `String.valueOf(pr.first.getValue(pr.first.getType()))` of the function
/// restriction `filter.getPropertyRestriction(functionName)`
/// ([`Filter::native_value`]).
pub(super) fn native_value(filter: &Filter, function_name: &str) -> Option<JavaText> {
    filter.native_value(function_name)
}

/// `String.split` with a one-character delimiter: no match gives the
/// whole string, and trailing empty strings are dropped.
pub(super) fn java_split(text: &str, delimiter: char) -> Vec<&str> {
    if !text.contains(delimiter) {
        return vec![text];
    }
    let mut parts: Vec<&str> = text.split(delimiter).collect();
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
}

/// `SuggestHelper.getSuggestQuery`: the text of the last `term`, `None`
/// without one, as UTF-16 units.
///
/// # Errors
///
/// A part that does not split into a key and a value.
pub(crate) fn suggest_query(query: &str) -> Result<Option<Vec<u16>>, QueryError> {
    suggest_query_units(&query.encode_utf16().collect::<Vec<_>>())
}

/// [`suggest_query`] of the query as Java's UTF-16 units.
///
/// # Errors
///
/// As [`suggest_query`].
pub(crate) fn suggest_query_units(query: &[u16]) -> Result<Option<Vec<u16>>, QueryError> {
    let mut text = None;
    for part in java_split_units(query, u16::from(b'&')) {
        match java_split_units(part, u16::from(b'=')).as_slice() {
            [key, value] => {
                if *key == TERM {
                    text = Some(value.to_vec());
                }
            }
            _ => {
                return Err(QueryError::new(
                    RUNTIME_EXCEPTION,
                    message("could not build SuggestQuery ", query),
                )
                .caused_by(QueryError::new(
                    RUNTIME_EXCEPTION,
                    message("Unparsable native Lucene Suggest query: ", query),
                )));
            }
        }
    }
    Ok(text)
}

/// `term`, the key of the request's text.
const TERM: [u16; 4] = [b't' as u16, b'e' as u16, b'r' as u16, b'm' as u16];

/// `prefix + text`, a Java message.
pub(super) fn message(prefix: &str, text: &[u16]) -> JavaText {
    let mut message = JavaText::from(prefix);
    message.push_text(&JavaText::from_units(text));
    message
}

/// `String.split(String.valueOf(delimiter))` of UTF-16 units, as
/// [`java_split`].
pub(super) fn java_split_units(text: &[u16], delimiter: u16) -> Vec<&[u16]> {
    if !text.contains(&delimiter) {
        return vec![text];
    }
    let mut parts: Vec<&[u16]> = text.split(|&unit| unit == delimiter).collect();
    while parts.last().is_some_and(|part| part.is_empty()) {
        parts.pop();
    }
    parts
}

/// `String.replace(target, "")` of UTF-16 units: every occurrence of the
/// ASCII `target`, left to right, removed.
pub(crate) fn replace_all_units(text: &[u16], target: &str) -> Vec<u16> {
    let target: Vec<u16> = target.encode_utf16().collect();
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with(&target) {
            at += target.len();
        } else {
            out.push(text[at]);
            at += 1;
        }
    }
    out
}

/// One clause of the lookup's conjunction.
enum Clause {
    /// `TermQuery(field, term)`.
    Term(&'static str, Vec<u8>),
    /// `PrefixQuery("text", prefix)`: every term starting with the bytes.
    Prefix(Vec<u8>),
}

/// `Lookup.LookupResult` without its payload: the key as Java's string and
/// the weight.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LookupResult {
    /// `key`, UTF-16 units.
    pub(crate) key: Vec<u16>,
    /// `value`, the `weight` doc value.
    pub(crate) value: i64,
}

/// A failure of the lookup's analyzer as `lookup` throws it: its
/// `catch (IOException ioe)` rethrows `new RuntimeException(ioe)`;
/// anything else, a `java.lang.Error` among them, propagates unchanged;
/// what froe cannot decide is refused.
fn analysis_failure(result: &TokenStreamResult) -> Result<(), QueryError> {
    match &result.failure {
        Some(AnalysisError::Java(exception)) if exception.is_io_exception() => Err(java_error(
            &JavaException::with_units(RUNTIME_EXCEPTION, &exception.link_units())
                .caused_by(exception.clone()),
        )),
        Some(failure) => Err(analysis_error(failure.clone())),
        None => Ok(()),
    }
}

/// An analyzer's exception, or froe's refusal of an analyzer it cannot
/// decide.
fn analysis_error(failure: AnalysisError) -> QueryError {
    match failure {
        AnalysisError::Java(exception) => java_error(&exception),
        AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason) => {
            QueryError::refused(unsupported_rule(&reason), reason)
        }
    }
}

/// `AnalyzingInfixSuggester.lookup(text, 10, true, false)` over the
/// suggester's reader.
///
/// # Errors
///
/// The analyzer throws, the index cannot be read, or a hit's `text` or
/// `weight` doc values are missing (`createResults`' `NullPointerException`).
pub(crate) fn lookup(
    reader: &IndexReaderView<'_>,
    analyzer: &Analyzer,
    text: &[u16],
) -> Result<Vec<LookupResult>, QueryError> {
    let stream = analyzer.tokens_units("", text);
    analysis_failure(&stream)?;
    lookup_tokens(reader, &stream).map_err(|error| search_error(&error))
}

/// [`lookup`]'s search of the analyzed `stream`.
fn lookup_tokens(
    reader: &IndexReaderView<'_>,
    stream: &TokenStreamResult,
) -> Result<Vec<LookupResult>, SearchError> {
    let mut clauses = Vec::new();
    if let Some((last, rest)) = stream.tokens.split_last() {
        for token in rest {
            clauses.push(Clause::Term(TEXT_FIELD, token.term.as_bytes().to_vec()));
        }
        let maximum_end = stream
            .tokens
            .iter()
            .fold(-1, |maximum, token| maximum.max(token.end_offset));
        let bytes = last.term.as_bytes().to_vec();
        clauses.push(if maximum_end == stream.final_offset {
            if last.term_utf16.len() < MINIMUM_PREFIX_CHARACTERS {
                Clause::Term(TEXTGRAMS_FIELD, bytes)
            } else {
                Clause::Prefix(bytes)
            }
        } else {
            Clause::Term(TEXT_FIELD, bytes)
        });
    }
    // `FirstNDocsCollector`: segment-local ids, leaf after leaf.
    let mut hits = Vec::new();
    if !clauses.is_empty() {
        'leaves: for leaf in reader.leaves() {
            for doc in conjunction(&leaf, &clauses)? {
                hits.push(doc);
                if hits.len() == SUGGESTIONS {
                    break 'leaves;
                }
            }
        }
    }
    let mut results = Vec::with_capacity(hits.len());
    for doc in hits {
        let bytes = multi_binary(reader, TEXT_FIELD, doc)?;
        let value = multi_numeric(reader, WEIGHT_FIELD, doc)?;
        results.push(LookupResult {
            key: utf8_to_utf16(&bytes)?,
            value,
        });
    }
    Ok(results)
}

/// The live documents of `leaf` matching every clause, ascending.
fn conjunction(leaf: &dyn LeafReaderView, clauses: &[Clause]) -> Result<Vec<i32>, SearchError> {
    let mut matching: Option<Vec<i32>> = None;
    for clause in clauses {
        let docs = match clause {
            Clause::Term(field, term) => term_documents(leaf, field, term)?,
            Clause::Prefix(prefix) => prefix_documents(leaf, TEXT_FIELD, prefix)?,
        };
        matching = Some(match matching {
            None => docs,
            Some(earlier) => earlier
                .into_iter()
                .filter(|doc| docs.binary_search(doc).is_ok())
                .collect(),
        });
    }
    Ok(matching.unwrap_or_default())
}

/// The live documents holding `term` in `field`, ascending.
fn term_documents(
    leaf: &dyn LeafReaderView,
    field: &str,
    term: &[u8],
) -> Result<Vec<i32>, SearchError> {
    let Some(mut terms) = leaf.terms(field)? else {
        return Ok(Vec::new());
    };
    if !terms.seek_exact(term)? {
        return Ok(Vec::new());
    }
    let mut postings = terms.postings(PostingsFlags::Documents)?;
    let mut docs = Vec::new();
    loop {
        let doc = postings.next_doc()?;
        if doc == NO_MORE_DOCS {
            return Ok(docs);
        }
        docs.push(doc);
    }
}

/// `PrefixQuery`'s documents: every live document holding a term that
/// starts with `prefix`'s bytes (`PrefixTermsEnum`), ascending.
fn prefix_documents(
    leaf: &dyn LeafReaderView,
    field: &str,
    prefix: &[u8],
) -> Result<Vec<i32>, SearchError> {
    let Some(mut terms) = leaf.terms(field)? else {
        return Ok(Vec::new());
    };
    let mut docs = std::collections::BTreeSet::new();
    let mut positioned = terms.seek_ceil(prefix)? != SeekStatus::End;
    while positioned && terms.term().starts_with(prefix) {
        let mut postings = terms.postings(PostingsFlags::Documents)?;
        loop {
            let doc = postings.next_doc()?;
            if doc == NO_MORE_DOCS {
                break;
            }
            docs.insert(doc);
        }
        drop(postings);
        positioned = terms.next()?.is_some();
    }
    Ok(docs.into_iter().collect())
}

/// `MultiDocValues.getBinaryValues(reader, field).get(doc)`: `null` (an
/// NPE in `createResults`) when no leaf has the field, an empty value for
/// a leaf without it.
fn multi_binary(
    reader: &IndexReaderView<'_>,
    field: &str,
    doc: i32,
) -> Result<Vec<u8>, SearchError> {
    let mut any = false;
    for leaf in reader.leaves() {
        any |= leaf.binary_doc_values(field)?.is_some();
    }
    let (ord, local) = located(reader, field, doc, any)?;
    let Some(leaf) = reader.leaf(ord) else {
        return Err(missing(field));
    };
    match leaf.binary_doc_values(field)? {
        Some(values) => values.get(local),
        None => Ok(Vec::new()),
    }
}

/// `MultiDocValues.getNumericValues(reader, field).get(doc)`, as
/// [`multi_binary`]; a leaf without the field reads `0`.
fn multi_numeric(reader: &IndexReaderView<'_>, field: &str, doc: i32) -> Result<i64, SearchError> {
    let mut any = false;
    for leaf in reader.leaves() {
        any |= leaf.numeric_doc_values(field)?.is_some();
    }
    let (ord, local) = located(reader, field, doc, any)?;
    let Some(leaf) = reader.leaf(ord) else {
        return Err(missing(field));
    };
    match leaf.numeric_doc_values(field)? {
        Some(values) => values.get(local),
        None => Ok(0),
    }
}

/// The leaf and leaf-local id of composite id `doc`, once some leaf has
/// `field`.
fn located(
    reader: &IndexReaderView<'_>,
    field: &str,
    doc: i32,
    any: bool,
) -> Result<(usize, i32), SearchError> {
    if !any {
        return Err(missing(field));
    }
    reader
        .composite()
        .leaf_of(doc)
        .ok_or_else(|| SearchError::Corrupt(format!("document {doc} outside the suggester")))
}

/// `createResults`' `NullPointerException` on absent doc values.
fn missing(field: &str) -> SearchError {
    SearchError::Corrupt(format!("the suggester has no {field} doc values"))
}

/// `UnicodeUtil.UTF8toUTF16`, which `BytesRef.utf8ToString` runs: no
/// validation — a byte below `0xC0` is one char, a lead byte takes its
/// continuation bytes' low six bits whatever they are, and a four-byte
/// sequence is a surrogate pair from `0xFFFF` up.
///
/// # Errors
///
/// A sequence cut by the end of the value: Java reads past it into the
/// shared buffer, which froe does not reproduce.
pub(super) fn utf8_to_utf16(bytes: &[u8]) -> Result<Vec<u16>, SearchError> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut at = 0;
    let continuation = |at: usize| -> Result<u32, SearchError> {
        bytes
            .get(at)
            .map(|byte| u32::from(byte & 0x3f))
            .ok_or_else(|| SearchError::Corrupt("a cut UTF-8 sequence".to_owned()))
    };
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

/// The re-check query over `:suggest` that `createFieldQuery` builds from
/// the quoted key, as far as which documents match.
enum KeyQuery {
    /// No token: `parse` answers an empty `BooleanQuery`.
    Nothing,
    /// One token, or several at one position (`BooleanQuery` of `SHOULD`
    /// terms), or a `MultiPhraseQuery` of one position, which rewrites to
    /// that: any of the terms.
    AnyOf(Vec<Vec<u8>>),
    /// A `PhraseQuery` (one term a position) or `MultiPhraseQuery`, slop 0:
    /// each position with its alternatives.
    Phrase(Vec<(i32, Vec<Vec<u8>>)>),
}

/// `QueryBuilder.createFieldQuery(analyzer, SHOULD, ":suggest", key, quoted
/// = true, slop 0)` (`QueryParserBase.getFieldQuery`).
fn key_query(analyzed: &TokenStreamResult) -> KeyQuery {
    let tokens = &analyzed.tokens;
    let term = |index: usize| tokens[index].term.as_bytes().to_vec();
    match tokens.len() {
        0 => return KeyQuery::Nothing,
        1 => return KeyQuery::AnyOf(vec![term(0)]),
        _ => {}
    }
    let mut position_count = 0i32;
    let mut several_at_one_position = false;
    for token in tokens {
        if token.position_increment == 0 {
            several_at_one_position = true;
        } else {
            position_count = position_count.wrapping_add(token.position_increment);
        }
    }
    if several_at_one_position && position_count == 1 {
        return KeyQuery::AnyOf((0..tokens.len()).map(term).collect());
    }
    let mut slots: Vec<(i32, Vec<Vec<u8>>)> = Vec::new();
    let mut position = -1i32;
    let mut current: Vec<Vec<u8>> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let increment = token.position_increment;
        if several_at_one_position && increment > 0 && !current.is_empty() {
            slots.push((position, std::mem::take(&mut current)));
        }
        position = position.wrapping_add(increment);
        if several_at_one_position {
            current.push(term(index));
        } else {
            slots.push((position, vec![term(index)]));
        }
    }
    if several_at_one_position {
        slots.push((position, current));
        // `MultiPhraseQuery.rewrite` of a single position.
        if slots.len() == 1 {
            let (_, terms) = slots.pop().unwrap_or_default();
            return KeyQuery::AnyOf(terms);
        }
    }
    KeyQuery::Phrase(slots)
}

/// The re-check query of the analyzed key, its failure as
/// `createFieldQuery` meets it ([`TokenStreamResult::query_tokens`]): an
/// `IOException` filling the token cache leaves no token, so a `null`
/// field query, and `parse` answers an empty `BooleanQuery`, which matches
/// nothing; one from `tokenStream` or `reset` is rethrown as
/// `RuntimeException("Error analyzing query text", e)`; anything else
/// propagates. Every exception ends `loadDocs`' loop; a `java.lang.Error`
/// escapes it.
fn recheck_key_query(analyzed: &TokenStreamResult) -> Result<KeyQuery, QueryError> {
    match analyzed.query_tokens() {
        Ok([]) => Ok(KeyQuery::Nothing),
        Ok(_) => Ok(key_query(analyzed)),
        Err(failure) => Err(match failure.query_builder_exception() {
            Ok(exception) => java_error(&exception),
            Err(refusal) => analysis_error(refusal),
        }),
    }
}

/// Whether the key's re-check finds a live document of `:data`, reading the
/// first one's stored fields as `searcher.doc` does. Every path is
/// accessible to the admin session.
fn accessible(
    leaves: &[&dyn LeafReaderView],
    analyzer: &Analyzer,
    key: &[u16],
    descendant: Option<&str>,
) -> Result<bool, QueryError> {
    let stream = analyzer.tokens_units(field_names::SUGGEST, key);
    let query = recheck_key_query(&stream)?;
    found(leaves, &query, descendant).map_err(|error| search_error(&error))
}

/// Whether `query` matches a live document of `:data` (under
/// `descendant`), whose stored fields are then read.
fn found(
    leaves: &[&dyn LeafReaderView],
    query: &KeyQuery,
    descendant: Option<&str>,
) -> Result<bool, SearchError> {
    for leaf in leaves {
        let mut docs = match query {
            KeyQuery::Nothing => Vec::new(),
            KeyQuery::AnyOf(terms) => {
                let mut union = std::collections::BTreeSet::new();
                for term in terms {
                    union.extend(term_documents(*leaf, field_names::SUGGEST, term)?);
                }
                union.into_iter().collect()
            }
            KeyQuery::Phrase(slots) => phrase_documents(*leaf, field_names::SUGGEST, slots)?,
        };
        if let Some(path) = descendant
            && !docs.is_empty()
        {
            let ancestors = term_documents(*leaf, field_names::ANCESTORS, path.as_bytes())?;
            docs.retain(|doc| ancestors.binary_search(doc).is_ok());
        }
        if let Some(&first) = docs.first() {
            leaf.document(first)?;
            return Ok(true);
        }
    }
    Ok(false)
}

/// One position's documents and their positions.
type Positions = BTreeMap<i32, Vec<i32>>;

/// The live documents matching an exact phrase (`ExactPhraseScorer`):
/// some start `b >= 0` with a term of every slot at `b` plus the slot's
/// position. Slots are opened in order as `PhraseWeight`/`MultiPhraseWeight`
/// open them: a slot whose one term the leaf lacks ends the leaf, before
/// a later slot's positions are asked for.
fn phrase_documents(
    leaf: &dyn LeafReaderView,
    field: &str,
    slots: &[(i32, Vec<Vec<u8>>)],
) -> Result<Vec<i32>, SearchError> {
    let mut opened: Vec<(i32, Positions)> = Vec::with_capacity(slots.len());
    for (position, terms) in slots {
        let mut merged = Positions::new();
        let mut present = false;
        for term in terms {
            let Some(found) = term_positions(leaf, field, term)? else {
                if terms.len() == 1 {
                    return Ok(Vec::new());
                }
                continue;
            };
            present = true;
            for (doc, positions) in found {
                let entry = merged.entry(doc).or_default();
                entry.extend(positions);
                entry.sort_unstable();
                entry.dedup();
            }
        }
        if !present {
            return Ok(Vec::new());
        }
        opened.push((*position, merged));
    }
    let Some(((first_position, first), rest)) = opened.split_first() else {
        return Ok(Vec::new());
    };
    let mut docs = Vec::new();
    for (doc, positions) in first {
        let matches = positions.iter().any(|&at| {
            let start = i64::from(at) - i64::from(*first_position);
            start >= 0
                && rest.iter().all(|(position, slot)| {
                    let wanted = start + i64::from(*position);
                    slot.get(doc).is_some_and(|positions| {
                        i32::try_from(wanted)
                            .is_ok_and(|wanted| positions.binary_search(&wanted).is_ok())
                    })
                })
        });
        if matches {
            docs.push(*doc);
        }
    }
    Ok(docs)
}

/// The positions of `term` in every live document of `leaf`, `None` when
/// the field or the term is absent.
///
/// # Errors
///
/// [`SearchError::NoPositions`] for a field indexed without positions.
fn term_positions(
    leaf: &dyn LeafReaderView,
    field: &str,
    term: &[u8],
) -> Result<Option<Positions>, SearchError> {
    let Some(mut terms) = leaf.terms(field)? else {
        return Ok(None);
    };
    if !terms.seek_exact(term)? {
        return Ok(None);
    }
    let mut postings = terms.postings(PostingsFlags::Positions)?;
    let mut found = Positions::new();
    loop {
        let doc = postings.next_doc()?;
        if doc == NO_MORE_DOCS {
            return Ok(Some(found));
        }
        let mut positions = Vec::new();
        for _ in 0..postings.freq() {
            positions.push(postings.next_position()?);
        }
        found.insert(doc, positions);
    }
}

/// `FulltextIndex.getPathRestriction(plan)`: the filter's path, relative to
/// a non-empty `pathPrefix` (`PathUtils.relativize`) and made absolute
/// again.
///
/// A path holding an unpaired surrogate is read as U+FFFD, as the path
/// term's UTF-8 bytes read it.
pub(super) fn path_restriction(plan: &IndexPlan) -> Result<String, QueryError> {
    let path = &plan.filter.path.lossy().to_owned();
    let prefix = &plan.path_prefix;
    if prefix.is_empty() {
        return Ok(path.clone());
    }
    if prefix == path {
        return Ok("/".to_owned());
    }
    let parent = if prefix == "/" {
        prefix.clone()
    } else {
        format!("{prefix}/")
    };
    match path.strip_prefix(&parent) {
        Some(relative) => Ok(format!("/{relative}")),
        None => Err(QueryError::new(
            "java.lang.IllegalArgumentException",
            format!("Cannot relativize {path} wrt. {prefix}"),
        )),
    }
}

/// `FulltextResultRow(key, weight)` as the cursor's row reads it.
fn suggestion_row(result: &LookupResult) -> IndexRow {
    let key = JavaText::from_units(&result.key);
    let text = || {
        Some(PropertyValue::single(
            PropertyType::String,
            Value::String(key.clone()),
        ))
    };
    // `(double) weight`, Java's `long`-to-`double` rounding.
    #[expect(
        clippy::cast_precision_loss,
        reason = "Java's long-to-double conversion rounds the same way"
    )]
    let score = result.value as f64;
    let mut row = IndexRow {
        path: "/".to_owned(),
        columns: vec![
            (
                SCORE_COLUMN.to_owned(),
                Some(PropertyValue::single(
                    PropertyType::Double,
                    Value::Double(score),
                )),
            ),
            (SPELLCHECK_COLUMN.to_owned(), text()),
            (SUGGEST_COLUMN.to_owned(), text()),
        ],
        is_virtual: true,
        failing_columns: Vec::new(),
    };
    crate::query::indexes::lucene::cursor::fail_virtual_row_columns(&mut row);
    row
}

/// An exception `loadDocs` catches.
pub(super) fn runtime(message: String) -> QueryError {
    QueryError::new(RUNTIME_EXCEPTION, message)
}

/// A search error as the query error the cursor receives: a refusal stays
/// one (an external chunk froe cannot read, `R-query-external-blob`),
/// anything else is an exception `loadDocs` catches.
fn search_error(error: &SearchError) -> QueryError {
    if let SearchError::Refused { rule, message } = error {
        return QueryError::refused(rule, message.clone());
    }
    if let Some(IndexError::Refused { rule, reason, .. }) = index_error(error) {
        return QueryError::refused(rule, reason.clone());
    }
    runtime(error.to_string())
}
