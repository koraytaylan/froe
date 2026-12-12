//! compatVersion 1 against Oak's own `AggregateIndex` and `LuceneIndex` in
//! the pinned image.
//!
//! The oracle is `tests/fixtures/query-lucene-compat/`: `CompatProbe.java`
//! has Oak 1.90.0's async lane index the content under the compatVersion 1
//! definition `/oak:index/v1` (`:data` and `:suggest-data`), then plans and
//! runs each query with `AggregateIndex` over `LuceneIndex` (Sling's
//! `nt:file` → `jcr:content` aggregator) or with the `LuceneIndex` alone
//! (`run.sh CASE`). `definition.tsv` is the definition as Oak left it,
//! `content.tsv` the `/content` tree, `data/` and `suggest/` the two
//! directories' files, and `expected.tsv` each query's plan text, rows
//! (path, `jcr:score`, virtual, the excerpt and the helper columns) and
//! end.
//!
//! * `words`: a non-empty excerpt from a file's extracted binary (the one
//!   `:fulltext` a V1 definition stores), aggregated to the file; a
//!   composite condition's plans; spellcheck and suggest words; native
//!   values given as strings, as `CAST(… AS BINARY)` (`StringBasedBlob`,
//!   its string) and bound (a record id, parsed on the field `""`).
//! * `short`: a custom analyzer drops the suggestion `cat`, so the
//!   spellcheck re-check searches a `null` query: the
//!   `NullPointerException` escapes the cursor, through the aggregation
//!   too.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use super::AggregateLuceneIndex;
use super::tests::filter;
use crate::content::node::NodeState;
use crate::content::property::PropertyType as ContentType;
use crate::java_hash::GenericJavaHashSet;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::model::ast::Operator;
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{Cursor, IndexRow, NodeTypeInfo, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{BinaryReference, PropertyType, PropertyValue, Value};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture;
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter,
    sort_properties_for_template,
};

/// The definition's path in every case.
const DEFINITION: &str = "/oak:index/v1";

/// A registry the index does not consult.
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

fn case_root(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/query-lucene-compat/out")
        .join(case)
}

/// One child of a dumped node: a node, or (at the definition's root) a
/// Lucene directory written from the case's files.
enum Child {
    Node(Tree),
    Directory(&'static str),
}

/// One dumped node: its properties (name, JCR type tag, array, values)
/// and children, in Oak's order.
#[derive(Default)]
struct Tree {
    properties: Vec<(String, u8, bool, Vec<String>)>,
    children: Vec<(String, Child)>,
}

impl Tree {
    fn at(&mut self, path: &str) -> &mut Tree {
        let mut node = self;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            let found = node.children.iter().position(|(child, _)| child == name);
            let index = found.unwrap_or_else(|| {
                node.children
                    .push((name.to_owned(), Child::Node(Tree::default())));
                node.children.len() - 1
            });
            node = match &mut node.children[index].1 {
                Child::Node(tree) => tree,
                Child::Directory(_) => panic!("a directory has no children"),
            };
        }
        node
    }
}

/// A dumped tree (`definition.tsv` or `content.tsv`).
fn read_tree(case: &str, file: &str) -> Tree {
    let text = std::fs::read_to_string(case_root(case).join(file)).expect("the tree");
    let mut tree = Tree::default();
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        match fields[..] {
            ["N", path] => {
                tree.at(path);
            }
            ["P", path, name, tag, array, ref values @ ..] => {
                tree.at(path).properties.push((
                    name.to_owned(),
                    tag.parse().expect("a type tag"),
                    array == "1",
                    values.iter().map(|value| (*value).to_owned()).collect(),
                ));
            }
            ["D", name, _] => {
                let directory = match name {
                    ":data" => "data",
                    ":suggest-data" => "suggest",
                    other => panic!("an unexpected directory {other}"),
                };
                tree.children
                    .push((name.to_owned(), Child::Directory(directory)));
            }
            _ => panic!("a malformed line: {line}"),
        }
    }
    tree
}

/// `PropertyType.valueFromName` of a JCR type tag.
fn content_type(tag: u8) -> ContentType {
    match tag {
        1 => ContentType::String,
        3 => ContentType::Long,
        4 => ContentType::Double,
        5 => ContentType::Date,
        6 => ContentType::Boolean,
        7 => ContentType::Name,
        8 => ContentType::Path,
        other => panic!("an unexpected type {other}"),
    }
}

/// The case's directory `name` (`data` or `suggest`) as an `OakDirectory`.
fn write_directory(
    writer: &mut RecordWriter<MemorySegments>,
    case: &str,
    name: &str,
) -> RecordIdentifier {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(case_root(case).join(name)).expect("a directory") {
        let entry = entry.expect("an entry");
        let file = entry.file_name().into_string().expect("a UTF-8 name");
        files.insert(file, std::fs::read(entry.path()).expect("a file"));
    }
    let mut directory = OakDirectoryWriter::new(writer, 4096, DirectoryListing::Saved);
    for (file, bytes) in &files {
        directory
            .add_file(file, std::io::Cursor::new(bytes))
            .expect("a file");
    }
    directory.finish().expect("a directory")
}

/// Writes `tree`.
fn write_tree(
    writer: &mut RecordWriter<MemorySegments>,
    case: &str,
    tree: &Tree,
) -> RecordIdentifier {
    let mut primary = None;
    let mut properties = Vec::new();
    for (name, tag, array, values) in &tree.properties {
        if name == "jcr:primaryType" {
            primary = Some(values[0].clone());
            continue;
        }
        let records: Vec<RecordIdentifier> = values
            .iter()
            .map(|value| writer.write_string(value).expect("a value"))
            .collect();
        properties.push(PropertyToWrite {
            name: name.clone(),
            property_type: content_type(*tag),
            values: if *array {
                PropertyValuesToWrite::Multiple(records)
            } else {
                PropertyValuesToWrite::Single(records[0])
            },
        });
    }
    sort_properties_for_template(&mut properties);
    let children: Vec<(String, RecordIdentifier)> = tree
        .children
        .iter()
        .map(|(name, child)| {
            let node = match child {
                Child::Node(child) => write_tree(writer, case, child),
                Child::Directory(directory) => write_directory(writer, case, directory),
            };
            (name.clone(), node)
        })
        .collect();
    let children = match children.len() {
        0 => ChildNodesToWrite::Zero,
        1 => {
            let (name, node) = children.into_iter().next().expect("one child");
            ChildNodesToWrite::One { name, node }
        }
        _ => ChildNodesToWrite::Many(children),
    };
    writer
        .write_node(primary.as_deref(), &[], &children, &properties)
        .expect("a node")
}

/// A store whose `/oak:index/v1` and `/content` are the case's.
fn store(case: &str) -> (MemorySegments, RecordIdentifier) {
    let mut writer = fixture::writer();
    let definition = write_tree(&mut writer, case, &read_tree(case, "definition.tsv"));
    let content = write_tree(&mut writer, case, &read_tree(case, "content.tsv"));
    let index = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &ChildNodesToWrite::One {
                name: "v1".to_owned(),
                node: definition,
            },
            &[],
        )
        .expect("oak:index");
    let root = writer
        .write_node(
            Some("rep:root"),
            &[],
            &ChildNodesToWrite::Many(vec![
                ("oak:index".to_owned(), index),
                ("content".to_owned(), content),
            ]),
            &[],
        )
        .expect("the root");
    (writer.finish().expect("the store"), root)
}

/// One query of `expected.tsv`.
#[derive(Default)]
struct Expected {
    /// `aggregate` or `lucene`.
    kind: String,
    /// The `contains(*, …)` text.
    text: String,
    /// `-`, or `S:`/`C:`/`B:` and the native text.
    native: String,
    /// Whether `rep:excerpt IS NOT NULL` is restricted.
    excerpt: bool,
    /// The plan text (escaped), `-` when not compared.
    plan: String,
    /// Each row's line and its column lines, as printed.
    lines: Vec<String>,
}

fn expected(case: &str) -> Vec<Expected> {
    let text = std::fs::read_to_string(case_root(case).join("expected.tsv")).expect("expected");
    let mut found: Vec<Expected> = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(2, '\t').collect();
        match fields[..] {
            ["query", rest] => {
                let parts: Vec<&str> = rest.split('\t').collect();
                let [kind, text, native, excerpt] = parts[..] else {
                    panic!("a malformed query: {line}");
                };
                found.push(Expected {
                    kind: kind.to_owned(),
                    text: text.to_owned(),
                    native: native.to_owned(),
                    excerpt: excerpt == "1",
                    ..Expected::default()
                });
            }
            ["plan", plan] => found.last_mut().expect("a query").plan = plan.to_owned(),
            _ => found
                .last_mut()
                .expect("a query")
                .lines
                .push(line.to_owned()),
        }
    }
    found
}

/// The probe's `escape`: every UTF-16 unit outside printable ASCII, and
/// `\`, as `\uXXXX`.
fn escape(text: &str) -> String {
    let mut out = String::new();
    for unit in text.encode_utf16() {
        if (0x20..=0x7e).contains(&unit) && unit != u16::from(b'\\') {
            out.push(char::from(u8::try_from(unit).expect("ASCII")));
        } else {
            let _ = write!(out, "\\u{unit:04x}");
        }
    }
    out
}

/// The query's filter: `contains(*, text)`, the native restriction and
/// `rep:excerpt IS NOT NULL`, as the probe restricts them.
fn query_filter(query: &Expected) -> Filter {
    let mut filter = filter(None, &query.text);
    if query.native != "-" {
        let (form, body) = query.native.split_at(2);
        let value = match form {
            "S:" => PropertyValue::single(PropertyType::String, Value::String(body.into())),
            "C:" => PropertyValue::single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Bytes(body.as_bytes().to_vec())),
            ),
            "B:" => PropertyValue::single(
                PropertyType::Binary,
                Value::Binary(BinaryReference::Created(body.as_bytes().to_vec())),
            ),
            other => panic!("an unexpected form {other}"),
        };
        filter
            .restrict_property(
                "native*lucene",
                Operator::Equal,
                Some(value),
                None,
                NO_STORE,
            )
            .expect("restricted");
    }
    if query.excerpt {
        filter
            .restrict_property("rep:excerpt", Operator::NotEqual, None, None, NO_STORE)
            .expect("restricted");
    }
    filter
}

/// A row's lines as the probe prints them.
fn row_lines(row: &IndexRow, excerpt: bool, lines: &mut Vec<String>) {
    let column = |name: &str| {
        row.columns
            .iter()
            .find(|(column, _)| column == name)
            .and_then(|(_, value)| value.as_ref())
            .map(|value| value.values.as_slice())
    };
    let score = match column("jcr:score") {
        Some([Value::Double(score)]) => double_to_string(*score),
        other => panic!("not a score: {other:?}"),
    };
    lines.push(format!(
        "row\t{}\t{score}\t{}",
        row.path,
        u8::from(row.is_virtual)
    ));
    let mut names = Vec::new();
    if excerpt {
        names.push("rep:excerpt");
    }
    if row.is_virtual {
        names.extend(["rep:spellcheck()", "rep:suggest()"]);
    }
    for name in names {
        let value = match column(name) {
            Some([Value::String(text)]) => format!("V{}", escape(text.lossy())),
            None => "N".to_owned(),
            other => panic!("not a string: {other:?}"),
        };
        lines.push(format!("col\t{name}\t{value}"));
    }
}

/// Runs every query of `case` and compares it with the probe's answer.
fn answer_case(case: &str) {
    let (segments, root) = store(case);
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &segments,
        root: NodeState::new(&segments, root),
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let index = AggregateLuceneIndex::new(NO_STORE);
    let queries = expected(case);
    assert!(!queries.is_empty());
    for query in queries {
        let label = format!("{case} {} {} {}", query.kind, query.text, query.native);
        let filter = query_filter(&query);
        let mut cursor: Box<dyn Cursor + '_> = if query.kind == "aggregate" {
            let plans = index.plans(&filter, &[], &cx).expect("plans");
            let [plan] = &plans[..] else {
                panic!("{label}: {} plans", plans.len());
            };
            if query.plan != "-" {
                let text = index.plan_description(plan, &cx).expect("a plan text");
                assert_eq!(escape(text.lossy()), query.plan, "{label}");
            }
            index.query(plan, &cx).expect("a cursor")
        } else {
            if query.plan != "-" {
                let text = index
                    .lucene_description(&filter, DEFINITION, &cx)
                    .expect("a plan text");
                assert_eq!(escape(text.lossy()), query.plan, "{label}");
            }
            Box::new(
                index
                    .lucene_rows(&filter, DEFINITION, &cx)
                    .expect("a cursor"),
            )
        };
        let mut lines = Vec::new();
        let mut count = 0;
        loop {
            match cursor.next_row() {
                Ok(Some(row)) => {
                    count += 1;
                    row_lines(&row, query.excerpt, &mut lines);
                }
                Ok(None) => {
                    lines.push(format!("end\t{count}"));
                    break;
                }
                Err(QueryError {
                    java_class,
                    message,
                    refusal: None,
                    ..
                }) => {
                    lines.push(format!(
                        "error\t{count}\t{java_class}\t{}",
                        escape(message.lossy())
                    ));
                    break;
                }
                Err(error) => panic!("{label}: refused: {error:?}"),
            }
        }
        assert_eq!(lines, query.lines, "{label}");
    }
}

#[test]
fn compat_version_one_answers_excerpts_words_and_native_binaries_as_oak_does() {
    answer_case("words");
}

#[test]
fn a_spellcheck_suggestion_the_analyzer_drops_throws_oak_s_null_pointer() {
    answer_case("short");
}
