//! Facets against the pinned image: QI §8.5 #6–#9 (F1 label order and
//! the ten-entry cut, F2 counts over every match, F3 label escaping, F4
//! statistical mode for an admin) and their neighbours.
//!
//! The oracle is `tests/fixtures/query-facets/`: `FacetProbe.java` has
//! oak-lucene 1.90.0's own `DefaultIndexWriter` write `:data` from facet
//! documents built as `LuceneDocumentMaker` builds them, then replays, for
//! each `query` line, what a row's facet columns read: `FacetHelper
//! .getFacets` with the plan's `oak.facet.fields`, the provider's cache
//! and `IndexResultRow.getValue`'s JSON (`run.sh CASE`). Case `auxiliary` is
//! `qi_auxiliary`'s facets subtree (`crates/froe-cli/tests/interop/query/
//! fixtures.rs`), `stat` its statistical subtree.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{
    FacetMode, FacetSettings, Facets, LabelCount, REP_FACET, facet_column, facet_columns,
    facet_json, jsop_encode, parse_facet_field, plan_facet_fields, string_to_path,
};
use crate::content::node::NodeState;
use crate::content::property::PropertyType as ContentType;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::search::api::{LeafReaderView, Query, Term};
use crate::index::lucene::search::reader::segment::MemoryDirectory;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::searcher::IndexSearcher;
use crate::java_hash::{GenericJavaHashSet, JavaListValuedHashMap};
use crate::query::QueryError;
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::ast::QueryOptions;
use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
use crate::query::model::index_api::{IndexPlan, IndexRow, NodeTypeInfo, QueryContext};
use crate::query::model::settings::Settings;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node};
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};

// ---------------------------------------------------------------------------
// The image's answers.

fn fixture_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/query-facets")
}

/// One `expected.tsv` line.
struct Expected {
    /// `oak.facet.fields`.
    fields: Vec<String>,
    /// The columns read.
    columns: Vec<String>,
    /// `all` or `term:FIELD=VALUE`.
    query: String,
    /// Per column: the JSON, `null`, or `!` and the exception.
    values: Vec<String>,
}

fn expected(case: &str) -> Vec<Expected> {
    let path = fixture_root().join("out").join(case).join("expected.tsv");
    let text = std::fs::read_to_string(path).expect("expected.tsv");
    text.lines()
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            let names: Vec<String> = columns[1].split(',').map(str::to_owned).collect();
            assert_eq!(columns.len(), 3 + names.len(), "{line}");
            Expected {
                fields: match columns[0] {
                    "-" => Vec::new(),
                    fields => fields.split(',').map(str::to_owned).collect(),
                },
                columns: names,
                query: columns[2].to_owned(),
                values: columns[3..]
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect(),
            }
        })
        .collect()
}

/// The case's dumped `:data`.
fn dumped(case: &str) -> BTreeMap<String, Vec<u8>> {
    let root = fixture_root().join("out").join(case).join("data");
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(&root).expect("the dumped :data") {
        let entry = entry.expect("an entry");
        let name = entry.file_name().into_string().expect("a UTF-8 name");
        if !name.starts_with('.') {
            files.insert(name, std::fs::read(entry.path()).expect("a file"));
        }
    }
    files
}

/// The settings the case's `facets` script lines give, as
/// `SecureFacetConfiguration` and `getNumberOfTopFacets` read them.
fn script_settings(case: &str) -> FacetSettings {
    let script =
        std::fs::read_to_string(fixture_root().join("scripts").join(case)).expect("script");
    let mut settings = FacetSettings::default();
    let mut sample_size = None;
    for line in script.lines() {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words.first() != Some(&"facets") {
            continue;
        }
        let long = || {
            words[2]
                .strip_prefix("L:")
                .expect("a long")
                .parse()
                .expect("a long")
        };
        match words[1] {
            "secure" => {
                settings.mode = match words[2] {
                    "statistical" => FacetMode::Statistical,
                    "insecure" | "false" => FacetMode::Insecure,
                    _ => FacetMode::Secure,
                }
            }
            "sampleSize" => sample_size = Some(long()),
            "topChildren" => settings.top_children = long(),
            other => panic!("an unknown facets setting {other}"),
        }
    }
    if settings.mode == FacetMode::Statistical {
        settings.sample_size = sample_size.filter(|size| *size > 0).unwrap_or(1000);
    }
    settings
}

/// The probe's query.
fn lucene_query(text: &str) -> Query {
    if text == "all" {
        return Query::MatchAll { boost: 1.0 };
    }
    let (field, value) = text
        .strip_prefix("term:")
        .and_then(|term| term.split_once('='))
        .expect("term:FIELD=VALUE");
    Query::Term {
        term: Term {
            field: field.into(),
            bytes: value.as_bytes().to_vec(),
        },
        boost: 1.0,
    }
}

/// What the probe prints for one column.
fn shown(value: Option<&PropertyValue>) -> String {
    match value {
        None => "null".to_owned(),
        Some(value) => match &value.values[..] {
            [Value::String(json)] => json.clone().into_lossy(),
            other => panic!("a facet column of {other:?}"),
        },
    }
}

/// Answers every line of `case` over its dumped `:data` and compares it
/// with the image.
fn answer_case(case: &str) {
    let directory = MemoryDirectory {
        files: dumped(case),
    };
    let reader = IndexReaderView::open(&directory)
        .expect("the reader")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, 1024);
    let settings = script_settings(case);
    let lines = expected(case);
    assert!(!lines.is_empty());
    for line in lines {
        let query = lucene_query(&line.query);
        let answer = facet_columns(&searcher, &query, &line.fields, settings, &line.columns);
        let answered: Vec<String> = match answer {
            Ok(values) => {
                let mut answered = Vec::new();
                for column in &line.columns {
                    let value = values
                        .iter()
                        .find(|(name, _)| name == column)
                        .map(|(_, value)| value.clone())
                        .expect("every column answered");
                    answered.push(shown(value.as_ref()));
                }
                answered
            }
            Err(error) => {
                // The first column read throws.
                assert!(error.refusal.is_none(), "{error:?}");
                vec![format!("!{}: {}", error.java_class, error.message.lossy())]
            }
        };
        let expected: Vec<String> = if answered.len() == 1 && answered[0].starts_with('!') {
            line.values[..1].to_vec()
        } else {
            line.values.clone()
        };
        assert_eq!(
            answered, expected,
            "{case}: {} {:?}",
            line.query, line.columns
        );
    }
}

/// QI §8.5 #6 (F1): `tags` over `qi_auxiliary`'s 30 nodes, ties by
/// label byte order, the ten-entry cut, a label with `"` and U+0001
/// (#8, F3) counted once; #7 (F2): the counts are over every document the
/// Lucene query matches, here the whole subtree and the `a`/`b` subsets.
#[test]
fn auxiliary_facets_match_the_image() {
    answer_case("auxiliary");
}

/// QI §8.5 #9 (F4): `facets/secure = statistical`, `sampleSize = 5`, 50
/// hits: the counts of an admin are exact.
#[test]
fn statistical_facets_of_an_admin_are_exact() {
    answer_case("stat");
}

/// Two segments with a deletion (global ordinals over merged terms),
/// single- and multi-valued dimensions, `topChildren = 3`, fields the
/// plan lacks or the index never wrote, no plan fields, no match, and a
/// column that parses to another field.
#[test]
fn edge_facets_match_the_image() {
    answer_case("edges");
}

/// Every escape `JsopBuilder` writes, and the default ten-entry cut.
#[test]
fn escaped_labels_match_the_image() {
    answer_case("labels");
}

/// SECURE mode reads each matching document's stored `:path`: a document
/// without one throws, wrapped by `getValue`.
#[test]
fn a_secure_count_over_a_document_without_a_path_throws() {
    answer_case("nopath");
}

/// INSECURE (a BOOLEAN `false`) reads no stored field.
#[test]
fn an_insecure_count_reads_no_path() {
    answer_case("modes");
}

/// STATISTICAL below its sample size counts as SECURE.
#[test]
fn a_statistical_count_below_its_sample_is_secure() {
    answer_case("sampled");
}

/// `topChildren = 0`: `getTopChildren` throws, the provider catches it.
#[test]
fn no_top_children_gives_no_facets() {
    answer_case("topzero");
}

// ---------------------------------------------------------------------------
// The feature through a store.

/// Writes `files` as an Oak directory node.
fn directory(
    writer: &mut crate::writer::record_writer::RecordWriter<MemorySegments>,
    files: &BTreeMap<String, Vec<u8>>,
) -> RecordIdentifier {
    let mut directory = OakDirectoryWriter::new(writer, 4096, DirectoryListing::Saved);
    for (name, bytes) in files {
        directory
            .add_file(name, std::io::Cursor::new(bytes))
            .expect("a file");
    }
    directory.finish().expect("a directory")
}

/// A store whose `/oak:index/lucene` is the probe's definition with
/// `facets` (its settings) and the case's `:data`.
fn store(case: &str, facets: &Node) -> (MemorySegments, RecordIdentifier) {
    let mut writer = fixture::writer();
    let data = directory(&mut writer, &dumped(case));
    let mut properties = Node::typed("nt:unstructured");
    for name in ["tags", "cat"] {
        properties = properties.child(
            name,
            Node::typed("nt:unstructured")
                .string("name", name)
                .boolean("propertyIndex", true)
                .boolean("facets", true),
        );
    }
    let rules = Node::typed("nt:unstructured").child(
        "nt:base",
        Node::typed("nt:unstructured").child("properties", properties),
    );
    let children = vec![
        (":data".to_owned(), data),
        ("facets".to_owned(), fixture::write(&mut writer, facets)),
        ("indexRules".to_owned(), fixture::write(&mut writer, &rules)),
    ];
    let mut properties = vec![
        PropertyToWrite {
            name: "type".to_owned(),
            property_type: ContentType::String,
            values: PropertyValuesToWrite::Single(writer.write_string("lucene").expect("type")),
        },
        PropertyToWrite {
            name: "compatVersion".to_owned(),
            property_type: ContentType::Long,
            values: PropertyValuesToWrite::Single(writer.write_string("2").expect("version")),
        },
    ];
    sort_properties_for_template(&mut properties);
    let definition = writer
        .write_node(
            Some("oak:QueryIndexDefinition"),
            &[],
            &ChildNodesToWrite::Many(children),
            &properties,
        )
        .expect("the definition");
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

/// No node types: facets never ask.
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

/// A filter with one `rep:facet` restriction per column, as
/// `SelectorImpl.createFilter` adds them.
fn filter(columns: &[&str]) -> Filter {
    let mut restrictions = JavaListValuedHashMap::new();
    for column in columns {
        let value = PropertyValue::single(PropertyType::String, Value::String((*column).into()));
        let mut restriction = PropertyRestriction::new(REP_FACET.to_owned());
        restriction.first = Some(value.clone());
        restriction.last = Some(value);
        restriction.first_including = true;
        restriction.last_including = true;
        restrictions.put(REP_FACET.into(), restriction);
    }
    Filter {
        selector_name: "a".to_owned(),
        node_type_name: Some("nt:base".to_owned()),
        is_mixin: false,
        matches_all_types: true,
        supertypes: GenericJavaHashSet::new(),
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
        path: "/".into(),
        path_restriction: PathRestriction::NoRestriction,
        path_plan: None,
        property_restrictions: restrictions,
        restriction_index: crate::query::model::filter::restrict::RestrictionIndex::default(),
        fulltext_conditions: Vec::new(),
        full_text_constraint: None,
        always_false: false,
        query_statement: crate::java_text::JavaText::default(),
        query_options: QueryOptions::default(),
        distinct: false,
        preparing: false,
    }
}

/// The definition's path in [`store`].
const DEFINITION: &str = "/oak:index/lucene";

/// Summarizes one row of `case` for `columns`, the settings read from the
/// definition's `facets` node.
fn summarize(case: &str, facets: &Node, columns: &[&str]) -> Result<IndexRow, QueryError> {
    let (segments, root) = store(case, facets);
    let root = NodeState::new(&segments, root);
    let node = root
        .child_node("oak:index")
        .expect("a read")
        .expect("oak:index")
        .child_node("lucene")
        .expect("a read")
        .expect("the definition");
    let definition = IndexDefinition::read(&node, DEFINITION).expect("the definition");
    let settings = FacetSettings::read(&node, DEFINITION).expect("the facet settings");
    let filter = filter(columns);
    let fields = plan_facet_fields(&filter, |field| field == "tags" || field == "cat")
        .expect("a plan")
        .expect("served");
    let facets = Facets::new(&definition, settings, fields);
    assert!(facets.wants(&filter));
    let plan = IndexPlan::new(DEFINITION.to_owned(), filter);
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &segments,
        root,
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let leaves: Vec<&dyn LeafReaderView> = Vec::new();
    let mut row = IndexRow {
        path: "/content/aux/stat/s00".to_owned(),
        columns: Vec::new(),
        is_virtual: false,
        failing_columns: Vec::new(),
    };
    let query = Query::MatchAll { boost: 1.0 };
    facets.summarize(&query, &plan, &leaves, &mut row, &cx)?;
    // A second row reads the cache.
    let mut second = IndexRow {
        path: "/content/aux/stat/s01".to_owned(),
        columns: Vec::new(),
        is_virtual: false,
        failing_columns: Vec::new(),
    };
    facets.summarize(&query, &plan, &leaves, &mut second, &cx)?;
    assert_eq!(row.columns, second.columns);
    Ok(row)
}

/// QI §8.5 #9 through the feature: the definition's `facets/secure` and
/// `sampleSize` read, `:data` opened from the store, the column set.
#[test]
fn the_feature_counts_from_the_store() {
    let facets = Node::typed("nt:unstructured")
        .string("secure", "statistical")
        .prop("sampleSize", ContentType::Long, "5");
    let row = summarize("stat", &facets, &["rep:facet(tags)"]).expect("the row");
    assert_eq!(
        row.columns,
        vec![(
            "rep:facet(tags)".to_owned(),
            Some(PropertyValue::single(
                PropertyType::String,
                Value::String(r#"{"s0":13,"s1":13,"s2":12,"s3":12}"#.into())
            ))
        )]
    );
}

/// The default (secure) mode over a document without `:path` throws
/// `getValue`'s `RuntimeException`; `topChildren` comes from the node.
#[test]
fn the_feature_raises_the_secure_read() {
    let error = summarize(
        "nopath",
        &Node::typed("nt:unstructured"),
        &["rep:facet(tags)"],
    )
    .expect_err("a document without :path");
    assert_eq!(error.java_class, "java.lang.RuntimeException");
    assert!(
        error
            .message
            .lossy()
            .starts_with("java.lang.NullPointerException: Cannot invoke"),
        "{error:?}"
    );
    let row = summarize(
        "edges",
        &Node::typed("nt:unstructured").prop("topChildren", ContentType::Long, "2"),
        &["rep:facet(cat)", "rep:facet(tags)"],
    )
    .expect("the row");
    let json: Vec<String> = row
        .columns
        .iter()
        .map(|(_, value)| shown(value.as_ref()))
        .collect();
    assert_eq!(json, [r#"{"x":3,"y":1}"#, r#"{"a":3,"c":3}"#]);
}

// ---------------------------------------------------------------------------
// The pieces.

#[test]
fn settings_default_without_a_facets_node() {
    assert_eq!(
        FacetSettings::default(),
        FacetSettings {
            mode: FacetMode::Secure,
            sample_size: -1,
            top_children: 10,
        }
    );
}

#[test]
fn a_facet_column_parses_to_its_property() {
    assert_eq!(
        parse_facet_field("rep:facet(tags)").expect("parsed"),
        "tags"
    );
    assert_eq!(parse_facet_field("rep:facet()").expect("parsed"), "");
    assert_eq!(parse_facet_field("rep:facet(a)x").expect("parsed"), "a)");
    assert_eq!(
        facet_column("jcr:content/tags"),
        "rep:facet(jcr:content/tags)"
    );
    for (column, message) in [
        ("rep:facet", "Range [10, 8) out of bounds for length 9"),
        ("rep:facetx", "Range [10, 9) out of bounds for length 10"),
    ] {
        let error = parse_facet_field(column).expect_err(column);
        assert_eq!(
            error.java_class,
            "java.lang.StringIndexOutOfBoundsException"
        );
        assert_eq!(error.message, message);
    }
    // A supplementary character cut in half.
    assert_eq!(
        parse_facet_field("rep:facet(a\u{1f600}").expect("parsed"),
        "a\u{fffd}"
    );
}

#[test]
fn the_plan_opts_out_for_a_property_without_facets() {
    let both = filter(&["rep:facet(tags)", "rep:facet(cat)"]);
    assert_eq!(
        plan_facet_fields(&both, |_| true).expect("a plan"),
        Some(vec!["tags".to_owned(), "cat".to_owned()])
    );
    assert_eq!(
        plan_facet_fields(&both, |field| field == "tags").expect("a plan"),
        None
    );
    assert_eq!(
        plan_facet_fields(&filter(&[]), |_| false).expect("a plan"),
        Some(Vec::new())
    );
    assert!(plan_facet_fields(&filter(&["rep:facet"]), |_| true).is_err());
}

#[test]
fn paths_split_and_unescape_as_facets_config_does() {
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    assert_eq!(string_to_path(&[]), Vec::<Vec<u16>>::new());
    assert_eq!(
        string_to_path(&units("tags\u{1f}a\u{1e}\u{1f}b")),
        vec![units("tags"), units("a\u{1f}b")]
    );
    assert_eq!(
        string_to_path(&units("a\u{1f}b\u{1f}c")),
        vec![units("a"), units("b"), units("c")]
    );
    assert_eq!(string_to_path(&units("\u{1f}")), vec![units(""), units("")]);
}

#[test]
fn jsop_escapes_broken_surrogates_only_with_a_high_one() {
    let encode = |units: &[u16]| {
        let mut out = Vec::new();
        jsop_encode(units, &mut out);
        out
    };
    let text = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    // A lone high surrogate is escaped, a pair kept.
    assert_eq!(encode(&[0xd800, 0x61]), text("\"\\ud800a\""));
    assert_eq!(encode(&[0xd83d, 0xde00]), vec![0x22, 0xd83d, 0xde00, 0x22]);
    // A lone low surrogate alone is kept raw; with something to escape it
    // is escaped too.
    assert_eq!(encode(&[0xdc00]), vec![0x22, 0xdc00, 0x22]);
    assert_eq!(encode(&[0xdc00, 0x22]), text("\"\\udc00\\\"\""));
    assert_eq!(encode(&[0x1f]), text("\"\\u001f\""));
    assert_eq!(encode(&[]), text("\"\""));
    let facets: Vec<LabelCount> = vec![(text("a"), 3), (text("b\"c"), 1)];
    assert_eq!(facet_json(&facets), r#"{"a":3,"b\"c":1}"#);
    assert_eq!(facet_json(&[]), "{}");
}

/// A `topChildren` past froe's bound on Lucene's queue is refused as
/// `R-query-heap`, but only once some label is counted (the queue is
/// created lazily).
#[test]
fn a_huge_top_children_is_refused() {
    let directory = MemoryDirectory {
        files: dumped("edges"),
    };
    let reader = IndexReaderView::open(&directory)
        .expect("the reader")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, 1024);
    let settings = FacetSettings {
        top_children: (1 << 26) + 1,
        ..FacetSettings::default()
    };
    let fields = ["tags".to_owned()];
    let columns = ["rep:facet(tags)".to_owned()];
    let all = Query::MatchAll { boost: 1.0 };
    let error = facet_columns(&searcher, &all, &fields, settings, &columns).expect_err("refused");
    assert_eq!(error.refusal, Some("R-query-heap"));
    let none = lucene_query("term:k=9");
    let values = facet_columns(&searcher, &none, &fields, settings, &columns).expect("no label");
    assert_eq!(values, vec![("rep:facet(tags)".to_owned(), None)]);
}

/// Past oak-lucene's `ArrayUtil.MAX_ARRAY_LENGTH` (`Integer.MAX_VALUE -
/// 256`), Lucene's queue throws `IllegalArgumentException` instead of
/// allocating, which Oak catches: the column is `null`, not refused
/// (probe `query-facets/heap`).
#[test]
fn a_top_children_past_the_array_limit_is_null() {
    let directory = MemoryDirectory {
        files: dumped("edges"),
    };
    let reader = IndexReaderView::open(&directory)
        .expect("the reader")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, 1024);
    let fields = ["tags".to_owned()];
    let columns = ["rep:facet(tags)".to_owned()];
    let all = Query::MatchAll { boost: 1.0 };
    for top_children in [i32::MAX - 255, i32::MAX] {
        let settings = FacetSettings {
            top_children,
            ..FacetSettings::default()
        };
        let values = facet_columns(&searcher, &all, &fields, settings, &columns).expect("null");
        assert_eq!(values, vec![("rep:facet(tags)".to_owned(), None)]);
    }
    let settings = FacetSettings {
        top_children: i32::MAX - 256,
        ..FacetSettings::default()
    };
    let error = facet_columns(&searcher, &all, &fields, settings, &columns).expect_err("refused");
    assert_eq!(error.refusal, Some("R-query-heap"));
}
