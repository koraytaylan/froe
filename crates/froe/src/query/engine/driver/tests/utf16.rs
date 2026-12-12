//! UTF-16 follow-up 2: exact lone-surrogate propagation across `XPath`
//! conversions, AST text, filter paths, traversal/node-type plan text,
//! Lucene field lookups, multi-term rewrites, full-text boosts, `mlt?`,
//! spellcheck and suggest.
//!
//! Parity vectors: `tests/fixtures/query-utf16-names/out/out.tsv` (from
//! `Utf16Probe.java` in the pinned image).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use crate::content::NodeState;
use crate::content::property::PropertyType as ContentType;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::search::api::{LeafReaderView, Query, Term};
use crate::index::lucene::search::reader::view::{IndexReaderView, open_index_directory};
use crate::index::lucene::search::scoring::multi_term::{
    DEFAULT_MAX_CLAUSE_COUNT, MultiTermRewriter,
};
use crate::index::lucene::search::scoring::searcher::IndexSearcher;
use crate::java_hash::GenericJavaHashSet;
use crate::java_text::JavaText;
use crate::query::indexes::lucene::auxiliary::spellcheck::spellcheck_query_units;
use crate::query::indexes::lucene::auxiliary::suggest::suggest_query_units;
use crate::query::indexes::node_type::NodeTypeIndex;
use crate::query::model::ast::{QueryOptions, Selector};
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::query::{
    Language, QueryColumns, QueryError, QueryRequest, QueryRow, RowSink, run as run_query,
};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{
    Node, disk_store_editing_types, operations, standard_types,
};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::{EditOptions, apply_edit};

/// Escapes `text` identically to `Utf16Probe.escape`.
fn escape(text: &JavaText) -> String {
    let mut out = String::new();
    for &unit in text.units().iter() {
        if (0x20..0x7f).contains(&unit) && unit != u16::from(b'\\') {
            out.push(char::from(u8::try_from(unit).expect("ASCII")));
        } else {
            let _ = write!(out, "\\u{unit:04x}");
        }
    }
    out
}

/// Unescapes `\uXXXX` escapes from `Utf16Probe.java` into UTF-16 units.
fn unescape(text: &str) -> JavaText {
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = Vec::new();
    let mut index = 0;
    while index < units.len() {
        if units[index] == u16::from(b'\\')
            && units.get(index + 1) == Some(&u16::from(b'u'))
            && index + 5 < units.len()
        {
            let hex = String::from_utf16(&units[index + 2..index + 6]).expect("hex");
            out.push(u16::from_str_radix(&hex, 16).expect("u16"));
            index += 6;
        } else {
            out.push(units[index]);
            index += 1;
        }
    }
    JavaText::from_units(&out)
}

/// `QueryError` chain formatted identically to `Utf16Probe.chain`.
fn error_chain(mut error: &QueryError) -> String {
    let mut out = JavaText::new();
    if let Some(jcr_class) = error.jcr_class()
        && jcr_class != error.java_class
    {
        out.push_str(jcr_class);
        out.push_str(": ");
        match error.jcr_message() {
            Some(msg) => out.push_text(&msg),
            None => out.push_str("null"),
        }
        out.push_str(" <- ");
    }
    loop {
        out.push_str(&error.java_class);
        out.push_str(": ");
        if error.null_message {
            out.push_str("null");
        } else {
            out.push_text(&error.message);
        }
        let Some(cause) = error.cause.as_deref() else {
            break;
        };
        out.push_str(" <- ");
        error = cause;
    }
    escape(&out)
}

#[derive(Default)]
struct ProbeSink {
    columns: Option<QueryColumns>,
    rows: Vec<QueryRow>,
}

impl RowSink for ProbeSink {
    fn columns(&mut self, columns: &QueryColumns) -> std::io::Result<()> {
        self.columns = Some(columns.clone());
        Ok(())
    }

    fn row(&mut self, row: &QueryRow) -> std::io::Result<()> {
        self.rows.push(row.clone());
        Ok(())
    }
}

/// Builds the exact `Utf16Probe.setup()` repository on disk.
fn utf16_store() -> Scratch {
    let scratch = Scratch::new("utf16-probe");
    let luc = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "2")
        .boolean("reindex", true)
        .child(
            "indexRules",
            Node::typed("nt:unstructured")
                .child(
                    "nt:unstructured",
                    Node::typed("nt:unstructured").child(
                        "properties",
                        Node::typed("nt:unstructured")
                            .child(
                                "text",
                                Node::typed("nt:unstructured")
                                    .string("name", "text")
                                    .boolean("analyzed", true)
                                    .boolean("nodeScopeIndex", true)
                                    .boolean("useInSpellcheck", true)
                                    .boolean("useInSuggest", true)
                                    .boolean("propertyIndex", true),
                            )
                            .child(
                                "p",
                                Node::typed("nt:unstructured")
                                    .string("name", "p")
                                    .boolean("propertyIndex", true),
                            )
                            .child(
                                "qf",
                                Node::typed("nt:unstructured")
                                    .string("name", "q\u{fffd}")
                                    .boolean("propertyIndex", true),
                            )
                            .ordered(),
                    ),
                )
                .ordered(),
        );
    let mut types = standard_types();
    if let Some(root_type) = types.iter_mut().find(|t| t.name == "rep:root") {
        root_type.supertypes = vec!["nt:unstructured", "nt:base"];
    }
    if let Some(unstructured) = types.iter_mut().find(|t| t.name == "nt:unstructured") {
        unstructured.primary_subtypes.push("rep:root");
    }
    disk_store_editing_types(
        &scratch.0,
        &types,
        &|name, node| {
            let node = node.replace_primary("nt:unstructured", "rep:Unstructured");
            if name == "nt:base" || name == "nt:unstructured" {
                node.names("rep:namedSingleValuedProperties", &["jcr:primaryType"])
            } else {
                node
            }
        },
        vec![(
            "oak:index",
            Node::typed("nt:unstructured").child("luc", luc),
        )],
    );
    let lines = [
        r#"{"op":"add-node","path":"/t","primaryType":"nt:unstructured"}"#,
        r#"{"op":"add-node","path":"/t/a","primaryType":"nt:unstructured","properties":{"p":{"type":"String","value":"x"},"q":{"type":"String","value":"x"},"text":{"type":"String","value":"hello world"}}}"#,
        r#"{"op":"add-node","path":"/t/a/c","primaryType":"nt:unstructured","properties":{"q":{"type":"String","value":"x"}}}"#,
        "{\"op\":\"add-node\",\"path\":\"/t/a\u{fffd}\",\"primaryType\":\"nt:unstructured\",\"properties\":{\"q\u{fffd}\":{\"type\":\"String\",\"value\":\"x\"},\"text\":{\"type\":\"String\",\"value\":\"hello there\"}}}",
        "{\"op\":\"add-node\",\"path\":\"/t/b\",\"primaryType\":\"nt:unstructured\",\"properties\":{\"text\":{\"type\":\"String\",\"value\":\"help a\u{fffd}b\"},\"p\":{\"type\":\"String\",\"value\":\"y\"}}}",
    ];
    apply_edit(&scratch.0, operations(&lines), EditOptions::default()).expect("committed");
    scratch
}

fn run_case(
    repo: &Repository,
    language: Language,
    statement: &str,
    bind: Option<JavaText>,
) -> Vec<String> {
    let bindings = bind
        .map(|text| {
            vec![(
                "x".to_owned(),
                PropertyValue::single(PropertyType::String, Value::String(text)),
            )]
        })
        .unwrap_or_default();
    let request = QueryRequest {
        statement: statement.to_owned(),
        language,
        no_literals: false,
        limit: None,
        offset: None,
        bindings,
        data_store: None,
    };
    let mut sink = ProbeSink::default();
    let super_root = repo.head();
    let outcome = run_query(repo, &super_root, &request, &mut sink);
    let is_explain = statement.starts_with("explain ");
    let mut lines = Vec::new();
    match outcome {
        Ok(outcome) => {
            if !is_explain {
                let cols = sink
                    .columns
                    .expect("columns")
                    .column_names
                    .iter()
                    .map(escape)
                    .collect::<Vec<_>>()
                    .join(",");
                lines.push(format!("columns {cols}"));
            }
            for row in &sink.rows {
                if is_explain {
                    let plan = row.values[0]
                        .as_ref()
                        .and_then(|v| v.values.first())
                        .and_then(|v| match v {
                            Value::String(text) => Some(escape(text)),
                            _ => None,
                        })
                        .expect("plan");
                    let stmt = row.values[1]
                        .as_ref()
                        .and_then(|v| v.values.first())
                        .and_then(|v| match v {
                            Value::String(text) => Some(escape(text)),
                            _ => None,
                        })
                        .expect("statement");
                    lines.push(format!("plan {plan}"));
                    lines.push(format!("statement {stmt}"));
                } else {
                    let mut out = format!(
                        "row {}",
                        escape(&JavaText::from(row.path.as_deref().unwrap_or("-")))
                    );
                    for value in &row.values {
                        out.push_str(" | ");
                        match value {
                            None => out.push_str("null"),
                            Some(pv) => {
                                let text = crate::query::model::values::compare::internal_string(
                                    pv, NO_STORE,
                                )
                                .expect("string");
                                out.push_str(&escape(&text));
                            }
                        }
                    }
                    lines.push(out);
                }
            }
            lines.push(format!("done {}", outcome.rows));
        }
        Err(error) => {
            lines.push(format!("exception {}", error_chain(&error)));
        }
    }
    lines
}

/// Normalizes probe lines that carry a stage token (`create`/`execute`/`rows`).
fn normalize_line(line: &str) -> String {
    if let Some(rest) = line.strip_prefix("exception ")
        && let Some((_, chain)) = rest.split_once(' ')
    {
        return format!("exception {chain}");
    }
    line.to_owned()
}

fn load_expected() -> BTreeMap<(String, String), Vec<String>> {
    let fixture =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/query-utf16-names/out/out.tsv");
    let raw = std::fs::read_to_string(&fixture).expect("out.tsv");
    let mut expected: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for line in raw.lines() {
        let mut fields = line.splitn(3, '\t');
        let id = fields.next().expect("id").to_owned();
        let phase = fields.next().expect("phase").to_owned();
        let body = fields.next().expect("body");
        expected
            .entry((id, phase))
            .or_default()
            .push(if body.starts_with("exception ") {
                normalize_line(body)
            } else {
                body.to_owned()
            });
    }
    expected
}

const XPATH_PROBES: [(&str, &str); 61] = [
    ("x01", "/jcr:root/t//*[@q_xD800_ = 'x']"),
    ("x02", "/jcr:root/t//*[@q_xFFFD_ = 'x']"),
    ("x03", "/jcr:root/t//*[@q_xD800_]"),
    ("x04", "/jcr:root/t/a_xD800_"),
    ("x05", "/jcr:root/t/a_xD800_/*"),
    ("x06", "/jcr:root/t_xD800_//*"),
    ("x07", "/jcr:root/t//*[fn:name() = 'a_xD800_']"),
    ("x08", "/jcr:root/t//*[fn:local-name() = 'a_xD800_']"),
    ("x09", "/jcr:root/t//*/(@q_xD800_ | @p)"),
    ("x10", "/jcr:root/t//* order by @q_xD800_"),
    ("x11", "/jcr:root/t//*[jcr:contains(@q_xD800_, 'x')]"),
    ("x12", "/jcr:root/t//*[jcr:contains(c_xD800_/@q, 'x')]"),
    ("x13", "/jcr:root/t//*[c_xD800_/@q = 'x']"),
    ("x14", "/jcr:root/t//*[@x_xD800_:y = 'x']"),
    (
        "x15",
        "/jcr:root/t//*[jcr:contains(., 'hello')]/rep:excerpt(@q_xD800_)",
    ),
    ("x16", "/jcr:root/t//*[jcr:like(@q_xD800_, 'x%')]"),
    ("x17", "/jcr:root/t//*[@q_xD800_ = 'x' or @p = 'y']"),
    ("x18", "/jcr:root/t//element(a_xD800_, nt:base)"),
    ("x19", "/jcr:root/t//*[fn:lower-case(@q_xD800_) = 'x']"),
    ("x20", "/jcr:root/t//*[@q_xD83D__xDE00_ = 'x']"),
    ("x21", "/jcr:root/t//*[@q_xDC00_ = 'x']"),
    ("x22", "/jcr:root/t//*[@_xD800_:y = 'x']"),
    ("x23", "/jcr:root/t//*[fn:name() = 'x_xD800_:y']"),
    (
        "x24",
        "/jcr:root/t//*[@q_xD800_ = 'x'] order by @q_xD800_ descending",
    ),
    ("x25", "/jcr:root/t/*/c_xD800_"),
    ("x26", "/jcr:root/t//*[@q_xD800_ > 'a']"),
    ("x27", "/jcr:root/t//*[not(@q_xD800_)]"),
    ("x28", "/jcr:root/t//*[@q_xD800_ = 'x']/.."),
    ("x29", "/jcr:root/t//*[fn:coalesce(@q_xD800_, @p) = 'x']"),
    ("x30", "/jcr:root/t//*[fn:string-length(@q_xD800_) = 1]"),
    (
        "x31",
        "/jcr:root/t//*[fn:name() = 'a_xD800_' or fn:name() = 'b']",
    ),
    ("x32", "/jcr:root/t//*[jcr:contains(., 'a_xD800_')]"),
    (
        "x33",
        "/jcr:root/t//*[@q_xD800_ = 'x'] option(index tag a_xD800_)",
    ),
    ("x34", "/jcr:root/t//*/@q_xD800_"),
    ("x35", "/jcr:root/t//*[c_xD800_/@q]"),
    ("x36", "/jcr:root/t//*[rep:similar(c_xD800_, '/t/a')]"),
    ("x37", "/jcr:root/t//*[@p = 'x']/c_xD800_"),
    ("x38", "/jcr:root/t//*[@q_xD800_ = 'x']/(@q_xD800_)"),
    ("x39", "/jcr:root/t//*[@q_xD800_ = 'x']/(rep:excerpt(.))"),
    ("x40", "/jcr:root/t/a_xD800_/c//*"),
    (
        "x41",
        "/jcr:root/t//*[@q_xD800_ = 'x'] option(traversal fail)",
    ),
    (
        "x42",
        "/jcr:root/t//*[jcr:contains(., 'hello')] order by @q_xD800_, jcr:score()",
    ),
    (
        "x43",
        "/jcr:root/t//*[(@q_xD800_ = 'x' or @q_xD800_ = 'y')]",
    ),
    ("x44", "/jcr:root/t//*[@q_xD800_ = 'x' and @q_xD800_ = 'y']"),
    ("x45", "/jcr:root/t//*[fn:upper-case(fn:name()) = 'A']"),
    (
        "x46",
        "/jcr:root/t//*[@q_xD800_ = 'x'] | /jcr:root/t//*[@p = 'y']",
    ),
    ("x47", "/jcr:root/t//*[@q_xD800_ = 'x']/b_xD800_/@q"),
    (
        "x48",
        "/jcr:root/t//*[jcr:contains(@q_xD800_, 'x') or @p = 'y']",
    ),
    ("x49", "/jcr:root/t//*[fn:name() = @q_xD800_]"),
    (
        "x50",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(@q_xD800_, 'x')]",
    ),
    (
        "x51",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')]/rep:excerpt(@q_xD800_)",
    ),
    (
        "x52",
        "/jcr:root/t//element(*, nt:unstructured)[@q_xD800_ = 'x']",
    ),
    (
        "x53",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')] order by @q_xD800_",
    ),
    (
        "x54",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(c_xD800_/@q, 'x')]",
    ),
    ("x55", "/jcr:root/t//element(*, nt:unstructured)[@q_xD800_]"),
    (
        "x56",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(@q_xFFFD_, 'x')]",
    ),
    (
        "x57",
        "/jcr:root/t_xD800_//element(*, nt:unstructured)[jcr:contains(., 'hello')]",
    ),
    (
        "x58",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')]/(rep:excerpt(@q_xD800_) | @q_xD800_)",
    ),
    (
        "x59",
        "/jcr:root/t//element(*, nt:unstructured)[@q_xFFFD_ = 'x']",
    ),
    (
        "x60",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(@text_xD800_, 'hello')]",
    ),
    (
        "x61",
        "/jcr:root/t//element(*, nt:unstructured)[jcr:contains(., 'hello')]/rep:excerpt(.)",
    ),
];

const SQL2_PROBES: [(&str, &str, Option<&str>); 18] = [
    ("s01", "CONTAINS(*, $x)", Some("hello a\\ud800")),
    ("s02", "CONTAINS(*, $x)", Some("hello a\\ufffd")),
    ("s03", "CONTAINS(*, $x)", Some("\\ud800")),
    ("s04", "CONTAINS([text], $x)", Some("help a\\ud800b")),
    ("s05", "CONTAINS(*, 'hello^1\u{1f600}b')", None),
    ("s06", "CONTAINS(*, 'hello^\u{1f600}b')", None),
    ("s07", "CONTAINS([text], 'a^2.\u{1f600} hello')", None),
    (
        "s08",
        "NATIVE('lucene', $x)",
        Some("mlt?stream.body=hello a\\ud800 world a\\ufffd&mlt.fl=text&mlt.mindf=0&mlt.mintf=0"),
    ),
    (
        "s09",
        "NATIVE('lucene', $x)",
        Some("mlt?stream.body=hello world&mlt.fl=q\\ud800&mlt.mindf=0&mlt.mintf=0"),
    ),
    ("s17", "NATIVE('lucene', $x)", Some("q\\ud800:x")),
    ("s18", "NATIVE('lucene', $x)", Some("text:a\\ud800*")),
    ("s19", "NATIVE('lucene', $x)", Some("text:[a\\ud800 TO b]")),
    ("s20", "NATIVE('lucene', $x)", Some("text:a\\ud800b~")),
    ("s21", "[p] = $x", Some("x\\ud800")),
    ("s22", "CONTAINS(*, $x)", Some("hello -a\\ud800")),
    ("s23", "CONTAINS(*, $x)", Some("\"hello a\\ud800\"")),
    ("s24", "CONTAINS(*, $x)", Some("hel\\ud800*")),
    (
        "s25",
        "NATIVE('lucene', $x)",
        Some("mlt?stream.body=a\\ud800b a\\ufffdb&mlt.fl=text&mlt.mindf=0&mlt.mintf=0"),
    ),
];

fn check_xpath_probes(repo: &Repository, expected: &BTreeMap<(String, String), Vec<String>>) {
    for (id, stmt) in XPATH_PROBES {
        for (phase, prefix) in [("explain", "explain "), ("rows", "")] {
            let actual = run_case(repo, Language::XPath, &format!("{prefix}{stmt}"), None);
            let want = &expected[&(id.to_owned(), phase.to_owned())];
            assert_eq!(&actual, want, "{id} ({phase}): {stmt}");
        }
    }
}

fn check_sql2_probes(repo: &Repository, expected: &BTreeMap<(String, String), Vec<String>>) {
    let sel = "SELECT [jcr:path] FROM [nt:unstructured] WHERE ";
    for (id, pred, bind) in SQL2_PROBES {
        let stmt = format!("{sel}{pred}");
        let bind = bind.map(unescape);
        for (phase, prefix) in [("explain", "explain "), ("rows", "")] {
            let actual = run_case(
                repo,
                Language::Sql2,
                &format!("{prefix}{stmt}"),
                bind.clone(),
            );
            let want = &expected[&(id.to_owned(), phase.to_owned())];
            if id == "s06" && phase == "explain" {
                assert_eq!(&actual, want, "{id} ({phase})");
            } else if id == "s08" || id == "s09" || id == "s25" {
                if phase == "explain" {
                    assert_eq!(&actual, want, "{id} ({phase})");
                } else {
                    let mut a_sorted = actual.clone();
                    let mut w_sorted = want.clone();
                    a_sorted.sort();
                    w_sorted.sort();
                    assert_eq!(a_sorted, w_sorted, "{id} ({phase})");
                }
            } else {
                assert_eq!(&actual, want, "{id} ({phase}): {stmt}");
            }
        }
    }
}

#[test]
fn probe_vectors_match_the_image() {
    let expected = load_expected();
    let scratch = utf16_store();
    let repo = Repository::open(&scratch.0).expect("open store");
    check_xpath_probes(&repo, &expected);
    check_sql2_probes(&repo, &expected);
}

fn with_luc_searcher(f: impl FnOnce(&IndexReaderView<'_>, &IndexSearcher<'_, '_>)) {
    let scratch = utf16_store();
    let repo = Repository::open(&scratch.0).expect("open store");
    let luc_node = repo
        .node_at_path("/oak:index/luc")
        .expect("read")
        .expect("luc");
    let def = IndexDefinition::read(&luc_node, "/oak:index/luc").expect("def");
    let dir = open_index_directory(&repo, &luc_node, &def, ":data", None)
        .expect("read")
        .expect("dir");
    let reader = IndexReaderView::open(&dir).expect("read").expect("reader");
    let searcher = IndexSearcher::new(&reader, DEFAULT_MAX_CLAUSE_COUNT);
    f(&reader, &searcher);
}

fn text_surrogate_field() -> JavaText {
    JavaText::from_units(&[
        u16::from(b'f'),
        u16::from(b'u'),
        u16::from(b'l'),
        u16::from(b'l'),
        u16::from(b':'),
        u16::from(b't'),
        u16::from(b'e'),
        u16::from(b'x'),
        u16::from(b't'),
        0xD800,
    ])
}

/// Items 2 & 4: Lucene `Term` and `Phrase` lookups distinguish `q\ud800`
/// from `q\ufffd`.
#[test]
fn lucene_term_and_phrase_lookups_keep_lone_surrogates_distinct() {
    with_luc_searcher(|_, searcher| {
        let f_surrogate = JavaText::from_units(&[u16::from(b'q'), 0xD800]);
        let f_fffd = JavaText::from("q\u{fffd}");
        let text_field = JavaText::from("full:text");
        let text_surrogate = text_surrogate_field();
        let hits = |query: &Query| searcher.search(query, None, 10).expect("search").total_hits;

        assert_eq!(
            hits(&Query::Term {
                term: Term {
                    field: f_fffd,
                    bytes: b"x".to_vec()
                },
                boost: 1.0,
            }),
            1
        );
        assert_eq!(
            hits(&Query::Term {
                term: Term {
                    field: f_surrogate,
                    bytes: b"x".to_vec()
                },
                boost: 1.0,
            }),
            0
        );
        assert_eq!(
            hits(&Query::Phrase {
                terms: vec![
                    Term {
                        field: text_field.clone(),
                        bytes: b"hello".to_vec()
                    },
                    Term {
                        field: text_field,
                        bytes: b"world".to_vec()
                    },
                ],
                positions: vec![0, 1],
                slop: 0,
                boost: 1.0,
            }),
            1
        );
        assert_eq!(
            hits(&Query::Phrase {
                terms: vec![
                    Term {
                        field: text_surrogate.clone(),
                        bytes: b"hello".to_vec()
                    },
                    Term {
                        field: text_surrogate,
                        bytes: b"world".to_vec()
                    },
                ],
                positions: vec![0, 1],
                slop: 0,
                boost: 1.0,
            }),
            0
        );
    });
}

/// Items 2 & 4: Lucene `MultiPhrase` and multi-term rewrites distinguish
/// `q\ud800` from `q\ufffd`.
#[test]
fn lucene_multiphrase_and_rewrites_keep_lone_surrogates_distinct() {
    with_luc_searcher(|reader, searcher| {
        let f_surrogate = JavaText::from_units(&[u16::from(b'q'), 0xD800]);
        let f_fffd = JavaText::from("q\u{fffd}");
        let text_field = JavaText::from("full:text");
        let text_surrogate = text_surrogate_field();
        let hits = |query: &Query| searcher.search(query, None, 10).expect("search").total_hits;

        assert_eq!(
            hits(&Query::MultiPhrase {
                field: Some(text_field.clone()),
                term_arrays: vec![
                    vec![Term {
                        field: text_field.clone(),
                        bytes: b"hello".to_vec()
                    }],
                    vec![Term {
                        field: text_field,
                        bytes: b"world".to_vec()
                    }],
                ],
                positions: vec![0, 1],
                slop: 0,
                boost: 1.0,
            }),
            1
        );
        assert_eq!(
            hits(&Query::MultiPhrase {
                field: Some(text_surrogate.clone()),
                term_arrays: vec![
                    vec![Term {
                        field: text_surrogate.clone(),
                        bytes: b"hello".to_vec()
                    }],
                    vec![Term {
                        field: text_surrogate,
                        bytes: b"world".to_vec()
                    }],
                ],
                positions: vec![0, 1],
                slop: 0,
                boost: 1.0,
            }),
            0
        );

        let leaf_views: Vec<_> = reader.leaves().collect();
        let leaves: Vec<&dyn LeafReaderView> = leaf_views
            .iter()
            .map(|leaf| leaf as &dyn LeafReaderView)
            .collect();
        let rewriter = MultiTermRewriter::new(&leaves, DEFAULT_MAX_CLAUSE_COUNT);
        for (field, want) in [(f_surrogate, 0), (f_fffd, 1)] {
            let query = Query::Prefix {
                prefix: Term {
                    field,
                    bytes: b"x".to_vec(),
                },
                boost: 1.0,
            };
            let rewritten = rewriter
                .rewrite(&query)
                .expect("rewrite")
                .expect("multi-term");
            assert_eq!(hits(&rewritten), want);
        }
    });
}

/// Items 1 & 3: `NodeTypeIndex` distinguishes `/t/a\ud800` from `/t/a\ufffd`
/// and preserves `filter.path` in plan text; spellcheck and suggest keep
/// lone surrogates in request text without U+FFFD replacement.
#[test]
fn node_type_and_auxiliary_requests_preserve_lone_surrogates() {
    let mut filter = Filter::new(
        &Selector {
            node_type: "nt:unstructured".to_owned(),
            node_type_name: Some("nt:unstructured".to_owned()),
            is_mixin: false,
            selector_name: "a".to_owned(),
            matches_all_types: false,
            supertypes: GenericJavaHashSet::new(),
            primary_types: GenericJavaHashSet::new(),
            mixin_types: GenericJavaHashSet::new(),
        },
        JavaText::new(),
        QueryOptions::default(),
    );
    let (segments, head) = crate::writer::content_edit::fixture::store(
        &standard_types(),
        vec![(
            "t",
            Node::default().child(
                "a\u{fffd}",
                Node::default().child(
                    "oak:index",
                    Node::default().child(
                        "nt",
                        Node::typed("oak:QueryIndexDefinition")
                            .string("type", "property")
                            .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"])
                            .child(":index", Node::default()),
                    ),
                ),
            ),
        )],
    );
    let super_root = NodeState::new(&segments, head);
    let root = super_root.child_node("root").expect("read").expect("root");
    let registry =
        crate::query::indexes::type_registry::TypeRegistry::new(&root).expect("registry");
    let cx = QueryContext {
        provider: &segments,
        root,
        settings: &Settings::IMAGE,
        node_types: &registry,
        data_store: None,
    };
    filter.primary_types.insert("nt:unstructured".to_owned());
    filter.path = JavaText::from_units(&[
        u16::from(b'/'),
        u16::from(b't'),
        u16::from(b'/'),
        u16::from(b'a'),
        0xD800,
        u16::from(b'/'),
        u16::from(b'b'),
    ]);
    filter.path_restriction = PathRestriction::AllChildren;
    // Root has no `oak:index`, so `cost` stays +∞; `is_indexed` itself
    // distinguishes `/t/a\ud800/b` from `/t/a\ufffd/b`.
    let plans = NodeTypeIndex.plans(&filter, &[], &cx).expect("plans");
    assert!(plans[0].simple_cost.expect("cost").is_infinite());
    let desc = NodeTypeIndex
        .plan_description(&plans[0], &cx)
        .expect("plan_description");
    assert_eq!(
        desc.printed(),
        "nodeType\n    path: /t/a?/b\n    primaryTypes: [nt:unstructured]\n    mixinTypes: []\n"
    );
    assert!(
        !crate::query::indexes::node_type::is_indexed(&root, &filter.path, &filter)
            .expect("is_indexed")
    );
    filter.path = JavaText::from("/t/a\u{fffd}/b");
    assert!(
        crate::query::indexes::node_type::is_indexed(&root, &filter.path, &filter)
            .expect("is_indexed")
    );

    let sc = spellcheck_query_units(&unescape("term=helo\\ud800").units()).expect("spellcheck");
    assert_eq!(JavaText::from_units(&sc), unescape("helo\\ud800"));

    let sg = suggest_query_units(&unescape("term=help a\\ud800").units())
        .expect("suggest")
        .expect("term");
    assert_eq!(JavaText::from_units(&sg), unescape("help a\\ud800"));
}
