//! The cursor against Oak's own `LucenePropertyIndex` in the pinned image.
//!
//! The oracle is `tests/fixtures/query-lucene-cursor/`: `CursorProbe.java`
//! has Oak 1.90.0's editors index the content (the async lane writing
//! `:data`, then a synchronous commit writing a hybrid definition's
//! `:property-index`), then plans and runs each query with
//! `LucenePropertyIndex.getPlans` and `query` themselves (`run.sh CASE`).
//! Each case's `definition.tsv` is the definition as Oak left it, every
//! hidden node but `:data` included, `data/` its `:data` files, and
//! `expected.tsv` the rows each query returned, with `jcr:score`, then the
//! count or the exception.
//!
//! * `hybrid`: `async = [async, sync]` with a synchronous `status`. The
//!   `:property-index` rows come first with score 0, then the Lucene rows;
//!   a node changed after the lane ran is in both, or in the stale one.
//! * `readlimit`: 110000 matching documents. `FulltextPathCursor` checks
//!   the read limit every 10000 rows, so the 110000th read throws after
//!   109999 rows.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::LucenePropertyIndex;
use crate::content::node::NodeState;
use crate::content::property::PropertyType as ContentType;
use crate::java_hash::GenericJavaHashSet;
use crate::java_number::double_to_string;
use crate::query::QueryError;
use crate::query::indexes::property::test_support::filter;
use crate::query::model::ast::Operator;
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{IndexRow, NodeTypeInfo, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture;
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, RecordWriter,
    sort_properties_for_template,
};

/// The definition's path in every case.
const DEFINITION: &str = "/oak:index/lucene";

/// A registry the cursor does not consult.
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
        .join("tests/fixtures/query-lucene-cursor/out")
        .join(case)
}

/// One node of `definition.tsv`: its properties (name, JCR type tag,
/// array, values) and children, in Oak's order.
#[derive(Default)]
struct Tree {
    properties: Vec<(String, u8, bool, Vec<String>)>,
    children: Vec<(String, Tree)>,
}

impl Tree {
    fn at(&mut self, path: &str) -> &mut Tree {
        let mut node = self;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            let found = node.children.iter().position(|(child, _)| child == name);
            let index = found.unwrap_or_else(|| {
                node.children.push((name.to_owned(), Tree::default()));
                node.children.len() - 1
            });
            node = &mut node.children[index].1;
        }
        node
    }
}

/// The definition as Oak left it.
fn definition_tree(case: &str) -> Tree {
    let text = std::fs::read_to_string(case_root(case).join("definition.tsv")).expect("the tree");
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

/// Writes `tree`, with `extra` children after its own.
fn write_tree(
    writer: &mut RecordWriter<MemorySegments>,
    tree: &Tree,
    extra: Vec<(String, RecordIdentifier)>,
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
    let mut children: Vec<(String, RecordIdentifier)> = tree
        .children
        .iter()
        .map(|(name, child)| (name.clone(), write_tree(writer, child, Vec::new())))
        .collect();
    children.extend(extra);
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

/// A store whose `/oak:index/lucene` is the case's definition and `:data`.
fn store(case: &str) -> (MemorySegments, RecordIdentifier) {
    let mut writer = fixture::writer();
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(case_root(case).join("data")).expect("data") {
        let entry = entry.expect("an entry");
        let name = entry.file_name().into_string().expect("a UTF-8 name");
        files.insert(name, std::fs::read(entry.path()).expect("a file"));
    }
    let mut directory = OakDirectoryWriter::new(&mut writer, 4096, DirectoryListing::Saved);
    for (name, bytes) in &files {
        directory
            .add_file(name, std::io::Cursor::new(bytes))
            .expect("a file");
    }
    let data = directory.finish().expect("a directory");
    let definition = write_tree(
        &mut writer,
        &definition_tree(case),
        vec![(":data".to_owned(), data)],
    );
    let index = writer
        .write_node(
            Some("nt:unstructured"),
            &[],
            &ChildNodesToWrite::One {
                name: "lucene".to_owned(),
                node: definition,
            },
            &[],
        )
        .expect("oak:index");
    let root = writer
        .write_node(
            Some("rep:root"),
            &[],
            &ChildNodesToWrite::One {
                name: "oak:index".to_owned(),
                node: index,
            },
            &[],
        )
        .expect("the root");
    (writer.finish().expect("the store"), root)
}

/// One query of `expected.tsv`: its value, its descendant restriction,
/// the rows (path and score text) and the end.
struct Expected {
    value: String,
    under: Option<String>,
    rows: Vec<(String, String)>,
    end: End,
}

#[derive(Debug, PartialEq)]
enum End {
    Rows(usize),
    Error(usize, String, String),
}

fn expected(case: &str) -> Vec<Expected> {
    let text = std::fs::read_to_string(case_root(case).join("expected.tsv")).expect("expected");
    let mut found: Vec<Expected> = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(5, '\t').collect();
        match fields[..] {
            ["query", value, under] => found.push(Expected {
                value: value.to_owned(),
                under: (under != "-").then(|| under.to_owned()),
                rows: Vec::new(),
                end: End::Rows(0),
            }),
            ["row", path, score] => found
                .last_mut()
                .expect("a query")
                .rows
                .push((path.to_owned(), score.to_owned())),
            ["end", count] => {
                found.last_mut().expect("a query").end = End::Rows(count.parse().expect("a count"));
            }
            ["error", count, class, message] => {
                found.last_mut().expect("a query").end = End::Error(
                    count.parse().expect("a count"),
                    class.to_owned(),
                    message.to_owned(),
                );
            }
            _ => panic!("a malformed line: {line}"),
        }
    }
    found
}

/// A row's path and its `jcr:score` as Java's `Double.toString`.
fn row_text(row: &IndexRow) -> (String, String) {
    let (_, value) = row
        .columns
        .iter()
        .find(|(name, _)| name == "jcr:score")
        .expect("a score column");
    let score = match value.as_ref().map(|value| &value.values[..]) {
        Some([Value::Double(score)]) => *score,
        other => panic!("not a double: {other:?}"),
    };
    (row.path.clone(), double_to_string(score))
}

/// The filter of one query: `status = value`, under `under` if given.
fn query_filter(value: &str, under: Option<&str>) -> Filter {
    let mut filter = match under {
        Some(path) => filter(PathRestriction::AllChildren, path),
        None => filter(PathRestriction::NoRestriction, "/"),
    };
    let value = PropertyValue::single(PropertyType::String, Value::String(value.into()));
    filter
        .restrict_property("status", Operator::Equal, Some(value), None, NO_STORE)
        .expect("restricted");
    filter
}

/// Runs every query of `case`; `kept` says which row numbers (from 1) the
/// probe printed.
fn answer_case(case: &str, kept: impl Fn(usize) -> bool) {
    let (segments, root) = store(case);
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &segments,
        root: NodeState::new(&segments, root),
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let index = LucenePropertyIndex::new(NO_STORE);
    let queries = expected(case);
    assert!(!queries.is_empty());
    for query in queries {
        let filter = query_filter(&query.value, query.under.as_deref());
        let plans = index.plans(&filter, &[], &cx).expect("plans");
        let [plan] = &plans[..] else {
            panic!("{} plans", plans.len());
        };
        assert_eq!(plan.plan_name, DEFINITION);
        let mut cursor = index.query(plan, &cx).expect("a cursor");
        let mut rows = Vec::new();
        let mut count = 0;
        let end = loop {
            match cursor.next_row() {
                Ok(Some(row)) => {
                    count += 1;
                    if kept(count) {
                        rows.push(row_text(&row));
                    }
                }
                Ok(None) => break End::Rows(count),
                Err(QueryError {
                    java_class,
                    message,
                    refusal: None,
                    ..
                }) => break End::Error(count, java_class, message.into_lossy()),
                Err(error) => panic!("refused: {error:?}"),
            }
        };
        let label = format!("{case} {} {:?}", query.value, query.under);
        assert_eq!(end, query.end, "{label}");
        assert_eq!(rows, query.rows, "{label}");
    }
}

#[test]
fn a_hybrid_definition_answers_its_property_rows_then_its_lucene_rows() {
    answer_case("hybrid", |_| true);
}

#[test]
fn the_read_limit_stops_the_lucene_cursor_as_oak_does() {
    answer_case("readlimit", |row| row <= 1000 || row > 109_000);
}
