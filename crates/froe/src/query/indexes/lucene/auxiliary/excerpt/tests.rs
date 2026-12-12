//! Lucene excerpts against Oak's own `LucenePropertyIndex` in the pinned
//! image: QI §8.5 #1–#5.
//!
//! The oracle is `tests/fixtures/query-lucene-excerpts/`:
//! `ExcerptProbe.java` has Oak 1.90.0's editors index each case's content
//! (a reindex of the async lane writing `:data`), then plans and runs each
//! query with `LucenePropertyIndex.getPlans` and `query`, its filter
//! carrying the full-text constraint and one `rep:excerpt` restriction per
//! column (`run.sh CASE`). `expected.tsv` holds every row's path and
//! column values, read through `IndexRow.getValue`, and the OAK-318 value
//! `SimpleExcerptProvider.getExcerpt(PropertyValue)` makes of a selected
//! `rep:excerpt`.
//!
//! * `fallback` (#1): nothing is `useInExcerpt`; only the binaries'
//!   extracted `:fulltext` is stored, so the weighted-span highlighter
//!   answers, and a node without a binary answers `""`.
//! * `stored` (#2–#4): `useInExcerpt` properties; a node column comes from
//!   the postings highlighter, brackets included, a property column from
//!   the fallback highlighter, and a mixed request leaves the property
//!   column null. A multi-valued property highlights as `[null]` in the
//!   postings step and falls back; a prefix query's postings answer only
//!   counts when the stored text itself holds `<b>`.
//! * Both: a column `rep:excerptX` throws `getExcerpt`'s
//!   `StringIndexOutOfBoundsException`, which `loadDocs` swallows (no
//!   rows).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::content::node::NodeState;
use crate::content::property::PropertyType as ContentType;
use crate::java_hash::GenericJavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::lucene::cursor::LucenePropertyIndex;
use crate::query::indexes::property::test_support::filter;
use crate::query::language::fulltext::excerpt::index_excerpt;
use crate::query::language::fulltext::full_text_constraint_str as full_text_constraint;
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

use super::{REP_EXCERPT, arrays_to_string, substring};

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
        .join("tests/fixtures/query-lucene-excerpts/out")
        .join(case)
}

// ---------------------------------------------------------------------------
// The store: the definition as Oak left it, with its `:data`.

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
    let mut node = |name: &str, primary: &str, child: RecordIdentifier| {
        writer
            .write_node(
                Some(primary),
                &[],
                &ChildNodesToWrite::One {
                    name: name.to_owned(),
                    node: child,
                },
                &[],
            )
            .expect("a node")
    };
    let index = node("lucene", "nt:unstructured", definition);
    let root = node("oak:index", "rep:root", index);
    (writer.finish().expect("the store"), root)
}

// ---------------------------------------------------------------------------
// The image's answers.

/// One query of `expected.tsv`.
#[derive(Debug, Default)]
struct Expected {
    property: Option<String>,
    text: String,
    columns: Vec<String>,
    /// Each row's path, its columns (`V…` or `N`) and its OAK-318 value.
    rows: Vec<(String, Vec<String>, Option<String>)>,
    end: String,
}

fn expected(case: &str) -> Vec<Expected> {
    let text = std::fs::read_to_string(case_root(case).join("expected.tsv")).expect("expected");
    let mut found: Vec<Expected> = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(4, '\t').collect();
        match fields[..] {
            ["query", property, text, columns] => found.push(Expected {
                property: (property != "-").then(|| property.to_owned()),
                text: text.to_owned(),
                columns: columns.split('|').map(str::to_owned).collect(),
                ..Expected::default()
            }),
            ["row", path] => {
                found
                    .last_mut()
                    .expect("a query")
                    .rows
                    .push((path.to_owned(), Vec::new(), None));
            }
            ["col", _, value] => found
                .last_mut()
                .and_then(|query| query.rows.last_mut())
                .expect("a row")
                .1
                .push(value.to_owned()),
            ["oak318", value] => {
                found
                    .last_mut()
                    .and_then(|query| query.rows.last_mut())
                    .expect("a row")
                    .2 = Some(value.to_owned());
            }
            ["end" | "error", ..] => {
                found.last_mut().expect("a query").end = line.to_owned();
            }
            _ => panic!("a malformed line: {line}"),
        }
    }
    found
}

/// The probe's escaping: every UTF-16 unit outside printable ASCII, and
/// `\`, as `\uXXXX`.
fn escape(text: &str) -> String {
    let mut escaped = String::new();
    for unit in text.encode_utf16() {
        match char::from_u32(u32::from(unit)) {
            Some(c) if (' '..='~').contains(&c) && c != '\\' => escaped.push(c),
            _ => {
                let _ = write!(escaped, "\\u{unit:04x}");
            }
        }
    }
    escaped
}

fn string(value: &str) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(value.into()))
}

/// The probe's filter: the full-text constraint, then one `rep:excerpt`
/// restriction per column, as `SelectorImpl.createFilter` adds them.
fn query_filter(query: &Expected) -> Filter {
    let mut filter = filter(PathRestriction::NoRestriction, "/");
    filter.full_text_constraint = Some(
        full_text_constraint(
            query.property.as_deref(),
            &query.text,
            &format!("'{}'", query.text),
            &Settings::IMAGE,
        )
        .expect("Oak's parser accepts it"),
    );
    for column in &query.columns {
        filter
            .restrict_property(
                REP_EXCERPT,
                Operator::Equal,
                Some(string(column)),
                None,
                NO_STORE,
            )
            .expect("restricted");
    }
    filter
}

/// A column of `row` as the probe prints it: `V` and the escaped value,
/// or `N` for null (a column the index did not set).
fn column_text(row: &IndexRow, column: &str) -> String {
    match row.columns.iter().find(|(name, _)| name == column) {
        Some((_, Some(value))) => match &value.values[..] {
            [Value::String(text)] => format!("V{}", escape(text.lossy())),
            other => panic!("not a string: {other:?}"),
        },
        _ => "N".to_owned(),
    }
}

/// Runs every query of `case` through `LucenePropertyIndex` and compares
/// the rows, their excerpt columns and the OAK-318 values.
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
    let index = LucenePropertyIndex::new(NO_STORE);
    let queries = expected(case);
    assert!(!queries.is_empty());
    for query in queries {
        let label = format!(
            "{case} {:?} {} {:?}",
            query.property, query.text, query.columns
        );
        let filter = query_filter(&query);
        let plans = index.plans(&filter, &[], &cx).expect("plans");
        let [plan] = &plans[..] else {
            panic!("{label}: {} plans", plans.len());
        };
        assert_eq!(plan.plan_name, DEFINITION);
        let mut cursor = index.query(plan, &cx).expect("a cursor");
        let mut rows = Vec::new();
        let end = loop {
            match cursor.next_row() {
                Ok(Some(row)) => {
                    let columns = query
                        .columns
                        .iter()
                        .map(|column| column_text(&row, column))
                        .collect();
                    let oak318 = row
                        .columns
                        .iter()
                        .find(|(name, _)| name == REP_EXCERPT)
                        .and_then(|(_, value)| value.as_ref())
                        .filter(|_| query.columns.iter().any(|column| column == REP_EXCERPT))
                        .map(
                            |value| match &index_excerpt(value).expect("a string").values[..] {
                                [Value::String(text)] => escape(text.lossy()),
                                other => panic!("not a string: {other:?}"),
                            },
                        );
                    rows.push((row.path.clone(), columns, oak318));
                }
                Ok(None) => break format!("end\t{}", rows.len()),
                Err(QueryError {
                    java_class,
                    message,
                    refusal: None,
                    ..
                }) => break format!("error\t{}\t{java_class}\t{}", rows.len(), message.lossy()),
                Err(error) => panic!("{label}: refused: {error:?}"),
            }
        };
        assert_eq!(rows, query.rows, "{label}");
        assert_eq!(end, query.end, "{label}");
    }
}

// ---------------------------------------------------------------------------
// QI §8.5 #1–#5 against the image.

/// QI §8.5 #1 (E1) and the fallback highlighter's other paths: the stored
/// `:fulltext` of a binary, a prefix and a phrase, and a node with nothing
/// stored (`""`); #5 (E5) on each.
#[test]
fn node_excerpts_come_from_the_fallback_highlighter_over_stored_full_text() {
    answer_case("fallback");
}

/// QI §8.5 #2 (E2), #3 (E3), #4 (E4) and #5 (E5): property excerpts from
/// the fallback highlighter, node excerpts from the postings highlighter
/// with `Arrays.toString`'s brackets, the mixed request's null property
/// column, the `[null]` of a multi-valued field, and the `HashMap` order
/// that picks a node excerpt among several highlighted fields.
#[test]
fn stored_excerpts_follow_the_postings_highlighter_and_its_quirks() {
    answer_case("stored");
}

// ---------------------------------------------------------------------------
// The Java pieces.

#[test]
fn column_names_are_cut_as_java_substring_cuts_them() {
    assert_eq!(
        substring("rep:excerpt(jcr:title)", 12).expect("a name"),
        "jcr:title"
    );
    assert_eq!(substring("rep:excerpt(.)", 12).expect("a name"), ".");
    assert_eq!(substring("rep:excerpt()", 12).expect("a name"), "");
    let error = substring("rep:excerptX", 12).expect_err("reversed");
    assert_eq!(
        error.java_class,
        "java.lang.StringIndexOutOfBoundsException"
    );
    assert_eq!(error.message, "Range [12, 11) out of bounds for length 12");
}

#[test]
fn snippets_print_as_arrays_to_string() {
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    assert_eq!(arrays_to_string(&[None]), units("[null]"));
    assert_eq!(
        arrays_to_string(&[Some(units("a <b>b</b>")), None]),
        units("[a <b>b</b>, null]")
    );
}
