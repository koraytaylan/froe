//! Lucene spellcheck: the `rep:spellcheck` suggestions the index answers as
//! virtual rows, through `LuceneFeature::virtual_rows`.
//!
//! QI §6.4, QI §8.5 #11 and QE §14 #33 specify it; task 1361
//! `answer-spellcheck` of plan 0013 fills it. The Java is oak-lucene
//! 1.90.0's `LucenePropertyIndex` (`getLuceneRequest`'s `spellcheck?`
//! branch and `loadDocs`' `SpellcheckQuery` branch), `util/SpellcheckHelper`,
//! and the inlined `lucene-suggest` 4.7.2 `DirectSpellChecker` over the
//! vendored `FuzzyTermsEnum`, with `QueryBuilder.createFieldQuery` for the
//! re-check.
//!
//! # The request
//!
//! `getLuceneRequest` reads the definition's function restriction as
//! suggest does (`super::suggest::native_value`) and, when its value starts
//! with `spellcheck?`, removes every `spellcheck?` (`String.replace`) and
//! hands the rest to `SpellcheckHelper.getSpellcheckQuery`: split on `&`,
//! each part on `=` (`String.split`, trailing empty strings dropped), a part
//! not splitting into exactly two throws, and the last `term` wins. No
//! `term` is `new Term(":spellcheck", null)`, a `NullPointerException`.
//!
//! # The suggestions
//!
//! `DirectSpellChecker.suggestSimilar(term, 10, reader)` with every default:
//! a `term.text()` of fewer than four code points has no suggestions; the
//! text is lower-cased (`toLowerCase(Locale.ROOT)`); a term whose `docFreq`
//! in `:spellcheck` is positive — deleted documents count until a merge
//! drops them — has none. Otherwise a `FuzzyTermsEnum` at one edit, prefix
//! one code point, transpositions on, enumerates the merged terms of
//! `:spellcheck` in byte order into a queue of `10 * 5 = 50` (skipping a
//! boost not above a full queue's least, the query's own bytes, and a score
//! below `0.5`), and when it gathered fewer than fifty a second enumeration
//! at two edits joins it (a `HashSet`, the first entry of a term kept). The
//! score is the enumeration's boost, `1 - ed / min(codePoints,
//! termLength)` in `float`. The union is sorted by score, then `docFreq`,
//! descending, then by the string ascending (`String.compareTo`, UTF-16
//! units), and cut to ten.
//!
//! The enumeration's `MaxNonCompetitiveBoostAttribute` feedback, which
//! lowers its edit distance once the queue is full, only stops it from
//! producing terms whose boost could not beat the queue's least, which the
//! queue skips anyway: a term `d` edits away boosts at most `1 - d /
//! termLength`, the bound the enumeration drops `d` below. froe therefore
//! enumerates every accepted term.
//!
//! # The re-check and the rows
//!
//! For each suggestion in order, `loadDocs` builds
//! `QueryParser(LUCENE_47, aclCheckField, definition.getAnalyzer())
//! .createPhraseQuery(aclCheckField, QueryParserBase.escape(suggestion))`
//! — `aclCheckField` is `:fulltext` for a full-text enabled definition,
//! else `:spellcheck` — over the **escaped** text (`createPhraseQuery` is
//! `QueryBuilder`'s and never unescapes), adds the `:ancestors` clause
//! (`addDescendantClauseIfRequired`), searches the top 100 of `:data` and
//! emits `FulltextResultRow(suggestion)` when the first hit, read with
//! `searcher.doc`, is accessible — always, for the admin session froe
//! answers as. The definition's analyzer routes `:spellcheck` like any
//! other field (the shingles are the writer's), so a suggestion the field's
//! phrase misses is dropped: one of a deleted document, or text only
//! `:spellcheck` holds. The row is virtual, its path `/`, its `jcr:score`
//! `1.0`, and `rep:spellcheck()` and `rep:suggest()` read the suggestion.
//!
//! An analysis that yields no token (a stop word) makes the query `null`,
//! and the search throws. `loadDocs` catches every exception, but the rows
//! it queued before one stay queued: [`Spellcheck::virtual_rows`] returns
//! them, while one before the first row is an `Err` the cursor turns into
//! no rows. A refusal ([`QueryError::refusal`]) is always an `Err`.

#![allow(
    dead_code,
    reason = "the Lucene cursor (1357) constructs the feature per definition and calls it"
)]

#[cfg(test)]
mod tests;

use std::cmp::Ordering;
use std::collections::BTreeMap;

use super::suggest::{
    RUNTIME_EXCEPTION, java_split_units, message, native_value, path_restriction,
    replace_all_units, runtime, utf8_to_utf16,
};
use crate::content::node::NodeState;
use crate::index::IndexError;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException, unsupported_rule};
use crate::index::lucene::analysis::field_names;
use crate::index::lucene::analysis::{
    Analyzer, AnalyzerSettings, DEFAULT_MAXIMUM_FIELD_LENGTH, Token, TokenStreamResult,
};
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::search::api::{
    LeafReaderView, Occur, Query, SearchError, SeekStatus, Term,
};
use crate::index::lucene::search::reader::segment::index_error;
use crate::index::lucene::search::reader::view::{IndexReaderView, open_index_directory};
use crate::index::lucene::search::scoring::multi_term::levenshtein::{Edits, FuzzyTerms};
use crate::index::lucene::search::scoring::searcher::IndexSearcher;
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{IndexPlan, IndexRow, QueryContext};
use crate::query::model::values::{JavaText, PropertyType, PropertyValue, Value};

/// `SpellcheckImpl.SPELLCHECK_PREFIX`, the prefix `getLuceneRequest` tests.
const SPELLCHECK_PREFIX: &str = "spellcheck?";

/// `FieldNames.FULLTEXT`, the re-check field of a full-text enabled
/// definition.
const FULLTEXT_FIELD: &str = ":fulltext";

/// The `:data` child the index node reads.
const DATA_CHILD: &str = ":data";

/// `SpellcheckHelper.getSpellcheckQuery`'s count, the suggestions asked.
const SUGGESTIONS: usize = 10;

/// `DirectSpellChecker`'s `maxInspections`.
const MAXIMUM_INSPECTIONS: usize = 5;

/// `DirectSpellChecker`'s `minQueryLength`, in code points.
const MINIMUM_QUERY_LENGTH: usize = 4;

/// `DirectSpellChecker`'s `minPrefix`.
const MINIMUM_PREFIX: usize = 1;

/// `SpellChecker.DEFAULT_ACCURACY`.
const ACCURACY: f32 = 0.5;

/// `loadDocs`' `searcher.search(query, 100)`.
const RECHECK_HITS: i32 = 100;

/// `QueryConstants.JCR_SCORE`.
const SCORE_COLUMN: &str = "jcr:score";

/// `QueryConstants.REP_SPELLCHECK`.
const SPELLCHECK_COLUMN: &str = "rep:spellcheck()";

/// `QueryConstants.REP_SUGGEST`, which `IndexResultRow.getValue` answers
/// with the suggestion too.
const SUGGEST_COLUMN: &str = "rep:suggest()";

/// The spellcheck feature of one Lucene definition.
pub(crate) struct Spellcheck<'definition> {
    definition: &'definition IndexDefinition,
    /// `getFunctionName()` (`"native*" + functionName`), `None` when
    /// `hasFunctionDefined()` is false.
    function_name: Option<String>,
    /// `isFullTextEnabled()`: some defined rule is full-text enabled.
    fulltext_enabled: bool,
    /// `evaluatePathRestrictions()`.
    evaluate_path_restrictions: bool,
    /// `definition.getAnalyzer()`.
    analyzer: Analyzer,
}

impl<'definition> Spellcheck<'definition> {
    /// The feature of `definition`, whose rules are `rules` and whose
    /// `getFunctionName()` is `function_name` (`None` when the definition
    /// has no function; the planner settles it, QI §6.1).
    ///
    /// # Errors
    ///
    /// The definition's `analyzers/default` cannot be built, which Oak's
    /// `LuceneIndexDefinition` rejects before any query, or is refused.
    pub(crate) fn new(
        definition: &'definition IndexDefinition,
        rules: &IndexingRules,
        function_name: Option<String>,
    ) -> Result<Self, QueryError> {
        Ok(Self {
            definition,
            function_name,
            fulltext_enabled: rules.rules.iter().any(|rule| rule.fulltext_enabled),
            evaluate_path_restrictions: rules.evaluate_path_restrictions,
            analyzer: definition_analyzer(rules, &definition.path)?,
        })
    }

    /// The function restriction's value when it asks for spellchecking.
    ///
    /// The request is a Java string, read exactly: an unpaired surrogate
    /// reaches the spell checker as Oak's does.
    fn spellcheck_request(&self, filter: &Filter) -> Option<JavaText> {
        let name = self.function_name.as_ref()?;
        let value = native_value(filter, name)?;
        value
            .lossy()
            .starts_with(SPELLCHECK_PREFIX)
            .then_some(value)
    }

    /// `aclCheckField`.
    const fn check_field(&self) -> &'static str {
        if self.fulltext_enabled {
            FULLTEXT_FIELD
        } else {
            field_names::SPELLCHECK
        }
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

    /// The re-check query of `suggestion`, with the descendant clause:
    /// `None` is Lucene's `null`, which the search then throws on.
    ///
    /// # Errors
    ///
    /// The analyzer throws (an exception `loadDocs` catches) or is refused.
    fn recheck_query(
        &self,
        suggestion: &[u16],
        descendant: Option<&str>,
    ) -> Result<Option<Query>, QueryError> {
        // The definition's analyzer takes `:spellcheck` through its default
        // chain like any field but `:ancestors`; froe's analyzer routes that
        // name to the writer's shingles, so it is asked under `:fulltext`.
        let stream = self
            .analyzer
            .tokens_units(FULLTEXT_FIELD, &escape(suggestion));
        let Some(query) = recheck_phrase(&stream, self.check_field())? else {
            return Ok(None);
        };
        Ok(Some(match descendant {
            Some(path) => Query::Boolean {
                clauses: vec![
                    (query, Occur::Must),
                    (
                        Query::Term {
                            term: Term {
                                field: field_names::ANCESTORS.into(),
                                bytes: path.as_bytes().to_vec(),
                            },
                            boost: 1.0,
                        },
                        Occur::Must,
                    ),
                ],
                disable_coord: false,
                minimum_should_match: 0,
                boost: 1.0,
            },
            None => query,
        }))
    }

    /// Whether the re-check of `suggestion` finds a document, whose stored
    /// fields `searcher.doc` reads; every path is accessible to the admin
    /// session.
    fn accessible(
        &self,
        searcher: &IndexSearcher<'_, '_>,
        suggestion: &[u16],
        descendant: Option<&str>,
    ) -> Result<bool, QueryError> {
        let Some(query) = self.recheck_query(suggestion, descendant)? else {
            // `createPhraseQuery` gave `null`; the search throws on it, or
            // on the `MUST` clause `addDescendantClauseIfRequired` wrapped
            // it in.
            let text = if descendant.is_some() {
                NULL_CLAUSE_QUERY_TEXT
            } else {
                NULL_QUERY_TEXT
            };
            return Err(QueryError::new("java.lang.NullPointerException", text));
        };
        let top = searcher
            .search(&query, None, RECHECK_HITS)
            .map_err(|error| search_error(&error))?;
        if top.total_hits <= 0 {
            return Ok(false);
        }
        let Some(first) = top.score_docs.first() else {
            return Ok(false);
        };
        searcher
            .reader()
            .document(first.doc)
            .map_err(|error| search_error(&error))?;
        Ok(true)
    }
}

impl LuceneFeature for Spellcheck<'_> {
    fn wants(&self, filter: &Filter) -> bool {
        self.spellcheck_request(filter).is_some()
    }

    /// Opens `:data` itself, as [`super::suggest::Suggest`] opens
    /// `:suggest-data`: the spell checker asks the composite reader's
    /// `docFreq` and merged terms, and the re-check scores through an
    /// `IndexSearcher`, neither of which `leaves` carries.
    fn virtual_rows(
        &self,
        plan: &IndexPlan,
        _leaves: &[&dyn LeafReaderView],
        cx: &QueryContext<'_>,
    ) -> Result<Option<Vec<IndexRow>>, QueryError> {
        let Some(request) = self.spellcheck_request(&plan.filter) else {
            return Ok(None);
        };
        // The index node's reader is open before `getLuceneRequest` parses.
        let node = self.definition_node(cx)?;
        let directory = open_index_directory(
            cx.provider,
            &node,
            self.definition,
            DATA_CHILD,
            cx.data_store,
        )
        .map_err(|error| search_error(&error))?;
        let reader = match &directory {
            Some(directory) => {
                IndexReaderView::open(directory).map_err(|error| search_error(&error))?
            }
            None => None,
        };
        let units =
            spellcheck_query_units(&replace_all_units(&request.units(), SPELLCHECK_PREFIX))?;
        // No commit is an empty reader: no terms, no suggestions.
        let Some(reader) = reader else {
            return Ok(Some(Vec::new()));
        };
        let words = suggest_similar(&reader, &units).map_err(|error| {
            let cause = search_error(&error);
            if cause.refusal.is_some() {
                return cause;
            }
            let mut text = message(
                &format!(
                    "could not handle Spellcheck query SpellcheckQuery{{term={}:",
                    field_names::SPELLCHECK
                ),
                &units,
            );
            text.push_str(&format!(", count={SUGGESTIONS}}}"));
            QueryError::new(RUNTIME_EXCEPTION, text).caused_by(cause)
        })?;
        let searcher = IndexSearcher::new(&reader, cx.settings.boolean_clause_limit);
        let descendant = self.descendant_path(plan)?;
        let mut rows = Vec::new();
        for word in words {
            match self.accessible(&searcher, &word.string, descendant.as_deref()) {
                Ok(true) => rows.push(suggestion_row(&word.string)),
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

/// `definition.getAnalyzer()`: Oak's own analyzer or the definition's
/// `analyzers/default`, under the token-count cap.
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
    let Some(node) = &rules.analyzers else {
        return Ok(analyzer);
    };
    match crate::index::lucene::documents::custom_analyzers::build_default(node, path) {
        Ok(Some(custom)) => Ok(analyzer.with_custom_default(custom)),
        Ok(None) => Ok(analyzer),
        Err(IndexError::Refused { rule, reason, .. }) => Err(QueryError::refused(rule, reason)),
        Err(error) => Err(runtime(error.to_string())),
    }
}

/// `SpellcheckHelper.getSpellcheckQuery`: the text of the last `term`.
///
/// # Errors
///
/// A part that does not split into a key and a value (`RuntimeException`),
/// or no `term` (the `NullPointerException` of `new Term(field, null)`).
pub(crate) fn spellcheck_query(query: &str) -> Result<String, QueryError> {
    spellcheck_query_units(&query.encode_utf16().collect::<Vec<_>>())
        .map(|units| String::from_utf16_lossy(&units))
}

/// [`spellcheck_query`] of the query as Java's UTF-16 units.
///
/// # Errors
///
/// As [`spellcheck_query`].
pub(crate) fn spellcheck_query_units(query: &[u16]) -> Result<Vec<u16>, QueryError> {
    let mut text = None;
    for part in java_split_units(query, u16::from(b'&')) {
        match java_split_units(part, u16::from(b'=')).as_slice() {
            [key, value] => {
                if *key == "term".encode_utf16().collect::<Vec<_>>() {
                    text = Some(value.to_vec());
                }
            }
            _ => {
                return Err(QueryError::new(
                    RUNTIME_EXCEPTION,
                    message("Unparsable native Lucene Spellcheck query: ", query),
                ));
            }
        }
    }
    text.ok_or_else(|| QueryError::new("java.lang.NullPointerException", NULL_TERM_TEXT))
}

/// The image's `NullPointerException` text of `new Term(":spellcheck",
/// null)` (`BytesRef(CharSequence)` reads its length), probed in
/// `tests/fixtures/query-review-1375-3/out/npe.tsv` (`spellcheck-no-term`).
pub(crate) const NULL_TERM_TEXT: &str =
    "Cannot invoke \"java.lang.CharSequence.length()\" because \"text\" is null";

/// The image's `NullPointerException` text of `searcher.search(null, 100)`:
/// `IndexSearcher.rewrite` calls `query.rewrite` on its `null` argument
/// (`out/npe.tsv`, `search-null`).
pub(crate) const NULL_QUERY_TEXT: &str = "Cannot invoke \
     \"org.apache.lucene.search.Query.rewrite(org.apache.lucene.index.IndexReader)\" \
     because \"query\" is null";

/// The same search when `addDescendantClauseIfRequired` wrapped the `null`
/// query as a `MUST` clause beside the `:ancestors` term:
/// `BooleanQuery.rewrite` rewrites each clause's query (`out/npe.tsv`,
/// `search-null-descendant`).
pub(crate) const NULL_CLAUSE_QUERY_TEXT: &str = "Cannot invoke \
     \"org.apache.lucene.search.Query.rewrite(org.apache.lucene.index.IndexReader)\" \
     because the return value of \"org.apache.lucene.search.BooleanClause.getQuery()\" is null";

/// `SuggestWord`: one suggestion of the spell checker.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SuggestWord {
    /// `string`, the term as Java's string.
    pub(crate) string: Vec<u16>,
    /// `score`.
    pub(crate) score: f32,
    /// `freq`, the term's `docFreq`.
    pub(crate) freq: i32,
}

/// `DirectSpellChecker.ScoreTerm`: an accepted term in the queue.
struct ScoreTerm {
    term: Vec<u8>,
    boost: f32,
    doc_freq: i32,
    score: f32,
}

/// `ScoreTerm.compareTo`: by boost, then by term **descending**, so the
/// queue's least is the lowest boost and, among equal boosts, the greatest
/// term.
#[expect(clippy::float_cmp, reason = "Java's float ==")]
fn compare_score_terms(this: &ScoreTerm, other: &ScoreTerm) -> Ordering {
    if this.term == other.term {
        return Ordering::Equal;
    }
    if this.boost == other.boost {
        return other.term.cmp(&this.term);
    }
    this.boost.total_cmp(&other.boost)
}

/// `SuggestWordScoreComparator.compare`: score, then frequency, then the
/// string reversed (`second.string.compareTo(first.string)`).
fn compare_words(first: &SuggestWord, second: &SuggestWord) -> Ordering {
    if first.score > second.score {
        return Ordering::Greater;
    }
    if first.score < second.score {
        return Ordering::Less;
    }
    if first.freq > second.freq {
        return Ordering::Greater;
    }
    if first.freq < second.freq {
        return Ordering::Less;
    }
    second.string.cmp(&first.string)
}

/// `DirectSpellChecker.suggestSimilar(new Term(":spellcheck", text), 10,
/// reader)`, `text` being the request's Java string.
///
/// # Errors
///
/// The index cannot be read.
pub(crate) fn suggest_similar(
    reader: &IndexReaderView<'_>,
    text: &[u16],
) -> Result<Vec<SuggestWord>, SearchError> {
    // `term.text()`: the string decoded from the term's bytes, whose
    // encoding wrote U+FFFD for an unpaired surrogate.
    let text: Vec<u16> = String::from_utf16_lossy(text).encode_utf16().collect();
    if char::decode_utf16(text.iter().copied()).count() < MINIMUM_QUERY_LENGTH {
        return Ok(Vec::new());
    }
    let lowered = String::from_utf16_lossy(&crate::java::to_lower_case(&text));
    let bytes = lowered.as_bytes();
    let units: Vec<u16> = lowered.encode_utf16().collect();
    // `SUGGEST_WHEN_NOT_IN_INDEX`. With a frequency of 0 neither the
    // `maxQueryFrequency` cut nor `thresholdFrequency` (0) applies, and
    // the frequency every candidate must exceed stays 0.
    if reader.doc_freq(field_names::SPELLCHECK, bytes)? > 0 {
        return Ok(Vec::new());
    }
    let inspections = SUGGESTIONS * MAXIMUM_INSPECTIONS;
    let mut terms = inspect(reader, bytes, &units, inspections, 1)?;
    if terms.len() < inspections {
        // The `HashSet` union keeps the first pass's entry of a term; both
        // passes score a term alike.
        for more in inspect(reader, bytes, &units, inspections, 2)? {
            if !terms.iter().any(|known| known.term == more.term) {
                terms.push(more);
            }
        }
    }
    let mut words = terms
        .into_iter()
        .map(|term| {
            Ok(SuggestWord {
                string: utf8_to_utf16(&term.term)?,
                score: term.score,
                freq: term.doc_freq,
            })
        })
        .collect::<Result<Vec<_>, SearchError>>()?;
    // `ArrayUtil.timSort(…, reverseOrder(comparator))`, stable. Distinct
    // terms decode to distinct strings, so no two words compare equal and
    // the `HashSet`'s order cannot show.
    words.sort_by(|first, second| compare_words(second, first));
    words.truncate(SUGGESTIONS);
    Ok(words)
}

/// The protected `suggestSimilar(term, 50, reader, 0, editDistance, 0.5)`:
/// the queue of the best `queue_size` terms within `edit_distance` of the
/// query, in no particular order.
fn inspect(
    reader: &IndexReaderView<'_>,
    query: &[u8],
    query_units: &[u16],
    queue_size: usize,
    edit_distance: u32,
) -> Result<Vec<ScoreTerm>, SearchError> {
    let prefix = MINIMUM_PREFIX.max(edit_distance.saturating_sub(1) as usize);
    let fuzzy = FuzzyTerms::new(
        query,
        query_units,
        edit_distance,
        prefix,
        Edits::WithTranspositions,
    );
    let mut queue: Vec<ScoreTerm> = Vec::new();
    for (term, doc_freq) in merged_terms(reader, &fuzzy.seek_prefix())? {
        let Some(boost) = fuzzy.boost(&term) else {
            continue;
        };
        let least = queue
            .iter()
            .min_by(|first, second| compare_score_terms(first, second));
        if queue.len() >= queue_size && least.is_some_and(|least| boost <= least.boost) {
            continue;
        }
        if term == query || doc_freq <= 0 {
            continue;
        }
        // `boost / getScaleFactor() + getMinSimilarity()`: an edit-count
        // enumeration scales by `1.0f` from a minimum of 0.
        let (scale_factor, minimum_similarity) = (1.0f32, 0.0f32);
        let score = boost / scale_factor + minimum_similarity;
        if score < ACCURACY {
            continue;
        }
        queue.push(ScoreTerm {
            term,
            boost,
            doc_freq,
            score,
        });
        if queue.len() > queue_size
            && let Some((at, _)) = queue
                .iter()
                .enumerate()
                .min_by(|(_, first), (_, second)| compare_score_terms(first, second))
        {
            queue.swap_remove(at);
        }
    }
    Ok(queue)
}

/// `MultiFields.getTerms(reader, ":spellcheck")` from `prefix` on: every
/// term of every leaf starting with the prefix's bytes, in byte order, with
/// its `docFreq` summed over the leaves (`MultiTermsEnum`).
fn merged_terms(
    reader: &IndexReaderView<'_>,
    prefix: &[u8],
) -> Result<BTreeMap<Vec<u8>, i32>, SearchError> {
    let mut merged: BTreeMap<Vec<u8>, i32> = BTreeMap::new();
    for leaf in reader.leaves() {
        let Some(mut terms) = leaf.terms(field_names::SPELLCHECK)? else {
            continue;
        };
        let mut positioned = terms.seek_ceil(prefix)? != SeekStatus::End;
        while positioned && terms.term().starts_with(prefix) {
            let doc_freq = terms.doc_freq();
            let entry = merged.entry(terms.term().to_vec()).or_insert(0);
            *entry = entry.wrapping_add(doc_freq);
            positioned = terms.next()?.is_some();
        }
    }
    Ok(merged)
}

/// `QueryParserBase.escape`: a backslash before every character of the
/// classic syntax.
fn escape(text: &[u16]) -> Vec<u16> {
    const SYNTAX: &[u8] = b"\\+-!():^[]\"{}~*?|&/";
    let mut escaped = Vec::with_capacity(text.len());
    for &unit in text {
        if u8::try_from(unit).is_ok_and(|byte| SYNTAX.contains(&byte)) {
            escaped.push(u16::from(b'\\'));
        }
        escaped.push(unit);
    }
    escaped
}

/// `createPhraseQuery(field, escaped)` over the analyzed `stream`, its
/// failure as `createFieldQuery` meets it
/// ([`TokenStreamResult::query_tokens`]): an `IOException` filling the
/// token cache leaves no token, so a `null` query; one from `tokenStream` or
/// `reset` is rethrown as `RuntimeException("Error analyzing query text",
/// e)`; anything else propagates; `close` is swallowed. Every exception
/// ends `loadDocs`' loop, as the search of a `null` query does.
///
/// # Errors
///
/// The exception, or the refusal of an analyzer froe cannot decide.
pub(crate) fn recheck_phrase(
    stream: &TokenStreamResult,
    field: &str,
) -> Result<Option<Query>, QueryError> {
    match stream.query_tokens() {
        Ok(tokens) => Ok(phrase_query(tokens, field)),
        Err(failure) => Err(match failure.query_builder_exception() {
            Ok(exception) | Err(AnalysisError::Java(exception)) => java_error(&exception),
            Err(AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason)) => {
                QueryError::refused(unsupported_rule(&reason), reason)
            }
        }),
    }
}

/// A Java exception and its causes as the query error they are.
pub(super) fn java_error(exception: &JavaException) -> QueryError {
    let error = QueryError::java(
        exception.class_name.clone(),
        exception
            .message_units()
            .map(|units| JavaText::from_units(&units)),
    );
    match &exception.cause {
        Some(cause) => error.caused_by(java_error(cause)),
        None => error,
    }
}

/// `QueryBuilder.createFieldQuery(analyzer, MUST, field, text, quoted =
/// true, slop 0)` over the analyzed `tokens`: `None` without a token, a
/// `TermQuery` for one, a `BooleanQuery` of `SHOULD` terms (coord disabled)
/// for several at one position, a `MultiPhraseQuery` when some share a
/// position, and a `PhraseQuery` otherwise; positions increment as
/// `enablePositionIncrements` (true) has them.
fn phrase_query(tokens: &[Token], field: &str) -> Option<Query> {
    let term = |index: usize| Term {
        field: field.into(),
        bytes: tokens[index].term.as_bytes().to_vec(),
    };
    match tokens.len() {
        0 => return None,
        1 => {
            return Some(Query::Term {
                term: term(0),
                boost: 1.0,
            });
        }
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
    if several_at_one_position {
        if position_count == 1 {
            return Some(Query::Boolean {
                clauses: (0..tokens.len())
                    .map(|index| {
                        (
                            Query::Term {
                                term: term(index),
                                boost: 1.0,
                            },
                            Occur::Should,
                        )
                    })
                    .collect(),
                disable_coord: true,
                minimum_should_match: 0,
                boost: 1.0,
            });
        }
        let mut term_arrays = Vec::new();
        let mut positions = Vec::new();
        let mut current: Vec<Term> = Vec::new();
        let mut position = -1i32;
        for (index, token) in tokens.iter().enumerate() {
            let increment = token.position_increment;
            if increment > 0 && !current.is_empty() {
                term_arrays.push(std::mem::take(&mut current));
                positions.push(position);
            }
            position = position.wrapping_add(increment);
            current.push(term(index));
        }
        term_arrays.push(current);
        positions.push(position);
        return Some(Query::MultiPhrase {
            field: Some(field.into()),
            term_arrays,
            positions,
            slop: 0,
            boost: 1.0,
        });
    }
    let mut terms = Vec::with_capacity(tokens.len());
    let mut positions = Vec::with_capacity(tokens.len());
    let mut position = -1i32;
    for (index, token) in tokens.iter().enumerate() {
        position = position.wrapping_add(token.position_increment);
        terms.push(term(index));
        positions.push(position);
    }
    Some(Query::Phrase {
        terms,
        positions,
        slop: 0,
        boost: 1.0,
    })
}

/// `FulltextResultRow(suggestion)` as the cursor's row reads it.
fn suggestion_row(suggestion: &[u16]) -> IndexRow {
    let text = JavaText::from_units(suggestion);
    let value = || {
        Some(PropertyValue::single(
            PropertyType::String,
            Value::String(text.clone()),
        ))
    };
    let mut row = IndexRow {
        path: "/".to_owned(),
        columns: vec![
            (
                SCORE_COLUMN.to_owned(),
                Some(PropertyValue::single(
                    PropertyType::Double,
                    Value::Double(1.0),
                )),
            ),
            (SPELLCHECK_COLUMN.to_owned(), value()),
            (SUGGEST_COLUMN.to_owned(), value()),
        ],
        is_virtual: true,
        failing_columns: Vec::new(),
    };
    crate::query::indexes::lucene::cursor::fail_virtual_row_columns(&mut row);
    row
}

/// A search error as the query error the cursor receives: a refusal stays
/// one, anything else is an exception `loadDocs` catches.
fn search_error(error: &SearchError) -> QueryError {
    if let SearchError::Refused { rule, message } = error {
        return QueryError::refused(rule, message.clone());
    }
    if let Some(IndexError::Refused { rule, reason, .. }) = index_error(error) {
        return QueryError::refused(rule, reason.clone());
    }
    runtime(error.to_string())
}
