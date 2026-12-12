//! What compatVersion 1's `loadDocs` adds to its rows: `getExcerpt`, and
//! the spellcheck and suggest branches (QI §3.9).
//!
//! Ported from oak-lucene 1.90.0's `LuceneIndex` (`loadDocs`,
//! `getExcerpt`), `util/SpellcheckHelper` and `util/SuggestHelper`
//! (Apache-2.0), over the code the property index shares with it: the
//! fallback highlighter (Lucene 4.7.2's `Highlighter`), `DirectSpellChecker`
//! and the `AnalyzingInfixSuggester` lookup.
//!
//! **Excerpts.** `LuceneIndex` keeps one `Highlighter(new
//! SimpleHTMLFormatter("<strong>", "</strong>"), new SimpleHTMLEncoder(),
//! null)`, its scorer a `QueryScorer(query)` with
//! `setExpandMultiTermQuery(true)` over the batch's own query. For each
//! hit, every stored field whose name starts with `:fulltext` or `full:`
//! is analyzed with the definition's analyzer under its name and
//! highlighted with `getBestTextFragments(stream, text, true, 2)`; the
//! first field with a fragment gives the excerpt, its fragments joined by
//! `...`; none gives `""`. An `InvalidTokenOffsetsException` skips the
//! field; an `IOException` ends the batch (`loadDocs` catches it); anything
//! else escapes.
//!
//! **Spellcheck and suggest.** Unlike `LucenePropertyIndex`, the re-check
//! searches the phrase of the suggestion, unescaped, on `:suggest` (a
//! spellcheck) or `:fulltext` (a suggestion) with no descendant clause,
//! and nothing but an `IOException` is caught: an analysis failure, a
//! suggestion with no token (the search of a `null` query) or the
//! helpers' wrapped exceptions escape. The words found are one virtual row
//! (`/`, score `1.0`), which `AggregationCursor` drops: through
//! `AggregateIndex`, only the exceptions show.

use crate::index::lucene::analysis::custom::{AnalysisError, StreamStage};
use crate::index::lucene::analysis::{Analyzer, field_names};
use crate::index::lucene::search::api::{LeafReaderView, Query, SearchError};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::multi_term::scoring_rewrite;
use crate::index::lucene::search::scoring::searcher::{IndexSearcher, ScoreDoc};
use crate::index::lucene::search::text::fallback_highlight::{
    Fragment, HighlightError, best_fragments,
};
use crate::index::lucene::writer::StoredValue;
use crate::java_number::{double_to_string, float_to_string};
use crate::query::QueryError;
use crate::query::indexes::lucene::auxiliary::spellcheck::{recheck_phrase, suggest_similar};
use crate::query::indexes::lucene::auxiliary::suggest::lookup;
use crate::query::indexes::property::{ILLEGAL_ARGUMENT_EXCEPTION, NULL_POINTER_EXCEPTION};

use super::NOT_BUILT;
use super::request::analysis_refusal;
use super::rows::{IO_EXCEPTION, failure};

/// `FieldNames.FULLTEXT`, and the prefix of the excerpt's fields.
const FULLTEXT: &str = ":fulltext";

/// `FieldNames.ANALYZED_FIELD_PREFIX`.
const ANALYZED_PREFIX: &str = "full:";

/// `FieldNames.SUGGEST`, the spellcheck re-check's field.
const SUGGEST_FIELD: &str = ":suggest";

/// `getBestTextFragments`' `maxNumFragments`.
const FRAGMENTS: usize = 2;

/// `loadDocs`' `searcher.search(query, 100)`.
const RECHECK_HITS: i32 = 100;

/// `SpellcheckHelper.getSpellcheckQuery`'s count.
const SUGGESTIONS: usize = 10;

/// `java.lang.RuntimeException`.
const RUNTIME_EXCEPTION: &str = "java.lang.RuntimeException";

/// The image's `NullPointerException` text for `searcher.search(null,
/// 100)` (`CompatVectors.java`): `IndexSearcher.rewrite` calls
/// `query.rewrite`.
pub(super) const NULL_QUERY_TEXT: &str = "Cannot invoke \
     \"org.apache.lucene.search.Query.rewrite(org.apache.lucene.index.IndexReader)\" \
     because \"query\" is null";

/// `getExcerpt(analyzer, searcher, doc)` for the batch's `query`.
///
/// # Errors
///
/// The stored document cannot be read (an `IOException`, which `loadDocs`
/// catches), the analyzer or the highlighter throws, or froe refuses.
pub(super) fn excerpt(
    analyzer: &Analyzer,
    searcher: &IndexSearcher<'_, '_>,
    doc: ScoreDoc,
    query: &Query,
) -> Result<String, QueryError> {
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
    for (number, value) in &document.fields {
        let Some(name) = leaf
            .field_by_number(*number)
            .map(|field| field.name.as_str())
        else {
            continue;
        };
        if !name.starts_with(FULLTEXT) && !name.starts_with(ANALYZED_PREFIX) {
            continue;
        }
        let text = string_value(value)?;
        let stream = analyzer.tokens(name, &text);
        // `analyzer.tokenStream` and the highlighter's `reset()` throw
        // before it reads a token.
        if let Some(failure) = &stream.failure
            && matches!(stream.failure_stage, StreamStage::Open | StreamStage::Reset)
        {
            return Err(stream_failure(failure));
        }
        match best_fragments(query, &stream, &text, FRAGMENTS, &mut scoring_rewrite) {
            Ok(fragments) if !fragments.is_empty() => {
                let texts: Vec<String> = fragments.iter().map(Fragment::to_string_lossy).collect();
                return Ok(texts.join("..."));
            }
            Ok(_) | Err(HighlightError::InvalidTokenOffsets(_)) => {}
            Err(HighlightError::Analysis(failure)) => return Err(stream_failure(&failure)),
            Err(HighlightError::Search(error)) => return Err(failure(&error)),
            // The extractor's or `substring`'s runtime exception escapes
            // `getExcerpt` (it catches only `InvalidTokenOffsetsException`)
            // and `loadDocs` (only `IOException`): the query fails with it.
            Err(HighlightError::Runtime { class, message }) => {
                return Err(QueryError::new(class, message));
            }
        }
    }
    Ok(String::new())
}

/// `Field.stringValue()` of a stored field: its text, or a stored
/// number's `toString`.
///
/// # Errors
///
/// A binary value, which has none: `analyzer.tokenStream(name, null)`
/// would throw. Oak stores only text under the names highlighted.
fn string_value(value: &StoredValue) -> Result<String, QueryError> {
    Ok(match value {
        StoredValue::Text(text) => text.clone(),
        StoredValue::Integer(number) => number.to_string(),
        StoredValue::Long(number) => number.to_string(),
        StoredValue::Float(number) => float_to_string(*number),
        StoredValue::Double(number) => double_to_string(*number),
        StoredValue::Binary(_) => {
            return Err(QueryError::refused(
                NOT_BUILT,
                "a binary stored field named as full-text, which Oak never stores",
            ));
        }
    })
}

/// A token stream's failure as `getExcerpt` lets it out: an
/// `IOException` for `loadDocs` to catch, anything else as it is.
fn stream_failure(failure: &AnalysisError) -> QueryError {
    match failure {
        AnalysisError::Java(exception) if exception.is_io_exception() => QueryError::java(
            IO_EXCEPTION,
            exception
                .message_units()
                .map(|units| crate::query::model::values::JavaText::from_units(&units)),
        ),
        failure => analysis_refusal(failure),
    }
}

/// The spellcheck branch of `loadDocs`: `SpellcheckHelper.getSpellcheck`
/// over the searcher's reader (`None`: the empty `MultiReader` of a
/// definition without `:data`), then each suggestion's phrase on
/// `:suggest` searched; the words whose search finds a document.
///
/// # Errors
///
/// The helper's `RuntimeException` (`could not handle Spellcheck query
/// …`), an analysis failure, the `NullPointerException` of a suggestion
/// with no token, an `IOException` (which `loadDocs` catches), or a
/// refusal.
pub(super) fn spellcheck(
    reader: Option<&IndexReaderView<'_>>,
    analyzer: &Analyzer,
    text: &str,
    clause_limit: usize,
) -> Result<Vec<String>, QueryError> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let words = match reader {
        Some(reader) => suggest_similar(reader, &units).map_err(|error| {
            wrapped(
                &error,
                format!(
                    "could not handle Spellcheck query SpellcheckQuery{{term={}:{text}, \
                     count={SUGGESTIONS}}}",
                    field_names::SPELLCHECK
                ),
            )
        })?,
        None => Vec::new(),
    };
    let mut found = Vec::new();
    for word in words {
        if recheck(reader, analyzer, &word.string, SUGGEST_FIELD, clause_limit)? {
            found.push(String::from_utf16_lossy(&word.string));
        }
    }
    Ok(found)
}

/// The suggest branch of `loadDocs`: `SuggestHelper.getSuggestions` of
/// the index node's lookup (`suggester`, opened over `:suggest-data` for
/// a suggest-enabled definition) and the query's text (`None`: Java's
/// `null`), then each key's phrase on `:fulltext` searched in `reader`;
/// `{term=<key>,weight=<weight>}` for each found.
///
/// # Errors
///
/// As [`spellcheck`], the helper's message being `could not handle
/// Suggest query <query>`.
pub(super) fn suggest(
    suggester: Option<&IndexReaderView<'_>>,
    reader: Option<&IndexReaderView<'_>>,
    analyzer: &Analyzer,
    text: Option<&[u16]>,
    clause_limit: usize,
) -> Result<Vec<String>, QueryError> {
    let results = match suggester {
        // `suggester != null && suggester.getCount() > 0`.
        Some(suggester) if suggester.num_docs() > 0 => {
            let Some(text) = text else {
                // `suggestQuery.getText()` of `null`.
                return Err(QueryError::new(
                    RUNTIME_EXCEPTION,
                    "could not handle Suggest query null",
                )
                .caused_by(QueryError::new(NULL_POINTER_EXCEPTION, "")));
            };
            lookup(suggester, analyzer, text).map_err(|cause| {
                if cause.refusal.is_some() {
                    return cause;
                }
                QueryError::new(
                    RUNTIME_EXCEPTION,
                    format!(
                        "could not handle Suggest query SuggestQuery{{text='{}'}}",
                        String::from_utf16_lossy(text)
                    ),
                )
                .caused_by(cause)
            })?
        }
        _ => Vec::new(),
    };
    let mut found = Vec::new();
    for result in results {
        if recheck(reader, analyzer, &result.key, FULLTEXT, clause_limit)? {
            found.push(format!(
                "{{term={},weight={}}}",
                String::from_utf16_lossy(&result.key),
                result.value
            ));
        }
    }
    Ok(found)
}

/// `qp.createPhraseQuery(field, text)` searched for its top 100, and the
/// first hit's stored document read (`searcher.doc`): whether the search
/// found one. Every path is accessible to the admin session.
fn recheck(
    reader: Option<&IndexReaderView<'_>>,
    analyzer: &Analyzer,
    text: &[u16],
    field: &str,
    clause_limit: usize,
) -> Result<bool, QueryError> {
    // The definition's analyzer takes `:suggest` and `:fulltext` through
    // its default chain; froe's analyzer routes some names to the
    // writer's own chains, so the text is analyzed under `:fulltext`.
    let stream = analyzer.tokens_units(FULLTEXT, text);
    let Some(query) = recheck_phrase(&stream, field)? else {
        return Err(QueryError::new(NULL_POINTER_EXCEPTION, NULL_QUERY_TEXT));
    };
    let Some(reader) = reader else {
        return Ok(false);
    };
    let searcher = IndexSearcher::new(reader, clause_limit);
    let top = searcher
        .search(&query, None, RECHECK_HITS)
        .map_err(|error| failure(&error))?;
    if top.total_hits <= 0 {
        return Ok(false);
    }
    let Some(first) = top.score_docs.first() else {
        return Ok(false);
    };
    searcher
        .reader()
        .document(first.doc)
        .map_err(|error| failure(&error))?;
    Ok(true)
}

/// A helper's `RuntimeException(message, e)` around a search failure; a
/// refusal stays one.
fn wrapped(error: &SearchError, message: String) -> QueryError {
    let cause = failure(error);
    if cause.refusal.is_some() {
        return cause;
    }
    QueryError::new(RUNTIME_EXCEPTION, message).caused_by(cause)
}
