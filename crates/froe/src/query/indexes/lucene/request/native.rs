//! `native('lucene', …)` as a `LuceneFeature` (QI §6.7): the classic
//! parser's query, which `getLuceneRequest` adds in place of the
//! non-full-text constraints ([`super::FunctionQuery`]).
//!
//! Task 1364 `answer-native-queries` of plan 0013 ports the last branch
//! of oak-lucene 1.90.0's `LucenePropertyIndex.getLuceneRequest`
//! (Apache-2.0, read at the `jackrabbit-oak-1.90.0` tag):
//!
//! ```java
//! if (pr != null) {
//!     String query = String.valueOf(pr.first.getValue(pr.first.getType()));
//!     QueryParser queryParser = new QueryParser(VERSION, "", analyzer);
//!     if (query.startsWith("mlt?")) { … }
//!     else if (query.startsWith("spellcheck?")) { … }
//!     else if (query.startsWith("suggest?")) { … }
//!     else {
//!         try { qs.add(queryParser.parse(query)); }
//!         catch (ParseException e) { throw new RuntimeException(e); }
//!     }
//! } else if (planResult.evaluateNonFullTextConstraints()) {
//!     addNonFullTextConstraints(qs, plan, reader);
//! }
//! ```
//!
//! **Combination.** The full-text constraint's query is already in `qs`
//! when the native query is added, so the two are the `MUST` clauses of
//! `performAdditionalWraps`; the property, path and node-type conditions
//! are not added at all (they sit in the `else`) and are left to the
//! query engine. [`super::lucene_request`] does this; the feature only
//! supplies the parsed query.
//!
//! **Failures.** A parse failure is thrown the same way with or without a
//! reader. During execution `loadDocs` catches every `Exception`, so the
//! cursor turns the error into no rows (task 1357); in `EXPLAIN`
//! (`getFulltextRequestString` with a `null` reader) it propagates and the
//! statement fails.
//!
//! **No `first`.** A function restriction without a `first` value — only
//! a join's `restrictProperty(name, EQUAL, null)` for a row whose joined
//! property is absent makes one, at execution (QE §8.2) — throws
//! `pr.first.getType()`'s `NullPointerException` before any prefix test.
//! The planner reads `first` too (`getNativeFunctionPlanBuilder`), but at
//! prepare time the join gives `KNOWN_VALUE`, so only execution reaches
//! here, where `loadDocs` catches the exception: the selector gets no rows
//! for that join row. Its helpful message is never shown, so the port
//! carries the crate's marker rather than the JVM's text.
//!
//! **A BINARY value.** `getValue(BINARY)` is a `Blob`, and its text is the
//! blob's `toString()` (task 1365, read from the image's jars): a
//! `StringBasedBlob` (a literal or a string cast to BINARY) gives the
//! string itself; a `SegmentBlob` gives its record id,
//! `String.format("%s.%08x", segmentId, recordNumber)` (`RecordId`). A
//! stored inline binary (a join's value) has its own record id. A BINARY
//! bind value made from text (`ValueFactory.createValue(text, BINARY)`,
//! what `froe query --bind NAME=Binary:TEXT` binds,
//! [`BinaryReference::Bytes`]) is a `StringBasedBlob` too: its text is
//! the string (probed, task 1375). Only a binary the caller first wrote
//! to the session's segment store (`createBinary(InputStream)`,
//! [`BinaryReference::Created`], which froe never makes itself) lands in a
//! fresh segment whose id is random; per the plan's thread-race policy
//! (one real Oak outcome), froe uses [`BOUND_BINARY_RECORD_ID`], a record
//! id Oak could have produced for that write. The id parses on the default
//! field `""`, which no Oak document has, so it matches nothing; its
//! EXPLAIN text is the parsed id.

use crate::content::BinaryValue;
use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::analysis::custom::{AnalysisError, JavaException, unsupported_rule};
use crate::index::lucene::search::api::{LeafReaderView, Query, Term};
use crate::index::lucene::search::text::classic_parser::{
    ClassicParseError, ParserLimits, parse_units,
};
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{IndexPlan, QueryContext};
use crate::query::model::values::{BinaryReference, PropertyValue, Value};

/// The prefixes `getLuceneRequest` answers with another branch (QI §6.1):
/// similar, spellcheck and suggest.
const OTHER_PREFIXES: [&str; 3] = ["mlt?", "spellcheck?", "suggest?"];

/// The refusal of a parse nested past `native_nesting_limit`.
const STACK_DEPTH: &str = "R-query-stack-depth";

/// The record id froe gives a BINARY bind value (module docs, *A BINARY
/// value*): the first record (number 0) of a data segment whose id has
/// the version-4 and data-segment bits `SegmentTracker` sets on random bits.
pub(crate) const BOUND_BINARY_RECORD_ID: &str = "5f1a8c3e-92d4-4b67-a0e5-7c39d2b4f816.00000000";

/// What the function restriction holds, as `getLuceneRequest` reads it.
enum Request {
    /// `pr.first` is `null`: the `NullPointerException`.
    NoFirst,
    /// `String.valueOf(pr.first.getValue(pr.first.getType()))` as UTF-16
    /// units, when it is a native query (no other branch's prefix).
    Text(Vec<u16>),
    /// A value whose Java text froe cannot reproduce: an array, or a
    /// binary held in an external blob store (whose record id froe does
    /// not keep).
    Opaque,
}

/// The native-query feature of one Lucene definition: its function name
/// and its analyzer.
pub(crate) struct Native {
    /// `getFunctionName()` (`"native*" + functionName`), `None` when
    /// `hasFunctionDefined()` is false.
    function_name: Option<String>,
    /// `defn.getAnalyzer()`, the definition's analyzer with its
    /// `maxFieldLength` cap and custom default, as `similar` builds it.
    analyzer: Analyzer,
}

impl Native {
    /// The feature of a definition whose `getFunctionName()` is
    /// `function_name` and whose `getAnalyzer()` is `analyzer`.
    pub(crate) fn new(function_name: Option<String>, analyzer: Analyzer) -> Self {
        Self {
            function_name,
            analyzer,
        }
    }

    /// The function restriction's value when the native branch answers
    /// it; `None` without the restriction, or when another branch does.
    fn request(&self, filter: &Filter) -> Option<Request> {
        let name = self.function_name.as_ref()?;
        let restriction = filter.property_restriction(name)?;
        if restriction.first.is_none() {
            return Some(Request::NoFirst);
        }
        let units: Vec<u16> = match filter.native_value(name) {
            // The exact units where the value holds a lone surrogate.
            Some(text) => restriction
                .value_units
                .clone()
                .unwrap_or_else(|| text.units().into_owned()),
            None => match restriction.first.as_ref().and_then(blob_text) {
                Some(text) => text.encode_utf16().collect(),
                None => return Some(Request::Opaque),
            },
        };
        let text = String::from_utf16_lossy(&units);
        if OTHER_PREFIXES.iter().any(|prefix| text.starts_with(prefix)) {
            return None;
        }
        Some(Request::Text(units))
    }
}

/// `Blob.toString()` of a single BINARY value (module docs, *A BINARY
/// value*); `None` for an array and for a binary held in an external blob
/// store.
fn blob_text(value: &PropertyValue) -> Option<String> {
    if value.is_array {
        return None;
    }
    match value.values.as_slice() {
        [Value::Binary(BinaryReference::Bytes(bytes))] => {
            Some(String::from_utf8_lossy(bytes).into_owned())
        }
        [Value::Binary(BinaryReference::Created(_))] => Some(BOUND_BINARY_RECORD_ID.to_owned()),
        [
            Value::Binary(BinaryReference::Stored(BinaryValue::Inline {
                record_identifier, ..
            })),
        ] => Some(record_identifier.to_string()),
        _ => None,
    }
}

impl LuceneFeature for Native {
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
        let units = match request {
            Request::NoFirst => return Err(java_error(&JavaException::null_pointer())),
            Request::Text(units) => units,
            Request::Opaque => {
                return match leaves {
                    // An array's `toString()` or an external blob's record
                    // id parses on the default field `""`, which no Oak
                    // document has: the query matches nothing.
                    Some(_) => Ok(Some(Query::Term {
                        term: Term {
                            field: crate::java_text::JavaText::new(),
                            bytes: Vec::new(),
                        },
                        boost: 1.0,
                    })),
                    // Its EXPLAIN text needs that text, which froe does
                    // not keep (owner: task 1375).
                    None => Err(QueryError::not_built("1375")),
                };
            }
        };
        let limits = ParserLimits {
            nesting_depth: cx.settings.native_nesting_limit,
            max_clause_count: cx.settings.boolean_clause_limit,
        };
        parse_units(&units, &self.analyzer, limits)
            .map(Some)
            .map_err(parse_error)
    }
}

/// What escapes `QueryParser.parse` (with Oak's rethrow), as the query
/// reports it, or froe's refusal.
fn parse_error(error: ClassicParseError) -> QueryError {
    match error {
        ClassicParseError::Java(exception)
        | ClassicParseError::Refused(AnalysisError::Java(exception)) => java_error(&exception),
        ClassicParseError::Refused(
            AnalysisError::Unsupported(reason) | AnalysisError::Undecidable(_, reason),
        ) => QueryError::refused(unsupported_rule(&reason), reason),
        ClassicParseError::TooDeep { limit } => QueryError::refused(
            STACK_DEPTH,
            format!("a native Lucene query nested deeper than {limit}"),
        ),
        ClassicParseError::Bound { rule, message } => QueryError::refused(rule, message),
    }
}

/// A Java exception and its causes as a [`QueryError`] chain.
///
/// A `null` message is kept ([`QueryError::null_message`]). UTF-16 (owner:
/// the UTF-16 model follow-up): a lone surrogate becomes U+FFFD, as
/// `QueryError.message` is a `String`.
fn java_error(exception: &JavaException) -> QueryError {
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

#[cfg(test)]
mod tests {
    //! QI §8.5 #15 (N1: a native query and a malformed one) and #16 (X1:
    //! the EXPLAIN text of native, similar, spellcheck and suggest
    //! functions), through `getLuceneRequest` (`lucene_request`) with this
    //! feature as its function. The parse texts are the image's own
    //! (`tests/fixtures/lucene-classic-query-parser/vectors.tsv`, task
    //! 1351); the hits are searched over the scoring index of
    //! `search::scoring`, whose `full:title` holds each document's text.

    use std::fmt::Write as _;

    use super::Native;
    use crate::content::node::NodeState;
    use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
    use crate::index::lucene::search::api::{LeafReaderView, Query, Term};
    use crate::index::lucene::search::reader::segment::MemoryDirectory;
    use crate::index::lucene::search::reader::view::{IndexReaderView, LeafView};
    use crate::index::lucene::search::scoring::searcher::IndexSearcher;
    use crate::index::lucene::search::text::classic_parser::{ParserLimits, parse_units};
    use crate::index::lucene::search::text::query_text::query_to_string;
    use crate::java_hash::GenericJavaHashSet;
    use crate::query::QueryError;
    use crate::query::indexes::lucene::LuceneFeature;
    use crate::query::indexes::lucene::request::{
        Features, RequestInput, RequestPlan, RequestProperty, RequestReader, lucene_request,
    };
    use crate::query::indexes::property::test_support::filter;
    use crate::query::model::ast::Operator;
    use crate::query::model::filter::{Filter, PathRestriction};
    use crate::query::model::index_api::{IndexPlan, NodeTypeInfo, QueryContext};
    use crate::query::model::settings::Settings;
    use crate::query::model::values::conversion::NO_STORE;
    use crate::query::model::values::{BinaryReference, PropertyType, PropertyValue, Value};
    use crate::writer::content_edit::fixture::{self, Node};

    /// `getFunctionName()` of a full-text definition without a
    /// `functionName`.
    const FUNCTION: &str = "native*lucene";

    /// The image's oracle vectors of the classic parser.
    const VECTORS: &str =
        include_str!("../../../../../tests/fixtures/lucene-classic-query-parser/vectors.tsv");

    /// A plan result whose definition has the function and evaluates the
    /// non-full-text constraints, so that the path and property
    /// restrictions would add clauses were the function absent.
    struct Plan;

    impl RequestPlan for Plan {
        fn evaluate_non_full_text_constraints(&self) -> bool {
            true
        }
        fn evaluate_node_type_restriction(&self) -> bool {
            false
        }
        fn evaluate_node_name_restriction(&self) -> bool {
            true
        }
        fn evaluate_path_restrictions(&self) -> bool {
            true
        }
        fn primary_type_indexed(&self) -> bool {
            false
        }
        fn mixin_types_indexed(&self) -> bool {
            false
        }
        fn is_path_transformed(&self) -> bool {
            false
        }
        fn parent_path_segment(&self) -> &'static str {
            ""
        }
        fn parent_depth(&self) -> i32 {
            0
        }
        fn property_definition(&self, _restriction_name: &str) -> Option<&RequestProperty> {
            None
        }
        fn property_name<'name>(&'name self, restriction_name: &'name str) -> &'name str {
            restriction_name
        }
        fn ordered_properties(&self) -> &[RequestProperty] {
            &[]
        }
        fn function_name(&self) -> Option<&str> {
            Some(FUNCTION)
        }
    }

    /// No node types: the native query never asks.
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

    fn native() -> Native {
        Native::new(
            Some(FUNCTION.to_owned()),
            Analyzer::new(AnalyzerSettings::default()),
        )
    }

    fn string(text: &str) -> PropertyValue {
        PropertyValue::single(PropertyType::String, Value::String(text.into()))
    }

    /// `native('lucene', value)` on `/content` and below, with `status =
    /// 'a'` beside it.
    fn native_filter(value: Option<PropertyValue>) -> Filter {
        let mut filter = filter(PathRestriction::AllChildren, "/content");
        filter
            .restrict_property("status", Operator::Equal, Some(string("a")), None, NO_STORE)
            .expect("restricted");
        filter
            .restrict_property(FUNCTION, Operator::Equal, value, None, NO_STORE)
            .expect("restricted");
        filter
    }

    fn plan(value: Option<PropertyValue>) -> IndexPlan {
        IndexPlan::new("/oak:index/lucene".to_owned(), native_filter(value))
    }

    /// Runs `body` with a query context over an empty store.
    fn with_context(settings: &Settings, body: impl FnOnce(&QueryContext<'_>)) {
        let mut writer = fixture::writer();
        let root = fixture::write(&mut writer, &Node::typed("rep:root"));
        let segments = writer.finish().expect("the store");
        let cx = QueryContext {
            provider: &segments,
            root: NodeState::new(&segments, root),
            settings,
            node_types: &NoTypes,
            data_store: None,
        };
        body(&cx);
    }

    /// The scoring index of `search::scoring` (two segments, document 3
    /// deleted).
    fn scoring_directory() -> MemoryDirectory {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/lucene-scoring-index.txt");
        let text = std::fs::read_to_string(path).expect("the fixture");
        let mut directory = MemoryDirectory::default();
        for line in text.lines() {
            if line.starts_with('#') || line.is_empty() {
                continue;
            }
            let (name, hex) = line.split_once('\t').expect("name and bytes");
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).expect("hex"))
                .collect();
            directory.files.insert(name.to_owned(), bytes);
        }
        directory
    }

    /// `getLuceneRequest` for `plan` with `feature` as the function:
    /// planning (EXPLAIN) without `reader`, executing with it.
    fn request(
        plan: &IndexPlan,
        feature: &Native,
        full_text: Option<Query>,
        reader: Option<RequestReader<'_, '_>>,
        cx: &QueryContext<'_>,
    ) -> Result<Query, QueryError> {
        let features: [&dyn LuceneFeature; 1] = [feature];
        lucene_request(RequestInput {
            plan,
            plan_result: &Plan,
            full_text,
            function: &Features {
                features: &features,
                cx,
            },
            reader,
            binaries: NO_STORE,
            clause_limit: cx.settings.boolean_clause_limit,
        })
    }

    /// The oracle's `esc`: a backslash doubled, and controls, DEL and every
    /// surrogate as `\uXXXX`.
    fn esc(text: &str) -> String {
        let mut out = String::new();
        for unit in text.encode_utf16() {
            if unit == u16::from(b'\\') {
                out.push_str("\\\\");
            } else if unit < 0x20 || unit == 0x7f || (0xd800..0xe000).contains(&unit) {
                let _ = write!(out, "\\u{unit:04x}");
            } else {
                out.push(char::from_u32(u32::from(unit)).expect("not a surrogate"));
            }
        }
        out
    }

    /// The error chain as the oracle prints it: each link's `toString`,
    /// joined by ` | `.
    fn chain(error: &QueryError) -> String {
        let mut links = Vec::new();
        let mut link = Some(error);
        while let Some(error) = link {
            links.push(format!("{}: {}", error.java_class, error.message.lossy()));
            link = error.cause.as_deref();
        }
        esc(&links.join(" | "))
    }

    /// The image's answer for `input` under the default chain: `= text`
    /// or `! chain`.
    fn vector(input: &str) -> &'static str {
        let input = esc(input);
        VECTORS
            .lines()
            .find_map(|line| {
                let mut columns = line.splitn(4, '\t');
                (columns.next() == Some("default") && columns.next() == Some(input.as_str()))
                    .then(|| columns.next().expect("an answer"))
            })
            .unwrap_or_else(|| panic!("no vector for {input}"))
    }

    #[test]
    fn a_native_query_is_parsed_and_searched() {
        // QI §8.5 #15 (N1): `native('lucene', 'full\:title:fox')`, as the
        // image parses `full\:jcr\:title:fox`.
        assert_eq!(vector("full\\:jcr\\:title:fox"), "= full:jcr:title:fox");
        let settings = Settings::IMAGE;
        with_context(&settings, |cx| {
            let feature = native();
            let plan = plan(Some(string("full\\:title:fox")));
            assert!(feature.wants(&plan.filter));
            // EXPLAIN: the parsed query alone; the path and `status`
            // restrictions are left to the engine.
            let planned = request(&plan, &feature, None, None, cx).expect("a query");
            assert_eq!(query_to_string(&planned), "full:title:fox");
            // With a full-text constraint: both MUST, the full-text first.
            let full_text = Query::Term {
                term: Term {
                    field: ":fulltext".into(),
                    bytes: b"quick".to_vec(),
                },
                boost: 1.0,
            };
            let combined =
                request(&plan, &feature, Some(full_text.clone()), None, cx).expect("a query");
            assert_eq!(
                query_to_string(&combined),
                "+:fulltext:quick +full:title:fox"
            );
            // Executing: the documents whose text holds `fox`, but the
            // deleted 3.
            let directory = scoring_directory();
            let view = IndexReaderView::open(&directory)
                .expect("the index opens")
                .expect("a commit");
            let leaf_views: Vec<LeafView<'_>> = view.leaves().collect();
            let leaves: Vec<&dyn LeafReaderView> = leaf_views
                .iter()
                .map(|leaf| leaf as &dyn LeafReaderView)
                .collect();
            let reader = RequestReader {
                view: &view,
                leaves: &leaves,
            };
            let searcher = IndexSearcher::new(&view, settings.boolean_clause_limit);
            let hits = |query: &Query| {
                let mut docs: Vec<i32> = searcher
                    .search(query, None, 50)
                    .expect("a search")
                    .score_docs
                    .iter()
                    .map(|hit| hit.doc)
                    .collect();
                docs.sort_unstable();
                docs
            };
            let executed = request(&plan, &feature, None, Some(reader), cx).expect("a query");
            assert_eq!(executed, planned);
            assert_eq!(hits(&executed), [0, 1, 6, 7, 9, 10, 13]);
            let executed =
                request(&plan, &feature, Some(full_text), Some(reader), cx).expect("a query");
            assert_eq!(hits(&executed), [0, 1, 6, 7, 9, 13]);
        });
    }

    #[test]
    fn a_malformed_native_query_fails_as_the_image_does() {
        // QI §8.5 #15 (N1): `full:title:fox` is a syntax error. The same
        // exception is thrown with and without a reader: the cursor turns
        // it into no rows (`loadDocs` catches it) and EXPLAIN fails with it.
        let input = "full:title:fox";
        let expected = vector(input)
            .strip_prefix("! ")
            .expect("the image fails it");
        let settings = Settings::IMAGE;
        with_context(&settings, |cx| {
            let feature = native();
            let plan = plan(Some(string(input)));
            let explained = request(&plan, &feature, None, None, cx).expect_err("EXPLAIN fails");
            assert!(explained.refusal.is_none());
            assert_eq!(explained.java_class, "java.lang.RuntimeException");
            assert_eq!(chain(&explained), expected);
            let directory = scoring_directory();
            let view = IndexReaderView::open(&directory)
                .expect("the index opens")
                .expect("a commit");
            let reader = RequestReader {
                view: &view,
                leaves: &[],
            };
            let executed = request(&plan, &feature, None, Some(reader), cx).expect_err("no rows");
            assert_eq!(executed, explained);
        });
    }

    #[test]
    fn other_functions_explain_as_match_all() {
        // QI §8.5 #16 (X1): `similar`, `spellcheck` and `suggest` are not
        // native queries; with no reader nothing is added, and the plan
        // text is `*:*`. A native query shows its parsed text.
        let settings = Settings::IMAGE;
        with_context(&settings, |cx| {
            let feature = native();
            for value in [
                "mlt?mlt.fl=:path&mlt.mindf=0&stream.body=/content/a",
                "spellcheck?term=appel",
                "suggest?term=qu",
                "mlt?",
            ] {
                let plan = plan(Some(string(value)));
                assert!(!feature.wants(&plan.filter), "{value}");
                assert_eq!(feature.query(&plan, None, cx).expect("none"), None);
                let query = request(&plan, &feature, None, None, cx).expect("a query");
                assert_eq!(query_to_string(&query), "*:*", "{value}");
            }
            let plan = plan(Some(string("fox AND +jcr\\:title:dog")));
            let query = request(&plan, &feature, None, None, cx).expect("a query");
            assert_eq!(query_to_string(&query), "+fox +jcr:title:dog");
            // A definition without a function never serves the restriction.
            let unnamed = Native::new(None, Analyzer::new(AnalyzerSettings::default()));
            assert!(!unnamed.wants(&plan.filter));
        });
    }

    #[test]
    fn a_restriction_without_first_is_a_null_pointer_exception() {
        // A join's `EQUAL null` on the function property (QE §8.2): Oak's
        // `pr.first.getType()` throws before any prefix test.
        let settings = Settings::IMAGE;
        with_context(&settings, |cx| {
            let feature = native();
            let plan = plan(None);
            let restriction = plan
                .filter
                .property_restriction(FUNCTION)
                .expect("the restriction");
            assert!(restriction.first.is_none());
            assert!(feature.wants(&plan.filter));
            let error = feature.query(&plan, None, cx).expect_err("an NPE");
            assert_eq!(error.java_class, "java.lang.NullPointerException");
            assert!(error.refusal.is_none());
            let error = request(&plan, &feature, None, None, cx).expect_err("an NPE");
            assert_eq!(error.java_class, "java.lang.NullPointerException");
        });
    }

    #[test]
    fn a_binary_value_is_parsed_as_the_blob_text() {
        // `String.valueOf(blob)` (task 1365): a `StringBasedBlob` (a string
        // cast to BINARY, or a BINARY bind value made from text) is the
        // string; a binary the caller wrote to the segment store first is
        // the record id of its fresh segment (`BOUND_BINARY_RECORD_ID`),
        // both parsed on the default field `""`, as in EXPLAIN.
        let settings = Settings::IMAGE;
        with_context(&settings, |cx| {
            let feature = native();
            let limits = ParserLimits {
                nesting_depth: settings.native_nesting_limit,
                max_clause_count: settings.boolean_clause_limit,
            };
            for (reference, text) in [
                (BinaryReference::Bytes(b"fox".to_vec()), "fox"),
                (
                    BinaryReference::Created(b"fox".to_vec()),
                    super::BOUND_BINARY_RECORD_ID,
                ),
            ] {
                let value = PropertyValue::single(PropertyType::Binary, Value::Binary(reference));
                let plan = plan(Some(value));
                assert!(feature.wants(&plan.filter));
                let units: Vec<u16> = text.encode_utf16().collect();
                let expected = parse_units(&units, &feature.analyzer, limits).expect("parses");
                let leaves: [&dyn LeafReaderView; 0] = [];
                let executed = feature
                    .query(&plan, Some(&leaves), cx)
                    .expect("a query")
                    .expect("some");
                assert_eq!(executed, expected, "{text}");
                let explained = feature
                    .query(&plan, None, cx)
                    .expect("a query")
                    .expect("some");
                assert_eq!(explained, expected, "{text}");
            }
        });
    }

    #[test]
    fn a_cast_binary_with_another_branch_s_prefix_is_that_branch_s() {
        // `CAST('mlt?…' AS BINARY)`: the `StringBasedBlob`'s `toString()`
        // starts with `mlt?`, so the similarity branch answers it, not the
        // parser; a written binary's record id never has a prefix.
        let feature = native();
        for prefix in super::OTHER_PREFIXES {
            let text = format!("{prefix}stream.body=fox&mlt.fl=:fulltext");
            let cast = plan(Some(PropertyValue::single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Bytes(text.clone().into_bytes())),
            )));
            assert!(!feature.wants(&cast.filter), "{prefix}");
            assert_eq!(
                cast.filter
                    .native_value(FUNCTION)
                    .as_ref()
                    .map(crate::java_text::JavaText::lossy),
                Some(text.as_str())
            );
            let bound = plan(Some(PropertyValue::single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Created(text.into_bytes())),
            )));
            assert!(feature.wants(&bound.filter), "{prefix}");
        }
    }

    #[test]
    fn the_settings_bound_the_parse() {
        // `native_nesting_limit` refuses a deeper nesting by name; the
        // clause limit is `BooleanQuery.maxClauseCount`.
        let settings = Settings {
            native_nesting_limit: 3,
            boolean_clause_limit: 2,
            ..Settings::IMAGE
        };
        with_context(&settings, |cx| {
            let feature = native();
            let error = feature
                .query(&plan(Some(string("((((a))))"))), None, cx)
                .expect_err("refused");
            assert_eq!(error.refusal, Some("R-query-stack-depth"));
            assert!(
                feature
                    .query(&plan(Some(string("((a))"))), None, cx)
                    .is_ok()
            );
            let error = feature
                .query(&plan(Some(string("a b c"))), None, cx)
                .expect_err("too many clauses");
            assert!(error.refusal.is_none());
            assert_eq!(error.java_class, "java.lang.RuntimeException");
            let cause = error.cause.as_deref().expect("the ParseException");
            assert_eq!(
                cause.message,
                "Cannot parse 'a b c': too many boolean clauses"
            );
            let cause = cause.cause.as_deref().expect("TooManyClauses");
            assert_eq!(
                (cause.java_class.as_str(), cause.message.lossy()),
                (
                    "org.apache.lucene.search.BooleanQuery$TooManyClauses",
                    "maxClauseCount is set to 2"
                )
            );
        });
    }
}
