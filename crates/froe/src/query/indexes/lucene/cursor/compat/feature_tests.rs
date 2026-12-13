//! The cases task 1358 refused: excerpts, the similarity, spellcheck and
//! suggest requests against a live reader, binary native values, an
//! analyzer offset past the text, and the definition's constructor.
//!
//! The excerpt vectors and the two `NullPointerException` texts are what
//! `crates/froe-cli/tests/interop/judge/CompatVectors.java` prints inside
//! the pinned image (oak-lucene 1.90.0's bundle, Lucene 4.7.2's
//! `Highlighter`, JVM 21.0.10 linux/amd64), configured as `LuceneIndex`
//! configures its highlighter.

use super::request::{
    NULL_RULE_TEXT, Reader, Request, is_excluded_property, lucene_request, tokenize_stream,
};
use super::tests::{OLD, committed, context, filter, plan_of};
use super::{AggregateLuceneIndex, definition_node};
use crate::content::property::PropertyType as ContentType;
use crate::index::lucene::INDEX_DATA_CHILD_NAME;
use crate::index::lucene::analysis::custom::StreamStage;
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings, Token, TokenStreamResult};
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::search::api::{LeafReaderView, Occur, Query, Term};
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::multi_term::scoring_rewrite;
use crate::index::lucene::search::text::fallback_highlight::best_fragments;
use crate::index::lucene::search::text::query_text::query_to_string;
use crate::query::QueryError;
use crate::query::indexes::lucene::auxiliary::similar::{
    definition_analyzer, more_like_this_query,
};
use crate::query::indexes::lucene::auxiliary::spellcheck::NULL_TERM_TEXT;
use crate::query::indexes::lucene::planner::index_node_of_any_version;
use crate::query::model::ast::Operator;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{Cursor, IndexRow, QueryContext, QueryIndex};
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{BinaryReference, PropertyType, PropertyValue, Value};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, standard_types};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter,
};

const FULLTEXT: &str = ":fulltext";

const E1_TEXT: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod tempor incididunt ut labore et dolore magna aliqua. The quick brown fox jumps over the lazy dog. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Another fox appears here, and a fox again near the end of this rather long text.";

const QUICK_TEXT: &str = "brown bears and the quick brown fox; quick thinking, brown paper, and quick brown again much later in the long text that goes on and on past one hundred characters";

fn tq(field: &str, text: &str) -> Query {
    Query::Term {
        term: Term {
            field: field.into(),
            bytes: text.as_bytes().to_vec(),
        },
        boost: 1.0,
    }
}

/// `fox` SHOULD `dog`.
fn fox_or_dog() -> Query {
    Query::Boolean {
        clauses: vec![
            (tq(FULLTEXT, "fox"), Occur::Should),
            (tq(FULLTEXT, "dog"), Occur::Should),
        ],
        disable_coord: false,
        minimum_should_match: 0,
        boost: 1.0,
    }
}

/// `getBestTextFragments(stream, text, true, 2)`: each fragment's score
/// and text, and `getExcerpt`'s join.
fn two_fragments(query: &Query, field: &str, text: &str) -> (Vec<(f32, String)>, String) {
    let stream = Analyzer::new(AnalyzerSettings::default()).tokens(field, text);
    let fragments =
        best_fragments(query, &stream, text, 2, &mut scoring_rewrite).expect("highlights");
    let pairs: Vec<(f32, String)> = fragments
        .iter()
        .map(|fragment| (fragment.score, fragment.to_string_lossy()))
        .collect();
    let joined = pairs
        .iter()
        .map(|(_, text)| text.as_str())
        .collect::<Vec<_>>()
        .join("...");
    (pairs, joined)
}

#[test]
fn excerpts_are_the_best_two_fragments_joined() {
    let e1 = " et dolore magna aliqua. The quick brown <strong>fox</strong> jumps over the lazy dog. Ut enim ad minim veniam, quis nostrud exercitation ullamco laboris nisi ut aliquip ex ea commodo consequat. Another <strong>fox</strong> appears";
    assert_eq!(
        two_fragments(&tq(FULLTEXT, "fox"), FULLTEXT, E1_TEXT),
        (vec![(1.0, e1.to_owned())], e1.to_owned())
    );
    assert_eq!(
        two_fragments(&tq(FULLTEXT, "zebra"), FULLTEXT, E1_TEXT),
        (Vec::new(), String::new())
    );
    let quick = "brown bears and the <strong>quick</strong> brown fox; <strong>quick</strong> thinking, brown paper, and <strong>quick</strong> brown again much later in the long text that goes on and on past one hundred characters";
    assert_eq!(
        two_fragments(&tq(FULLTEXT, "quick"), FULLTEXT, QUICK_TEXT),
        (vec![(1.0, quick.to_owned())], quick.to_owned())
    );
    assert_eq!(
        two_fragments(&tq(FULLTEXT, "hello"), FULLTEXT, "hello world").1,
        "<strong>hello</strong> world"
    );
}

#[test]
fn a_later_better_fragment_merges_with_the_first() {
    let later = format!(
        "fox {}and then a fox and a dog together {}the end",
        "filler words here ".repeat(8),
        "more filler text ".repeat(8)
    );
    let expected = "<strong>fox</strong> filler words here filler words here filler words here filler words here filler words here filler words here filler words here filler words here and then a <strong>fox</strong> and a <strong>dog</strong> together more filler text";
    assert_eq!(
        two_fragments(&fox_or_dog(), FULLTEXT, &later).0,
        vec![(2.0, expected.to_owned())]
    );
    let every = "fox and some words to fill the fragment out ".repeat(8);
    let merged = format!(
        "{}<strong>fox</strong> and some words to",
        "<strong>fox</strong> and some words to fill the fragment out ".repeat(4)
    );
    assert_eq!(
        two_fragments(&tq(FULLTEXT, "fox"), FULLTEXT, &every).0,
        vec![(1.0, merged)]
    );
}

#[test]
fn fragments_apart_are_joined_best_first() {
    let apart = format!(
        "fox {}a fox and a dog {}fox end",
        "filler words here ".repeat(20),
        "more filler text ".repeat(20)
    );
    let first = "<strong>fox</strong> filler words here filler words here filler words here filler words here filler words here";
    let both = " words here filler words here filler words here filler words here a <strong>fox</strong> and a <strong>dog</strong> more filler text";
    assert_eq!(
        two_fragments(&fox_or_dog(), FULLTEXT, &apart),
        (
            vec![(2.0, both.to_owned()), (1.0, first.to_owned())],
            format!("{both}...{first}")
        )
    );
    let fox_only = " words here filler words here filler words here filler words here a <strong>fox</strong> and a dog more filler text";
    assert_eq!(
        two_fragments(&tq(FULLTEXT, "fox"), FULLTEXT, &apart).1,
        format!("{first}...{fox_only}")
    );
    assert_eq!(
        two_fragments(
            &tq("full:jcr:title", "fox"),
            "full:jcr:title",
            "Foxes and/or the <quick> fox's \"den\""
        )
        .1,
        "Foxes and&#x2F;or the &lt;quick&gt; <strong>fox</strong>&#x27;s &quot;den&quot;"
    );
}

/// The rows of `filter`'s plan, virtual rows dropped by the aggregation.
fn cursor_rows(cx: &QueryContext<'_>, filter: &Filter) -> Result<Vec<IndexRow>, QueryError> {
    let plan = plan_of(cx, filter);
    let index = AggregateLuceneIndex::new(NO_STORE);
    let mut cursor = index.query(&plan, cx)?;
    let mut rows = Vec::new();
    while let Some(row) = cursor.next_row()? {
        rows.push(row);
    }
    Ok(rows)
}

/// A column's one string value.
fn column<'r>(row: &'r IndexRow, name: &str) -> Option<&'r str> {
    row.columns
        .iter()
        .find(|(column, _)| column == name)
        .and_then(|(_, value)| value.as_ref())
        .and_then(|value| match value.values.as_slice() {
            [Value::String(text)] => Some(text.lossy()),
            _ => None,
        })
}

#[test]
fn rep_excerpt_reads_only_fulltext_and_analyzed_fields() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let mut hello = filter(None, "hello");
    hello
        .restrict_property("rep:excerpt", Operator::NotEqual, None, None, NO_STORE)
        .expect("restricted");
    let rows = cursor_rows(&cx, &hello).expect("rows");
    let mut excerpts: Vec<(String, Option<&str>)> = rows
        .iter()
        .map(|row| (row.path.clone(), column(row, "rep:excerpt")))
        .collect();
    excerpts.sort();
    // A V1 definition stores a property under its own name
    // (`constructAnalyzedPropertyName` adds `full:` from V2 on) and a
    // string's `:fulltext` unstored, so `getExcerpt` finds no field to
    // highlight: every excerpt is `""`, a file's its content's.
    assert_eq!(
        excerpts,
        [
            "/content/f/file1",
            "/content/f/file1/jcr:content",
            "/content/f/file2",
            "/content/f/file2/jcr:content",
            "/content/f/other/jcr:content",
            "/content/f/plain",
        ]
        .map(|path| (path.to_owned(), Some("")))
    );
    // Without the restriction, no excerpt is computed: reading it throws
    // `PropertyValues.newString(null)`'s `NullPointerException`.
    let rows = cursor_rows(&cx, &filter(None, "hello")).expect("rows");
    assert!(rows.iter().all(|row| column(row, "rep:excerpt").is_none()));
    assert!(rows.iter().all(|row| {
        row.column("rep:excerpt")
            .is_err_and(|error| error.java_class == "java.lang.NullPointerException")
    }));
}

/// `filter(None, "hello")` with `native('lucene', text)`.
fn native(text: &str) -> Filter {
    let mut filter = filter(None, "hello");
    filter
        .restrict_property(
            "native*lucene",
            Operator::Equal,
            Some(PropertyValue::single(
                PropertyType::String,
                Value::String(text.into()),
            )),
            None,
            NO_STORE,
        )
        .expect("restricted");
    filter
}

/// `LuceneIndex`'s own rows of `filter`, before the aggregation.
fn lucene_rows(cx: &QueryContext<'_>, filter: &Filter) -> Result<Vec<IndexRow>, QueryError> {
    let index = AggregateLuceneIndex::new(NO_STORE);
    let mut rows = index.lucene_rows(filter, OLD, cx)?;
    let mut found = Vec::new();
    while let Some(row) = rows.next_row()? {
        found.push(row);
    }
    Ok(found)
}

#[test]
fn a_live_more_like_this_request_is_the_helper_s_query() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let node = index_node_of_any_version(&cx, OLD)
        .expect("opens")
        .expect("an index node");
    let state = definition_node(&cx, OLD).expect("the definition");
    let directory = OakDirectory::open_with_data_store(
        cx.provider,
        &state,
        &node.definition.definition,
        INDEX_DATA_CHILD_NAME,
        None,
    )
    .expect("opens")
    .expect(":data");
    let reader = IndexReaderView::open(&directory)
        .expect("a reader")
        .expect("a commit");
    let analyzer = definition_analyzer(&node.definition.rules, OLD).expect("an analyzer");
    let parameters = "stream.body=hello there&mlt.fl=:fulltext&mlt.mindf=1&mlt.mintf=1";
    let filter = native(&format!("mlt?{parameters}"));
    let request = lucene_request(&Request {
        filter: &filter,
        reader: Reader::Open(&reader),
        non_full_text_constraints: true,
        definition: &node.definition,
        analyzer: &analyzer,
        settings: cx.settings,
        binaries: NO_STORE,
    })
    .expect("a request")
    .into_query()
    .expect("a query");
    let leaves: Vec<_> = reader.leaves().collect();
    let views: Vec<&dyn LeafReaderView> = leaves
        .iter()
        .map(|leaf| leaf as &dyn LeafReaderView)
        .collect();
    let similar = more_like_this_query(
        &views,
        &analyzer,
        &crate::java_text::JavaText::from(parameters),
        cx.settings.boolean_clause_limit,
    )
    .expect("the helper's query")
    .expect("terms");
    let text = query_to_string(&request);
    assert!(
        text.contains(&query_to_string(&similar)),
        "{text} holds the similarity query"
    );
    // Oak parses the text too (`QueryParser(VERSION, "", analyzer)`):
    // a MUST clause on the default field, which no document has, so the
    // rows are none rather than refused.
    assert_eq!(lucene_rows(&cx, &filter).expect("rows"), Vec::new());
}

#[test]
fn spellcheck_and_suggest_give_one_virtual_row_the_aggregation_drops() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    for (native_text, column_name) in [
        ("spellcheck?term=helo", "rep:spellcheck()"),
        ("suggest?term=hel", "rep:suggest()"),
        ("suggest?foo=bar", "rep:suggest()"),
    ] {
        let filter = native(native_text);
        let rows = lucene_rows(&cx, &filter).expect("rows");
        assert_eq!(rows.len(), 1, "{native_text}");
        let row = &rows[0];
        assert!(row.is_virtual);
        assert_eq!(row.path, "/");
        // The old-format definition has no spellcheck nor suggest
        // property: no word.
        assert_eq!(column(row, column_name), Some("[]"), "{native_text}");
        assert!(matches!(
            row.columns
                .iter()
                .find(|(name, _)| name == "jcr:score")
                .and_then(|(_, value)| value.as_ref())
                .map(|value| value.values.as_slice()),
            Some([Value::Double(score)]) if score.to_bits() == 1.0_f64.to_bits()
        ));
        assert_eq!(cursor_rows(&cx, &filter).expect("rows"), Vec::new());
    }
}

#[test]
fn a_spellcheck_without_a_term_throws_the_helpful_null_pointer() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    // No `term` parameter: `new Term(":spellcheck", null)`.
    let error = cursor_rows(&cx, &native("spellcheck?foo=bar")).expect_err("Oak throws");
    assert_eq!(error.java_class, "java.lang.NullPointerException");
    assert_eq!(error.message, NULL_TERM_TEXT);
    assert!(error.refusal.is_none());
    assert_eq!(
        NULL_TERM_TEXT,
        r#"Cannot invoke "java.lang.CharSequence.length()" because "text" is null"#
    );
    // No parameter at all: `"".split("=")` has one element.
    let error = cursor_rows(&cx, &native("spellcheck?")).expect_err("Oak throws");
    assert_eq!(error.java_class, "java.lang.RuntimeException");
    assert_eq!(error.message, "Unparsable native Lucene Spellcheck query: ");
    let error = cursor_rows(&cx, &native("suggest?")).expect_err("Oak throws");
    assert_eq!(error.java_class, "java.lang.RuntimeException");
    assert_eq!(error.message, "could not build SuggestQuery ");
    let cause = error.cause.as_deref().expect("the parse's");
    assert_eq!(cause.java_class, "java.lang.RuntimeException");
    assert_eq!(cause.message, "Unparsable native Lucene Suggest query: ");
}

#[test]
fn a_binary_native_value_is_a_record_id_that_matches_nothing() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let mut binary = filter(None, "hello");
    binary
        .restrict_property(
            "native*lucene",
            Operator::Equal,
            Some(PropertyValue::single(
                PropertyType::Binary,
                // A bound binary (task 1365): its text is a record id.
                Value::Binary(BinaryReference::Created(b"mlt?x".to_vec())),
            )),
            None,
            NO_STORE,
        )
        .expect("restricted");
    // A live reader: the record id is no request prefix, and its parse
    // finds nothing.
    assert_eq!(lucene_rows(&cx, &binary).expect("rows"), Vec::new());
    // The plan text spells the record id froe gives a bound binary (the
    // thread-race policy: one id Oak could have written).
    let plan = plan_of(&cx, &binary);
    let text = AggregateLuceneIndex::new(NO_STORE)
        .plan_description(&plan, &cx)
        .expect("described");
    assert!(text.lossy().contains("5f1a8c3e"), "{text:?}");
}

/// A stream of `(term, start, end)` tokens.
fn tokens(spans: &[(&str, i32, i32)]) -> TokenStreamResult {
    TokenStreamResult {
        tokens: spans
            .iter()
            .map(|&(term, start_offset, end_offset)| Token {
                term: term.to_owned(),
                term_utf16: term.encode_utf16().collect(),
                position_increment: 1,
                start_offset,
                end_offset,
                token_type: "word".to_owned(),
                payload: None,
            })
            .collect(),
        final_position_increment: 0,
        final_offset: 0,
        failure: None,
        failure_stage: StreamStage::default(),
    }
}

#[test]
fn an_offset_past_the_text_is_char_at_s_exception() {
    let units: Vec<u16> = "ab".encode_utf16().collect();
    let error =
        tokenize_stream(&units, &tokens(&[("ab", 0, 2), ("x", 4, 5)])).expect_err("charAt throws");
    assert_eq!(
        error.java_class,
        "java.lang.StringIndexOutOfBoundsException"
    );
    assert!(error.refusal.is_none());
    assert!(
        error.message.lossy().starts_with("Index ")
            && error
                .message
                .lossy()
                .ends_with(" out of bounds for length 2"),
        "{}",
        error.message.lossy()
    );
    assert_eq!(
        tokenize_stream(&units, &tokens(&[("ab", 0, 2)])).expect("tokens"),
        Some(vec!["ab".encode_utf16().collect::<Vec<u16>>()])
    );
}

/// A store whose only definition is a compatVersion 1 one with `bad` set
/// on it and on its stored definition.
fn broken(name: &'static str, bad: impl Fn(Node) -> Node) -> Scratch {
    let scratch = Scratch::new(name);
    let definition = |node: Node| {
        bad(node
            .string("type", "lucene")
            .prop("compatVersion", ContentType::Long, "1"))
    };
    let stored = definition(Node::typed("nt:unstructured"));
    let old =
        definition(Node::typed("oak:QueryIndexDefinition")).child(":index-definition", stored);
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured").child("old", old),
            ),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    scratch
}

/// What planning `contains(*, 'hello')` throws over `scratch`.
fn planning_failure(scratch: &Scratch) -> QueryError {
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    match AggregateLuceneIndex::new(NO_STORE).plans(&filter(None, "hello"), &[], &cx) {
        Ok(_) => panic!("Oak's constructor throws"),
        Err(error) => error,
    }
}

#[test]
fn the_definition_s_constructor_exceptions_escape_get_plans() {
    let codec = planning_failure(&broken("compat-codec", |node| {
        node.string("codec", "Bogus")
    }));
    assert!(codec.refusal.is_none(), "{codec:?}");
    assert_eq!(codec.java_class, "java.lang.IllegalArgumentException");
    assert!(
        codec.message.lossy().starts_with(
            "A SPI class of type org.apache.lucene.codecs.Codec with name 'Bogus' does not exist."
        ),
        "{}",
        codec.message.lossy()
    );

    let relative = planning_failure(&broken("compat-relative", |node| {
        node.multiple("includedPaths", ContentType::String, &["content"])
    }));
    assert!(relative.refusal.is_none(), "{relative:?}");
    assert_eq!(relative.java_class, "java.lang.IllegalStateException");
    assert_eq!(
        relative.message,
        "java.lang.IllegalStateException: Invalid path in included paths list: content. \
         Paths must be absolute."
    );
    let cause = relative.cause.as_deref().expect("the wrapped exception");
    assert_eq!(cause.java_class, "java.lang.IllegalStateException");
    assert_eq!(
        cause.message,
        "Invalid path in included paths list: content. Paths must be absolute."
    );
}

#[test]
fn constructor_failures_are_worded_as_java_words_them() {
    // `Pattern.compile` of `valueRegex`: the `PatternSyntaxException`
    // escapes unwrapped (it is no `IllegalStateException`).
    let regex = planning_failure(&broken("compat-regex", |node| {
        node.string("valueRegex", "a(")
    }));
    assert!(regex.refusal.is_none(), "{regex:?}");
    assert_eq!(regex.java_class, "java.util.regex.PatternSyntaxException");
    assert_eq!(regex.message, "Unclosed group near index 2\na(");
    // A pattern nested past froe's regex bound compiles in Java on a stack
    // froe cannot know: refused, not worded as an exception.
    let nested = planning_failure(&broken("compat-regex-nested", |node| {
        node.string(
            "valueRegex",
            &format!("{}a{}", "(".repeat(101), ")".repeat(101)),
        )
    }));
    assert!(nested.refusal.is_some(), "{nested:?}");

    // An `isRegexp` property name: `NamePattern` compiles its last element.
    let name = planning_failure(&broken("compat-name-pattern", |node| {
        node.child(
            "indexRules",
            Node::typed("nt:unstructured").child(
                "nt:base",
                Node::typed("nt:unstructured").child(
                    "properties",
                    Node::typed("nt:unstructured").child(
                        "p",
                        Node::typed("nt:unstructured")
                            .string("name", "jcr:content/x[")
                            .boolean("isRegexp", true)
                            .boolean("nodeScopeIndex", true),
                    ),
                ),
            ),
        )
    }));
    assert!(name.refusal.is_none(), "{name:?}");
    assert_eq!(name.java_class, "java.util.regex.PatternSyntaxException");
    assert_eq!(
        name.message,
        "Unclosed character class near index 1\nx[\n ^"
    );

    // `PathFilter`'s empty include set prints the sets as read; the
    // constructor's `try` wraps it (`CompatVectors.java`, `path_filter`).
    let filter = planning_failure(&broken("compat-path-filter", |node| {
        node.multiple("includedPaths", ContentType::String, &["/a", "/b"])
            .multiple("excludedPaths", ContentType::String, &["/"])
    }));
    assert!(filter.refusal.is_none(), "{filter:?}");
    assert_eq!(filter.java_class, "java.lang.IllegalStateException");
    let raw = "No valid include provided. Includes [/a, /b], Excludes [/]";
    assert_eq!(
        filter.message,
        format!("java.lang.IllegalStateException: {raw}")
    );
    assert_eq!(filter.cause.as_deref().expect("wrapped").message, raw);
    let default = planning_failure(&broken("compat-path-default", |node| {
        node.multiple("excludedPaths", ContentType::String, &["/"])
    }));
    assert_eq!(
        default.message,
        "java.lang.IllegalStateException: No valid include provided. Includes [/], Excludes [/]"
    );

    // A DATE `ISO8601` cannot parse, read as a LONG: `Conversions`'
    // helpful `NullPointerException` (`CompatVectors.java`, `date_toLong`).
    let date = planning_failure(&broken("compat-date", |node| {
        node.prop("blobSize", ContentType::Date, "not a date")
    }));
    assert!(date.refusal.is_none(), "{date:?}");
    assert_eq!(date.java_class, "java.lang.NullPointerException");
    assert_eq!(
        date.message,
        "Cannot invoke \"java.util.Calendar.getTimeInMillis()\" because the return value of \
         \"org.apache.jackrabbit.oak.plugins.value.Conversions$5.toCalendar()\" is null"
    );
}

/// A store whose `/f` holds the `jcr:primaryType` `primary` writes and a
/// `jcr:content` child: the aggregator's parents of that child.
fn parents_with_primary(
    primary: impl FnOnce(&mut RecordWriter<MemorySegments>) -> PropertyToWrite,
) -> Result<Vec<String>, QueryError> {
    let mut writer = crate::writer::content_edit::fixture::writer();
    let content = writer
        .write_node(Some("nt:unstructured"), &[], &ChildNodesToWrite::Zero, &[])
        .expect("jcr:content");
    let property = primary(&mut writer);
    let file = writer
        .write_node(
            None,
            &[],
            &ChildNodesToWrite::One {
                name: "jcr:content".to_owned(),
                node: content,
            },
            &[property],
        )
        .expect("/f");
    let root = writer
        .write_node(
            Some("rep:root"),
            &[],
            &ChildNodesToWrite::One {
                name: "f".to_owned(),
                node: file,
            },
            &[],
        )
        .expect("the root");
    let segments = writer.finish().expect("the store");
    let root = crate::content::node::NodeState::new(&segments, root);
    super::rows::aggregated_parents(&root, "/f/jcr:content")
}

#[test]
fn the_aggregator_reads_jcr_primary_type_as_a_segment_property_state_does() {
    // A single BINARY: `SegmentReader.readString` of its record, an inline
    // blob's content as text.
    for (content, parents) in [
        (&b"nt:file"[..], vec!["/f".to_owned()]),
        (&b"nt:folder"[..], Vec::new()),
    ] {
        let found = parents_with_primary(|writer| PropertyToWrite {
            name: "jcr:primaryType".to_owned(),
            property_type: ContentType::Binary,
            values: PropertyValuesToWrite::Single(
                writer.write_binary_content(content).expect("a blob"),
            ),
        })
        .expect("read");
        assert_eq!(found, parents);
    }
    // Multi-valued: `Validate.checkState(type.isArray())`'s bare
    // `IllegalStateException`, which escapes the cursor.
    let error = parents_with_primary(|writer| PropertyToWrite {
        name: "jcr:primaryType".to_owned(),
        property_type: ContentType::Name,
        values: PropertyValuesToWrite::Multiple(vec![
            writer.write_string("nt:file").expect("a name"),
        ]),
    })
    .expect_err("Oak throws");
    assert!(error.refusal.is_none());
    assert_eq!(error.java_class, "java.lang.IllegalStateException");
    assert_eq!(error.message, "");
    assert!(error.null_message);
}

/// Review follow-up 3 (task 1375): a definition without an `nt:base` rule
/// throws `isExcludedProperty`'s helpful `NullPointerException` for a
/// restriction on a plain name, as the image does (`v1-no-rule` in
/// `tests/fixtures/query-review-1375-3/out/npe.tsv`); a relative name is
/// excluded before the rule is read.
#[test]
fn a_definition_without_an_nt_base_rule_throws_the_image_s_null_pointer() {
    use crate::query::model::filter::PropertyRestriction;
    let mut restriction = PropertyRestriction::new("p".to_owned());
    restriction.first = Some(PropertyValue::single(
        PropertyType::String,
        Value::String("a".into()),
    ));
    let error = is_excluded_property(&restriction, None).expect_err("an NPE");
    assert_eq!(error.java_class, "java.lang.NullPointerException");
    assert_eq!(error.message, NULL_RULE_TEXT);
    restriction.property_name = "a/p".into();
    assert_eq!(is_excluded_property(&restriction, None), Ok(true));
}
