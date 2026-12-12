//! compatVersion 1's `LuceneIndex.getLuceneRequest` (QI §3.9): its own
//! full-text query (`getFullTextQuery`, `tokenToQuery`, `tokenize`), the
//! native branch, and `addNonFullTextConstraints` over the `nt:base` rule.
//!
//! Ported from oak-lucene 1.90.0's `LuceneIndex` and `TermFactory`
//! (Apache-2.0, `jackrabbit-oak-1.90.0`). The class differs from
//! `LucenePropertyIndex` throughout: a `CONTAINS` is its parsed base, not
//! its raw text; a term is the analyzer's tokens of `:fulltext` merged
//! with the `*` and `?` around them, not a parse; `LIKE` is always a
//! `WildcardQuery`; ranges are the first token of each bound; and every
//! restriction whose type the rule's `includePropertyTypes` does not name
//! — all of them, by default — is left to the engine.

use crate::content::value::BinaryValue;
use crate::index::lucene::analysis::custom::{
    AnalysisError, JavaException, StreamStage, unsupported_rule,
};
use crate::index::lucene::analysis::{Analyzer, TokenStreamResult};
use crate::index::lucene::documents::rules::IndexingRule;
use crate::index::lucene::search::api::{LeafReaderView, Occur, Query, Term};
use crate::index::lucene::search::reader::view::{IndexReaderView, LeafView};
use crate::index::lucene::search::text::classic_parser::{
    ClassicParseError, ParserLimits, parse_units,
};
use crate::java_number::{NumberFormatError, parse_float};
use crate::query::QueryError;
use crate::query::indexes::lucene::auxiliary::similar::more_like_this_query;
use crate::query::indexes::lucene::auxiliary::spellcheck::spellcheck_query;
use crate::query::indexes::lucene::auxiliary::suggest::suggest_query;
use crate::query::indexes::lucene::planner::LuceneDefinition;
use crate::query::indexes::lucene::request::{boolean, perform_additional_wraps};
use crate::query::indexes::property::{NULL_POINTER_EXCEPTION, unreadable};
use crate::query::model::ast::FullTextExpression;
use crate::query::model::filter::{
    Filter, PathRestriction, PropertyRestriction, parent_path as filter_parent_path,
};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::{self, BinaryContent, Origin, ValueError};
use crate::query::model::values::{BinaryReference, JavaText, PropertyType, PropertyValue, Value};


/// The `NullPointerException` text of `new Term(field, null)` in the
/// image (`CompatVectors.java`): `BytesRef(CharSequence)` reads its
/// length.
pub(super) const NULL_TERM_TEXT: &str =
    "Cannot invoke \"java.lang.CharSequence.length()\" because \"text\" is null";

/// The `NullPointerException` text of `pr.first.getValue(STRING)` for a
/// skip-tokenization property (`jcr:uuid`, …) restricted by an upper bound
/// alone (`LuceneIndex.java:745`), the image's helpful message, probed in
/// `tests/fixtures/query-lucene-review/out/v1types.tsv` (`c3/*`).
pub(super) const NULL_FIRST_TEXT: &str = "Cannot invoke \"org.apache.jackrabbit.oak.api.PropertyValue.\
     getValue(org.apache.jackrabbit.oak.api.Type)\" because \"pr.first\" is null";

/// `java.lang.StringIndexOutOfBoundsException`.
const STRING_INDEX_OUT_OF_BOUNDS: &str = "java.lang.StringIndexOutOfBoundsException";

/// The prefix of a more-like-this request.
const MLT: &str = "mlt?";

/// The prefix of a spellcheck request.
const SPELLCHECK: &str = "spellcheck?";

/// The prefix of a suggest request.
const SUGGEST: &str = "suggest?";

/// `FieldNames.FULLTEXT`.
const FULLTEXT: &str = ":fulltext";

/// `FieldNames.PATH`.
const PATH: &str = ":path";

/// `LuceneIndex.NATIVE_QUERY_FUNCTION`: the restriction `LuceneIndex`
/// reads, whatever the definition's `functionName`.
const NATIVE: &str = "native*lucene";

/// `QueryConstants.JCR_PATH`.
const JCR_PATH: &str = "jcr:path";

/// `LuceneIndex.fulltextTokens`.
const WILDCARDS: [u16; 2] = [b'*' as u16, b'?' as u16];

/// The restrictions `addNonFullTextConstraints` skips by name:
/// `rep:excerpt`, `oak:scoreExplanation`, `rep:facet`, `jcr:primaryType`
/// and `:localname`.
const SKIPPED: [&str; 5] = [
    "rep:excerpt",
    "oak:scoreExplanation",
    "rep:facet",
    "jcr:primaryType",
    ":localname",
];

/// `IndexHelper.NOT_TOKENIZED` (as the document maker lists it, read out
/// of the pinned image): a restriction on one of these is one `TermQuery`
/// of its value.
const NOT_TOKENIZED: [&str; 7] = [
    "jcr:uuid",
    "rep:authorizableId",
    "rep:disabled",
    "rep:impersonators",
    "rep:members",
    "rep:password",
    "rep:principalName",
];

/// The reader `getLuceneRequest` is given.
#[derive(Clone, Copy)]
pub(super) enum Reader<'r, 'd> {
    /// `null`: the plan text (`getPlanDescription`).
    Plan,
    /// The searcher's empty `MultiReader` of a definition without `:data`.
    Empty,
    /// The searcher's reader over `:data`.
    Open(&'r IndexReaderView<'d>),
}

/// What `getLuceneRequest(filter, reader, nonFullTextConstraints,
/// definition)` reads.
pub(super) struct Request<'i, 'r, 'd> {
    /// The plan's filter.
    pub(super) filter: &'i Filter,
    /// The reader.
    pub(super) reader: Reader<'r, 'd>,
    /// `nonFullTextConstraints`: the full-text condition has no relative
    /// parent.
    pub(super) non_full_text_constraints: bool,
    /// The index node's definition.
    pub(super) definition: &'i LuceneDefinition,
    /// `getAnalyzer()`.
    pub(super) analyzer: &'i Analyzer,
    /// The engine's settings (the clause limit, the parser's nesting).
    pub(super) settings: &'i Settings,
    /// Stored binaries a restriction value may hold.
    pub(super) binaries: &'i dyn BinaryContent,
}

/// What `getLuceneRequest` returns: `LuceneRequestFacade`'s request.
#[derive(Clone, Debug)]
pub(super) enum LuceneRequest {
    /// A Lucene `Query`.
    Query(Query),
    /// `SpellcheckHelper.SpellcheckQuery`: the `term` text, asked of a
    /// live reader.
    Spellcheck(String),
    /// `SuggestHelper.SuggestQuery`: the `term` text, `None` for Java's
    /// `null` (no `term`), asked of a live reader.
    Suggest(Option<Vec<u16>>),
}

impl LuceneRequest {
    /// The query of the plan text, which has no reader and so is always
    /// a `Query`.
    ///
    /// # Errors
    ///
    /// None in practice: a spellcheck or suggest request needs a reader.
    pub(super) fn into_query(self) -> Result<Query, QueryError> {
        match self {
            Self::Query(query) => Ok(query),
            Self::Spellcheck(_) | Self::Suggest(_) => Err(null_pointer()),
        }
    }
}

/// `getLuceneRequest(filter, reader, nonFullTextConstraints, definition)`.
///
/// # Errors
///
/// What Oak throws building it (none of which `loadDocs` catches), and
/// froe's refusals.
pub(super) fn lucene_request(request: &Request<'_, '_, '_>) -> Result<LuceneRequest, QueryError> {
    let mut qs = Vec::new();
    if let Some(expression) = &request.filter.full_text_constraint {
        qs.push(full_text_query(expression, request)?);
    }
    if let Some(restriction) = request.filter.property_restriction(NATIVE) {
        if let Some(other) = native(restriction, request, &mut qs)? {
            return Ok(other);
        }
    } else if request.non_full_text_constraints {
        non_full_text_constraints(request, &mut qs)?;
    }
    if qs.is_empty() {
        return Ok(LuceneRequest::Query(Query::MatchAll { boost: 1.0 }));
    }
    // `BooleanQuery.add` past the limit throws inside the wrap's own adds.
    perform_additional_wraps(qs, request.settings.boolean_clause_limit).map(LuceneRequest::Query)
}

/// The native text `String.valueOf(pr.first.getValue(pr.first.getType()))`.
enum NativeText {
    /// The text, as UTF-16 units.
    Known(Vec<u16>),
    /// A blob's `toString()` froe cannot spell: the record id of a binary
    /// bound or converted by the query (a fresh segment's), or of an
    /// external binary's value record. It never starts with a prefix the
    /// branch tests, and its parse is on the default field `""`, which no
    /// Oak document has.
    RecordId,
}

/// The native text of `restriction`'s `first` value.
fn native_text(
    restriction: &PropertyRestriction,
    request: &Request<'_, '_, '_>,
) -> Result<NativeText, QueryError> {
    let first = restriction.first.as_ref().ok_or_else(null_pointer)?;
    if !first.is_array {
        if let [Value::Binary(binary)] = first.values.as_slice() {
            return Ok(blob_text(binary));
        }
        if let Some(text) = request.filter.native_value(NATIVE) {
            return Ok(NativeText::Known(
                restriction
                    .value_units
                    .clone()
                    .unwrap_or_else(|| text.units().into_owned()),
            ));
        }
    }
    // `getValue(Type.STRINGS…)` is the property's `List`, whose
    // `AbstractCollection.toString` is `[e1, e2]`, each element its own
    // `toString` (the converters' text, a blob's record id).
    let mut text: Vec<u16> = vec![u16::from(b'[')];
    for (index, value) in first.values.iter().enumerate() {
        if index > 0 {
            text.extend(", ".encode_utf16());
        }
        match value {
            Value::Binary(binary) => match blob_text(binary) {
                NativeText::Known(units) => text.extend_from_slice(&units),
                NativeText::RecordId => return Ok(NativeText::RecordId),
            },
            value => text.extend_from_slice(
                &conversion::text(value, request.binaries)
                    .map_err(ValueError::into_query_error)?
                    .units(),
            ),
        }
    }
    text.push(u16::from(b']'));
    Ok(NativeText::Known(text))
}

/// `Blob.toString()` of a binary value: a segment blob's record id
/// (`Record.toString`, `<segment>.<record number as %08x>`), which froe
/// knows for a binary stored inline, and gives a bound binary the caller
/// wrote to the segment store (`Created`) as
/// `native::BOUND_BINARY_RECORD_ID`; a `StringBasedBlob`'s string itself
/// (a cast, or a BINARY bind value made from text, task 1375).
fn blob_text(binary: &BinaryReference) -> NativeText {
    match binary {
        BinaryReference::Stored(BinaryValue::Inline {
            record_identifier, ..
        }) => NativeText::Known(record_identifier.to_string().encode_utf16().collect()),
        BinaryReference::Bytes(bytes) => {
            NativeText::Known(String::from_utf8_lossy(bytes).encode_utf16().collect())
        }
        BinaryReference::Created(_) => NativeText::Known(
            crate::query::indexes::lucene::request::native::BOUND_BINARY_RECORD_ID
                .encode_utf16()
                .collect(),
        ),
        BinaryReference::Stored(BinaryValue::External { .. }) => NativeText::RecordId,
    }
}

/// The `native*lucene` branch. `mlt?` adds `MoreLikeThisHelper`'s query
/// against a live reader and falls through to the parser too, as Oak's
/// two `if` chains do; `spellcheck?` and `suggest?` are the helpers'
/// requests against a live reader and add nothing without one; anything
/// else is the classic parser's query. A request other than a query is
/// returned as it is.
fn native(
    restriction: &PropertyRestriction,
    request: &Request<'_, '_, '_>,
    qs: &mut Vec<Query>,
) -> Result<Option<LuceneRequest>, QueryError> {
    let units = match native_text(restriction, request)? {
        NativeText::Known(units) => units,
        NativeText::RecordId => {
            return match request.reader {
                // Its parse is on the field `""`: it matches nothing.
                Reader::Empty | Reader::Open(_) => {
                    qs.push(term_query(term("", &[])));
                    Ok(None)
                }
                // Its EXPLAIN text is a record id froe does not keep
                // (owner: task 1375).
                Reader::Plan => Err(QueryError::not_built("1375")),
            };
        }
    };
    let text = String::from_utf16_lossy(&units);
    let leaves: Option<Vec<LeafView<'_>>> = match request.reader {
        Reader::Plan => None,
        Reader::Empty => Some(Vec::new()),
        Reader::Open(reader) => Some(reader.leaves().collect()),
    };
    if text.starts_with(MLT)
        && let Some(leaves) = &leaves
    {
        let views: Vec<&dyn LeafReaderView> = leaves
            .iter()
            .map(|leaf| leaf as &dyn LeafReaderView)
            .collect();
        let parameters = JavaText::from(text.replace(MLT, ""));
        if let Some(query) = more_like_this_query(
            &views,
            request.analyzer,
            &parameters,
            request.settings.boolean_clause_limit,
        )? {
            qs.push(query);
        }
    }
    if text.starts_with(SPELLCHECK) {
        if leaves.is_some() {
            return spellcheck_request(&text.replace(SPELLCHECK, "")).map(Some);
        }
        return Ok(None);
    }
    if text.starts_with(SUGGEST) {
        if leaves.is_some() {
            let parameters = text.replace(SUGGEST, "");
            return Ok(Some(LuceneRequest::Suggest(suggest_query(&parameters)?)));
        }
        return Ok(None);
    }
    let limits = ParserLimits {
        nesting_depth: request.settings.nesting_depth_limit,
        max_clause_count: request.settings.boolean_clause_limit,
    };
    qs.push(parse_units(&units, request.analyzer, limits).map_err(parse_error)?);
    Ok(None)
}

/// `SpellcheckHelper.getSpellcheckQuery(parameters, reader)`: the last
/// `term`; a part that is no key-value pair throws, and no `term` is the
/// `NullPointerException` of `new Term(":spellcheck", null)`, as the
/// image words it (`CompatVectors.java`).
fn spellcheck_request(parameters: &str) -> Result<LuceneRequest, QueryError> {
    match spellcheck_query(parameters) {
        Ok(text) => Ok(LuceneRequest::Spellcheck(text)),
        Err(error) if error.java_class == NULL_POINTER_EXCEPTION => {
            Err(QueryError::new(NULL_POINTER_EXCEPTION, NULL_TERM_TEXT))
        }
        Err(error) => Err(error),
    }
}

/// What escapes `QueryParser.parse` with Oak's rethrow, or froe's refusal.
fn parse_error(error: ClassicParseError) -> QueryError {
    match error {
        ClassicParseError::Java(exception)
        | ClassicParseError::Refused(AnalysisError::Java(exception)) => java_error(&exception),
        ClassicParseError::Refused(refusal) => analysis_refusal(&refusal),
        ClassicParseError::TooDeep { limit } => QueryError::refused(
            "R-query-stack-depth",
            format!("a native Lucene query nested deeper than {limit}"),
        ),
        ClassicParseError::Bound { rule, message } => QueryError::refused(rule, message),
    }
}

/// A Java exception and its causes.
pub(super) fn java_error(exception: &JavaException) -> QueryError {
    let error = QueryError::java(
        exception.class_name.clone(),
        exception
            .message_units()
            .map(|units| crate::query::model::values::JavaText::from_units(&units)),
    );
    match &exception.cause {
        Some(cause) => error.caused_by(java_error(cause)),
        None => error,
    }
}

/// An analysis froe refuses to decide.
pub(super) fn analysis_refusal(error: &AnalysisError) -> QueryError {
    match error {
        AnalysisError::Java(exception) => java_error(exception),
        AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason) => {
            QueryError::refused(unsupported_rule(reason), reason.clone())
        }
    }
}

/// A `NullPointerException`, whose message the image's helpful messages
/// would spell out; no caller shows it. Its callers are a spellcheck or
/// suggest request made into a query, which needs a reader; a native
/// restriction without a value, which is always EQUAL; and `tokenize`'s
/// `null`, which only an `IOException` thrown while streaming gives — and
/// no analyzer an Oak definition can build throws one there
/// (`tests/fixtures/lucene-query-analyzer-failures/README.md`).
fn null_pointer() -> QueryError {
    QueryError::new(NULL_POINTER_EXCEPTION, "")
}

/// `BooleanQuery.TooManyClauses`.
fn too_many_clauses(settings: &Settings) -> QueryError {
    QueryError::new(
        "org.apache.lucene.search.BooleanQuery$TooManyClauses",
        format!("maxClauseCount is set to {}", settings.boolean_clause_limit),
    )
}

/// `BooleanQuery.add(query, occur)` under the clause limit.
fn add_clause(
    clauses: &mut Vec<(Query, Occur)>,
    query: Query,
    occur: Occur,
    settings: &Settings,
) -> Result<(), QueryError> {
    if clauses.len() >= settings.boolean_clause_limit {
        return Err(too_many_clauses(settings));
    }
    clauses.push((query, occur));
    Ok(())
}

/// `new Term(field, text)`: UTF-8, a lone surrogate as U+FFFD.
fn term(field: impl Into<JavaText>, units: &[u16]) -> Term {
    Term {
        field: field.into(),
        bytes: String::from_utf16_lossy(units).into_bytes(),
    }
}

/// `new TermQuery(term)`.
const fn term_query(term: Term) -> Query {
    Query::Term { term, boost: 1.0 }
}

/// `TermFactory.newPathTerm(path)`: `/` prefixed to a relative path.
fn path_term(path: &[u16]) -> Term {
    if path != [u16::from(b'/')] && path.first() != Some(&u16::from(b'/')) {
        let mut prefixed = vec![u16::from(b'/')];
        prefixed.extend_from_slice(path);
        return term(PATH, &prefixed);
    }
    term(PATH, path)
}

/// `getFullTextQuery(ft, analyzer, reader)`: a `CONTAINS` is its base; an
/// `OR` the `SHOULD` clauses of its children; an `AND` their `MUST`
/// clauses, a child of one `MUST_NOT` clause adding that clause itself; a
/// term `visitTerm`.
fn full_text_query(
    expression: &FullTextExpression,
    request: &Request<'_, '_, '_>,
) -> Result<Query, QueryError> {
    let settings = request.settings;
    match expression {
        FullTextExpression::Contains { base, .. } => full_text_query(base, request),
        FullTextExpression::Or(list) => {
            let mut clauses = Vec::new();
            for child in list {
                let query = full_text_query(child, request)?;
                add_clause(&mut clauses, query, Occur::Should, settings)?;
            }
            Ok(boolean(clauses))
        }
        FullTextExpression::And(list) => {
            let mut clauses = Vec::new();
            for child in list {
                let (query, occur) = match full_text_query(child, request)? {
                    Query::Boolean { mut clauses, .. }
                        if clauses.len() == 1 && clauses[0].1 == Occur::MustNot =>
                    {
                        clauses.remove(0)
                    }
                    query => (query, Occur::Must),
                };
                add_clause(&mut clauses, query, occur, settings)?;
            }
            Ok(boolean(clauses))
        }
        FullTextExpression::Term {
            property,
            text,
            not,
            boost,
            ..
        } => {
            // `visitTerm`: a relative property searches its last element.
            let field = property.as_ref().map(|name| {
                let units = name.units();
                match units.iter().rposition(|&unit| unit == u16::from(b'/')) {
                    Some(slash) => JavaText::from_units(&units[slash + 1..]),
                    None => name.clone(),
                }
            });
            let mut query = token_to_query(&text.units(), field.as_ref(), request)?;
            if let Some(boost) = boost {
                let value = parse_float(boost).map_err(|error| {
                    QueryError::java(
                        NumberFormatError::CLASS_NAME,
                        error.message_units().map(JavaText::from_units),
                    )
                })?;
                set_boost(&mut query, value);
            }
            if *not {
                let mut clauses = Vec::new();
                add_clause(&mut clauses, query, Occur::MustNot, settings)?;
                return Ok(boolean(clauses));
            }
            Ok(query)
        }
    }
}

/// `Query.setBoost(value)` on what `tokenToQuery` builds.
fn set_boost(query: &mut Query, value: f32) {
    match query {
        Query::Term { boost, .. }
        | Query::Wildcard { boost, .. }
        | Query::Boolean { boost, .. }
        | Query::Phrase { boost, .. } => *boost = value,
        // `tokenToQuery` builds nothing else.
        _ => {}
    }
}

/// `tokenToQuery(text, fieldName, analyzer, reader)`: no token is an
/// empty `BooleanQuery`; one a `WildcardQuery` when it holds `*` or `?`,
/// else a `TermQuery`; several the `MUST` clauses of the same when any
/// holds a wildcard, else a `PhraseQuery`.
fn token_to_query(
    text: &[u16],
    field: Option<&JavaText>,
    request: &Request<'_, '_, '_>,
) -> Result<Query, QueryError> {
    // `newFulltextTerm(token, field)`.
    let field = match field {
        Some(field) if *field != "*" => field.clone(),
        _ => JavaText::from(FULLTEXT),
    };
    let field = &field;
    let tokens = tokenize(text, request.analyzer)?.ok_or_else(null_pointer)?;
    let wild = |token: &[u16]| token.iter().any(|unit| WILDCARDS.contains(unit));
    let single = |token: &[u16]| {
        if wild(token) {
            Query::Wildcard {
                term: term(field, token),
                boost: 1.0,
            }
        } else {
            term_query(term(field, token))
        }
    };
    match tokens.as_slice() {
        [] => Ok(boolean(Vec::new())),
        [token] => Ok(single(token)),
        _ if tokens.iter().any(|token| wild(token)) => {
            let mut clauses = Vec::new();
            for token in &tokens {
                add_clause(&mut clauses, single(token), Occur::Must, request.settings)?;
            }
            Ok(boolean(clauses))
        }
        _ => Ok(Query::Phrase {
            terms: tokens.iter().map(|token| term(field, token)).collect(),
            positions: (0..).take(tokens.len()).collect(),
            slop: 0,
            boost: 1.0,
        }),
    }
}

/// `tokenize(text, analyzer)` over `:fulltext`: each token, with the `*`
/// and `?` between it and the previous one merged in front of it and
/// joined to the token before; the wildcards after the last token
/// appended to it. `None` is Java's `null`: an `IOException` the stream
/// threw (logged).
///
/// The stream's failure surfaces where Java meets it: opening or
/// resetting it before any token, `incrementToken` after the tokens it
/// produced, `end()` after the tail is read; `close()` runs in the
/// `finally`, where an `IOException` is ignored and anything else
/// replaces what was in flight.
///
/// # Errors
///
/// What else the stream throws, a refusal, and `text.charAt(i)`'s
/// `StringIndexOutOfBoundsException` (`Index i out of bounds for length
/// n`, `docs/clean-room/spec-java-string-character.md`) for an offset
/// outside the text.
fn tokenize(units: &[u16], analyzer: &Analyzer) -> Result<Option<Vec<Vec<u16>>>, QueryError> {
    tokenize_stream(units, &analyzer.tokens_units(FULLTEXT, units))
}

/// [`tokenize`] over the stream the analyzer gave for `units`.
///
/// # Errors
///
/// As [`tokenize`].
pub(super) fn tokenize_stream(
    units: &[u16],
    stream: &TokenStreamResult,
) -> Result<Option<Vec<Vec<u16>>>, QueryError> {
    let failure = stream.failure.as_ref();
    let stage = stream.failure_stage;
    // `close()` in the `finally`: an exception other than an
    // `IOException` replaces the outcome.
    if let Some(failure) = failure
        && stage == StreamStage::Close
        && !is_io_failure(failure)
    {
        return Err(analysis_refusal(failure));
    }
    let thrown = |failure: &AnalysisError| {
        if is_io_failure(failure) {
            Ok(None)
        } else {
            Err(analysis_refusal(failure))
        }
    };
    if let Some(failure) = failure
        && matches!(stage, StreamStage::Open | StreamStage::Reset)
    {
        return thrown(failure);
    }
    let length = i64::try_from(units.len()).unwrap_or(i64::MAX);
    let unit_at = |index: i64| -> Result<u16, QueryError> {
        usize::try_from(index)
            .ok()
            .and_then(|at| units.get(at).copied())
            .ok_or_else(|| {
                QueryError::new(
                    STRING_INDEX_OUT_OF_BOUNDS,
                    format!("Index {index} out of bounds for length {length}"),
                )
            })
    };
    let mut tokens = Vec::new();
    let mut position: i64 = 0;
    let mut wildcard = false;
    let mut token: Vec<u16> = Vec::new();
    for produced in &stream.tokens {
        let start = i64::from(produced.start_offset);
        let mut index = position;
        while index < start {
            let unit = unit_at(index)?;
            if WILDCARDS.contains(&unit) {
                token.push(unit);
                wildcard = true;
            }
            index += 1;
        }
        position = i64::from(produced.end_offset);
        if wildcard {
            token.extend_from_slice(&produced.term_utf16);
            wildcard = false;
        } else {
            if !token.is_empty() {
                tokens.push(std::mem::take(&mut token));
            }
            token.clone_from(&produced.term_utf16);
        }
    }
    if let Some(failure) = failure
        && stage == StreamStage::IncrementToken
    {
        return thrown(failure);
    }
    let mut index = position;
    while index < length {
        let unit = unit_at(index)?;
        if WILDCARDS.contains(&unit) {
            token.push(unit);
        }
        index += 1;
    }
    if !token.is_empty() {
        tokens.push(token);
    }
    if let Some(failure) = failure
        && stage == StreamStage::End
    {
        return thrown(failure);
    }
    Ok(Some(tokens))
}

/// Whether a stream's failure is an `IOException`.
fn is_io_failure(failure: &AnalysisError) -> bool {
    matches!(failure, AnalysisError::Java(exception) if exception.is_io_exception())
}

/// `tokenizeAndPoll(token, analyzer)`: the first token, or the text when
/// there is none.
fn tokenize_and_poll(
    token: Option<Vec<u16>>,
    analyzer: &Analyzer,
) -> Result<Option<Vec<u16>>, QueryError> {
    let Some(token) = token else {
        return Ok(None);
    };
    let tokens = tokenize(&token, analyzer)?.ok_or_else(null_pointer)?;
    Ok(Some(tokens.into_iter().next().unwrap_or(token)))
}

/// `value.getValue(Type.STRING)` as UTF-16, the restriction's exact units
/// where it carries them.
fn string_units(
    value: &PropertyValue,
    units: Option<&[u16]>,
    binaries: &dyn BinaryContent,
) -> Result<Vec<u16>, QueryError> {
    if let Some(units) = units
        && value.property_type == PropertyType::String
        && !value.is_array
    {
        return Ok(units.to_vec());
    }
    match value
        .value_as(PropertyType::String, Origin::Memory, binaries)
        .map_err(ValueError::into_query_error)?
    {
        Value::String(text) => Ok(text.units().into_owned()),
        // Never: a STRING conversion is a string.
        _ => Err(null_pointer()),
    }
}

/// `addNonFullTextConstraints(qs, filter, reader, analyzer, definition)`.
/// `oak.luceneUsePath` is unset in the image, so a descendant or child
/// restriction adds nothing.
fn non_full_text_constraints(
    request: &Request<'_, '_, '_>,
    qs: &mut Vec<Query>,
) -> Result<(), QueryError> {
    let filter = request.filter;
    let settings = request.settings;
    if !filter.matches_all_types {
        // `addNodeTypeConstraints`. `AggregateIndex` always matches every
        // type, so only a direct caller reaches it.
        let mut clauses = Vec::new();
        for name in filter.primary_types.iter() {
            let query = term_query(term(
                "jcr:primaryType",
                &name.encode_utf16().collect::<Vec<_>>(),
            ));
            add_clause(&mut clauses, query, Occur::Should, settings)?;
        }
        for name in filter.mixin_types.iter() {
            let query = term_query(term(
                "jcr:mixinTypes",
                &name.encode_utf16().collect::<Vec<_>>(),
            ));
            add_clause(&mut clauses, query, Occur::Should, settings)?;
        }
        qs.push(boolean(clauses));
    }
    let path = filter.path.units();
    match filter.path_restriction {
        PathRestriction::Exact => qs.push(term_query(path_term(&path))),
        PathRestriction::Parent if filter.path == "/" => {
            qs.push(term_query(term(PATH, &[u16::from(b'/'); 3])));
        }
        PathRestriction::Parent => {
            let parent = filter_parent_path(&filter.path).units().into_owned();
            qs.push(term_query(path_term(&parent)));
        }
        PathRestriction::AllChildren
        | PathRestriction::DirectChildren
        | PathRestriction::NoRestriction => {}
    }
    // `getApplicableIndexingRule(NT_BASE)`: the first rule registered
    // under `nt:base`.
    let rule = request
        .definition
        .rules
        .rules
        .iter()
        .find(|rule| rule.registers_under("nt:base"));
    for restriction in filter.property_restrictions.values() {
        property_constraint(restriction, rule, request, qs)?;
    }
    Ok(())
}

/// One restriction of `addNonFullTextConstraints`.
fn property_constraint(
    restriction: &PropertyRestriction,
    rule: Option<&IndexingRule>,
    request: &Request<'_, '_, '_>,
    qs: &mut Vec<Query>,
) -> Result<(), QueryError> {
    if restriction.first.is_none() && restriction.last.is_none() {
        return Ok(());
    }
    if is_excluded_property(restriction, rule)? {
        return Ok(());
    }
    // Not excluded: a name the rule defines, which holds no unpaired
    // surrogate.
    let name = restriction.property_name.lossy();
    if SKIPPED.contains(&name) {
        return Ok(());
    }
    let units = restriction.value_units.as_deref();
    let binaries = request.binaries;
    if NOT_TOKENIZED.contains(&name) {
        let first = restriction
            .first
            .as_ref()
            .ok_or_else(|| QueryError::new(NULL_POINTER_EXCEPTION, NULL_FIRST_TEXT))?;
        qs.push(term_query(term(
            name,
            &string_units(first, units, binaries)?,
        )));
        return Ok(());
    }
    // `getValue(STRING).replace("\\", "")`.
    let read = |value: Option<&PropertyValue>| -> Result<Option<Vec<u16>>, QueryError> {
        value
            .map(|value| {
                let mut text = string_units(value, units, binaries)?;
                text.retain(|unit| *unit != u16::from(b'\\'));
                Ok(text)
            })
            .transpose()
    };
    let first = read(restriction.first.as_ref())?;
    let last = read(restriction.last.as_ref())?;
    if restriction.is_like {
        // Never a prefix query: Oak's guard compares an index with the
        // length (OAK-9881).
        let mut pattern = first.ok_or_else(null_pointer)?;
        for unit in &mut pattern {
            if *unit == u16::from(b'%') {
                *unit = u16::from(b'*');
            } else if *unit == u16::from(b'_') {
                *unit = u16::from(b'?');
            }
        }
        let term = if name == JCR_PATH {
            path_term(&pattern)
        } else {
            term(name, &pattern)
        };
        qs.push(Query::Wildcard { term, boost: 1.0 });
        return Ok(());
    }
    if let Some(value) = first.as_ref().filter(|first| {
        Some(*first) == last.as_ref() && restriction.first_including && restriction.last_including
    }) {
        if name == JCR_PATH {
            qs.push(term_query(path_term(value)));
        } else if name == "*" {
            qs.push(reference_constraint(value, request)?);
        } else {
            let tokens = tokenize(value, request.analyzer)?.ok_or_else(null_pointer)?;
            for token in tokens {
                qs.push(term_query(term(name, &token)));
            }
        }
        return Ok(());
    }
    let first = tokenize_and_poll(first, request.analyzer)?;
    let last = tokenize_and_poll(last, request.analyzer)?;
    let bytes =
        |units: Option<Vec<u16>>| units.map(|units| String::from_utf16_lossy(&units).into_bytes());
    qs.push(Query::TermRange {
        field: name.into(),
        lower: bytes(first),
        upper: bytes(last),
        include_lower: restriction.first_including,
        include_upper: restriction.last_including,
        boost: 1.0,
    });
    Ok(())
}

/// `isExcludedProperty(pr, rule)`: a relative name; a name the rule has
/// no `index` definition for; a value type the rule's
/// `includePropertyTypes` does not name — which, unset, excludes every
/// type (`propertyTypes < 0`).
fn is_excluded_property(
    restriction: &PropertyRestriction,
    rule: Option<&IndexingRule>,
) -> Result<bool, QueryError> {
    if restriction.property_name.lossy().contains('/') {
        return Ok(true);
    }
    let rule = rule.ok_or_else(null_pointer)?;
    // No definition names a property with an unpaired surrogate.
    let Some(name) = restriction.property_name.as_str() else {
        return Ok(true);
    };
    let definition = rule
        .config_of(name)
        .map_err(|error| super::index_failure(&error, name))?;
    if !definition.is_some_and(|definition| definition.index) {
        return Ok(true);
    }
    let value = restriction
        .first
        .as_ref()
        .or(restriction.last.as_ref())
        .or_else(|| restriction.list.as_ref().and_then(|list| list.first()));
    let Some(value) = value else {
        return Ok(false);
    };
    // `getSupportedTypes(config, includePropertyTypes, TYPES_ALLOW_ALL)`:
    // froe keeps no names for `-1`.
    if rule.include_property_types.is_empty() {
        return Ok(true);
    }
    let mut types = 0_i32;
    for name in &rule.include_property_types {
        if let Some(tag) = type_tag_of_name(name) {
            types |= 1 << tag;
        }
    }
    Ok(types & (1 << type_tag(value.property_type)) == 0)
}

/// `PropertyType.valueFromName`: `None` for a name it rejects.
fn type_tag_of_name(name: &str) -> Option<i32> {
    Some(match name {
        "undefined" => 0,
        "String" => 1,
        "Binary" => 2,
        "Long" => 3,
        "Double" => 4,
        "Date" => 5,
        "Boolean" => 6,
        "Name" => 7,
        "Path" => 8,
        "Reference" => 9,
        "WeakReference" => 10,
        "URI" => 11,
        "Decimal" => 12,
        _ => return None,
    })
}

/// `Type.tag()`.
const fn type_tag(property_type: PropertyType) -> i32 {
    match property_type {
        PropertyType::String => 1,
        PropertyType::Binary => 2,
        PropertyType::Long => 3,
        PropertyType::Double => 4,
        PropertyType::Date => 5,
        PropertyType::Boolean => 6,
        PropertyType::Name => 7,
        PropertyType::Path => 8,
        PropertyType::Reference => 9,
        PropertyType::WeakReference => 10,
        PropertyType::Uri => 11,
        PropertyType::Decimal => 12,
    }
}

/// `addReferenceConstraint(uuid, qs, reader)`: `*:<uuid>` for the plan
/// text; else a `SHOULD` term per indexed field, in
/// `MultiFields.getIndexedFields`' `HashSet` order.
fn reference_constraint(uuid: &[u16], request: &Request<'_, '_, '_>) -> Result<Query, QueryError> {
    let reader = match request.reader {
        Reader::Plan => return Ok(term_query(term("*", uuid))),
        Reader::Empty => return Ok(boolean(Vec::new())),
        Reader::Open(reader) => reader,
    };
    let fields =
        reader
            .indexed_fields()
            .map_err(|error| match super::super::search_exception(&error) {
                refused if refused.refusal.is_some() => refused,
                _ => unreadable(&error),
            })?;
    let mut clauses = Vec::new();
    for field in fields.iter() {
        add_clause(
            &mut clauses,
            term_query(term(field, uuid)),
            Occur::Should,
            request.settings,
        )?;
    }
    Ok(boolean(clauses))
}
