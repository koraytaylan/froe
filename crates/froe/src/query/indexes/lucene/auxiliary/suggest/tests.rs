//! Suggest against the pinned image: QI §8.5 #12's `suggest('qu')`
//! (`textgrams`) and `suggest('quick bro')` (a `MUST` term and a prefix),
//! with the request parsing, the ten-hit cut, the ACL re-check of a
//! suggestion whose document was deleted, `suggestAnalyzed`, the
//! `:ancestors` clause and a definition without `:suggest-data`.
//!
//! The oracle is `tests/fixtures/query-suggest/`: `SuggestProbe.java` has
//! oak-lucene 1.90.0's own `DefaultIndexWriter` write `:data` and
//! `:suggest-data` for each script, then replays `LucenePropertyIndex`'s
//! suggest branch over them in the image (`run.sh CASE`). `expected.tsv`
//! holds, per native string, the lookup's results, the rows emitted and the
//! exception `loadDocs` would catch. The tests store the dumped directories
//! under a definition as Oak stores them and answer each string through
//! [`LuceneFeature::virtual_rows`].
//!
//! The rest checks what Oak-built indexes cannot show: the segment-local
//! ids of a suggester of two segments, phrase re-checks, and Lucene's
//! lenient UTF-8 decoding.

use std::collections::BTreeMap;
use std::path::Path;

use super::{
    KeyQuery, LookupResult, Suggest, java_split, key_query, lookup, phrase_documents,
    suggest_query, utf8_to_utf16,
};
use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::external_sort::{RunLocation, SortBudget};
use crate::index::definition::IndexDefinition;
use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings, TokenStreamResult};
use crate::index::lucene::codec::postings::IndexOptions;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::incremental::{
    MergePolicyChoice, SessionPlaces, WriterCall, WriterSettings, run_session,
};
use crate::index::lucene::search::api::LeafReaderView;
use crate::index::lucene::search::reader::segment::MemoryDirectory;
use crate::index::lucene::search::reader::view::{IndexReaderView, LeafView, open_index_directory};
use crate::index::lucene::writer::{DocValue, Document, Field, SegmentCodec, StoredValue, Token};
use crate::java_hash::{GenericJavaHashSet, JavaListValuedHashMap};
use crate::query::indexes::lucene::LuceneFeature;
use crate::query::model::ast::QueryOptions;
use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
use crate::query::model::index_api::{IndexPlan, IndexRow, NodeTypeInfo, QueryContext};
use crate::query::model::settings::Settings;
use crate::query::model::values::{PropertyValue, Value};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node};
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};

/// `IndexDefinition.getFunctionName()` of the probe's definition: full-text
/// enabled, no `functionName`.
const FUNCTION: &str = "native*lucene";

// ---------------------------------------------------------------------------
// The image's answers.

/// One `expected.tsv` line.
struct Expected {
    /// The descendant restriction's path, if any.
    under: Option<String>,
    /// The native string.
    request: String,
    /// The lookup's results.
    lookup: Vec<(String, i64)>,
    /// The rows emitted.
    rows: Vec<(String, i64)>,
    /// Whether `loadDocs` caught an exception.
    failed: bool,
}

/// `key=weight|…`.
fn pairs(column: &str) -> Vec<(String, i64)> {
    if column.is_empty() {
        return Vec::new();
    }
    column
        .split('|')
        .map(|pair| {
            let (key, weight) = pair.rsplit_once('=').expect("key=weight");
            (key.to_owned(), weight.parse().expect("a weight"))
        })
        .collect()
}

fn case_root(case: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/query-suggest/out")
        .join(case)
}

fn expected(case: &str) -> Vec<Expected> {
    let text = std::fs::read_to_string(case_root(case).join("expected.tsv")).expect("expected.tsv");
    text.lines()
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            assert_eq!(columns.len(), 4, "{line}");
            let (under, request) = match columns[0].split_once(' ') {
                Some((under, request)) if under.starts_with('/') => {
                    (Some(under.to_owned()), request.to_owned())
                }
                _ => (None, columns[0].to_owned()),
            };
            Expected {
                under,
                request,
                lookup: pairs(columns[1]),
                rows: pairs(columns[2]),
                failed: columns[3] != "-",
            }
        })
        .collect()
}

/// A dumped directory, if the case has it. A directory Oak left empty
/// (the `empty` case's `:suggest-data`) holds only a `.gitkeep`, which is
/// not one of its files.
fn dumped(case: &str, name: &str) -> Option<BTreeMap<String, Vec<u8>>> {
    let root = case_root(case).join(name);
    let entries = std::fs::read_dir(&root).ok()?;
    let mut files = BTreeMap::new();
    for entry in entries {
        let entry = entry.expect("an entry");
        let name = entry.file_name().into_string().expect("a UTF-8 name");
        if name.starts_with('.') {
            continue;
        }
        files.insert(name, std::fs::read(entry.path()).expect("a file"));
    }
    Some(files)
}

// ---------------------------------------------------------------------------
// The store.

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

/// A store whose `/oak:index/lucene` is the probe's definition (`settings`
/// its extra booleans) with the case's `:data` and `:suggest-data`.
fn store(case: &str, settings: &[(&str, bool)]) -> (MemorySegments, RecordIdentifier) {
    let mut writer = fixture::writer();
    let mut children = Vec::new();
    for (name, child) in [(":data", "data"), (":suggest-data", "suggest-data")] {
        if let Some(files) = dumped(case, child) {
            children.push((name.to_owned(), directory(&mut writer, &files)));
        }
    }
    let title = Node::typed("nt:unstructured")
        .string("name", "title")
        .boolean("analyzed", true)
        .boolean("useInSuggest", true);
    let rules = Node::typed("nt:unstructured").child(
        "nt:base",
        Node::typed("nt:unstructured").child(
            "properties",
            Node::typed("nt:unstructured").child("title", title),
        ),
    );
    children.push(("indexRules".to_owned(), fixture::write(&mut writer, &rules)));
    let mut properties = vec![
        PropertyToWrite {
            name: "type".to_owned(),
            property_type: PropertyType::String,
            values: PropertyValuesToWrite::Single(writer.write_string("lucene").expect("type")),
        },
        PropertyToWrite {
            name: "compatVersion".to_owned(),
            property_type: PropertyType::Long,
            values: PropertyValuesToWrite::Single(writer.write_string("2").expect("version")),
        },
    ];
    for (name, value) in settings {
        properties.push(PropertyToWrite {
            name: (*name).to_owned(),
            property_type: PropertyType::Boolean,
            values: PropertyValuesToWrite::Single(
                writer
                    .write_string(if *value { "true" } else { "false" })
                    .expect("a boolean"),
            ),
        });
    }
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

/// No node types: suggest never asks.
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

/// The filter `suggest(…)` or `native('lucene', …)` produces, with the
/// descendant restriction `under`.
fn filter(request: &str, under: Option<&str>) -> Filter {
    let value = PropertyValue::single(PropertyType::String, Value::String(request.into()));
    let mut restriction = PropertyRestriction::new(FUNCTION.to_owned());
    restriction.first = Some(value.clone());
    restriction.last = Some(value);
    restriction.first_including = true;
    restriction.last_including = true;
    let mut restrictions = JavaListValuedHashMap::new();
    restrictions.put(FUNCTION.into(), restriction);
    Filter {
        selector_name: "a".to_owned(),
        node_type_name: Some("nt:base".to_owned()),
        is_mixin: false,
        matches_all_types: true,
        supertypes: GenericJavaHashSet::new(),
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
        path: under.unwrap_or("/").into(),
        path_restriction: if under.is_some() {
            PathRestriction::AllChildren
        } else {
            PathRestriction::NoRestriction
        },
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

/// `key=weight` of each row, checking the row's shape.
fn row_pairs(rows: &[IndexRow]) -> Vec<(String, i64)> {
    rows.iter()
        .map(|row| {
            assert_eq!(row.path, "/");
            assert!(row.is_virtual);
            let column = |name: &str| {
                row.columns
                    .iter()
                    .find(|(column, _)| column == name)
                    .and_then(|(_, value)| value.as_ref())
                    .map(|value| value.values[0].clone())
            };
            let Some(Value::String(key)) = column("rep:suggest()") else {
                panic!("no rep:suggest() in {row:?}");
            };
            assert_eq!(column("rep:spellcheck()"), Some(Value::String(key.clone())));
            let key = key.into_lossy();
            let Some(Value::Double(score)) = column("jcr:score") else {
                panic!("no jcr:score in {row:?}");
            };
            #[expect(clippy::cast_possible_truncation, reason = "small weights")]
            (key, score as i64)
        })
        .collect()
}

/// The definition's path in [`store`].
const DEFINITION: &str = "/oak:index/lucene";

/// The definition node of [`store`], read as the index reads it.
fn read_definition<'a>(root: &NodeState<'a>) -> (NodeState<'a>, IndexDefinition, IndexingRules) {
    let node = root
        .child_node("oak:index")
        .expect("a read")
        .expect("oak:index")
        .child_node("lucene")
        .expect("a read")
        .expect("the definition");
    let definition = IndexDefinition::read(&node, DEFINITION).expect("the definition");
    let rules = IndexingRules::read(&node, DEFINITION, root, &mut Vec::new()).expect("the rules");
    (node, definition, rules)
}

/// Answers every line of `case` and compares it with the image.
fn answer_case(case: &str, settings: &[(&str, bool)]) {
    let (segments, root) = store(case, settings);
    let root = NodeState::new(&segments, root);
    let (node, definition, rules) = read_definition(&root);
    let path = DEFINITION;
    let suggest =
        Suggest::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("the feature");
    let data = open_index_directory(&segments, &node, &definition, ":data", None)
        .expect("a read")
        .expect(":data");
    let reader = IndexReaderView::open(&data)
        .expect("the reader")
        .expect("a commit");
    let leaf_views: Vec<LeafView<'_>> = reader.leaves().collect();
    let leaves: Vec<&dyn LeafReaderView> = leaf_views
        .iter()
        .map(|leaf| leaf as &dyn LeafReaderView)
        .collect();
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &segments,
        root,
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let suggest_data =
        open_index_directory(&segments, &node, &definition, ":suggest-data", None).expect("a read");
    let suggester = suggest_data
        .as_ref()
        .and_then(|directory| IndexReaderView::open(directory).expect("a read"));
    let lines = expected(case);
    assert!(!lines.is_empty());
    for line in lines {
        let plan = IndexPlan::new(
            path.to_owned(),
            filter(&line.request, line.under.as_deref()),
        );
        assert!(suggest.wants(&plan.filter), "{}", line.request);
        let answer = suggest.virtual_rows(&plan, &leaves, &cx);
        if line.failed {
            let error = answer.expect_err(&line.request);
            assert!(error.refusal.is_none(), "{}", line.request);
            continue;
        }
        let rows = answer
            .unwrap_or_else(|error| panic!("{}: {error:?}", line.request))
            .expect("suggest rows");
        assert_eq!(row_pairs(&rows), line.rows, "{:?}", line.request);
        // The lookup alone, before the re-check.
        let text = suggest_query(&line.request.replace("suggest?", ""))
            .expect("a parsed request")
            .expect("a term");
        let found: Vec<(String, i64)> = match &suggester {
            Some(reader) => lookup(reader, &suggest.analyzer, &text)
                .expect("a lookup")
                .into_iter()
                .map(|result| {
                    (
                        String::from_utf16(&result.key).expect("a key"),
                        result.value,
                    )
                })
                .collect(),
            None => Vec::new(),
        };
        assert_eq!(found, line.lookup, "{:?}", line.request);
    }
}

/// QI §8.5 #12 and its neighbours: `textgrams` below three units, `MUST`
/// terms and a prefix, a trailing separator's exact last term, the
/// ten-hit cut in index order, a deleted document's suggestion dropped by
/// the re-check, every request-parsing failure, and non-ASCII keys.
#[test]
fn suggestions_match_the_image() {
    answer_case("plain", &[]);
}

/// `suggestAnalyzed`: one-word suggestions, re-checked through the
/// definition's analyzer.
#[test]
fn analyzed_suggestions_match_the_image() {
    answer_case("analyzed", &[("suggestAnalyzed", true)]);
}

/// The re-check under `isdescendantnode` gains the `:ancestors` clause.
#[test]
fn descendant_suggestions_match_the_image() {
    answer_case("paths", &[("evaluatePathRestrictions", true)]);
}

/// No document carried `:suggest`: Oak leaves `:suggest-data` without a
/// commit, so no suggester opens and no row comes back.
#[test]
fn a_definition_without_a_built_suggester_suggests_nothing() {
    answer_case("empty", &[]);
}

/// Only the definition's function restriction starting `suggest?` is
/// wanted, and the first of several.
#[test]
fn only_a_suggest_request_is_wanted() {
    let (segments, root) = store("empty", &[]);
    let root = NodeState::new(&segments, root);
    let (_, definition, rules) = read_definition(&root);
    let suggest = Suggest::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("feature");
    assert!(suggest.wants(&filter("suggest?term=a", None)));
    assert!(!suggest.wants(&filter("spellcheck?term=a", None)));
    assert!(!suggest.wants(&filter("mlt?mlt.fl=:path", None)));
    assert!(!suggest.wants(&filter("text:a", None)));
    let mut two = filter("text:a", None);
    let mut second = PropertyRestriction::new(FUNCTION.to_owned());
    let value = PropertyValue::single(PropertyType::String, Value::String("suggest?term=a".into()));
    second.first = Some(value.clone());
    second.last = Some(value);
    two.property_restrictions.put(FUNCTION.into(), second);
    assert!(!suggest.wants(&two));
    let without = Suggest::new(&definition, &rules, None).expect("feature");
    assert!(!without.wants(&filter("suggest?term=a", None)));
}

// ---------------------------------------------------------------------------
// The request.

#[test]
fn split_drops_only_trailing_empty_strings() {
    assert_eq!(java_split("", '&'), vec![""]);
    assert_eq!(java_split("a", '&'), vec!["a"]);
    assert_eq!(java_split("&&", '&'), Vec::<&str>::new());
    assert_eq!(java_split("&a&&", '&'), vec!["", "a"]);
    assert_eq!(java_split("a==b", '='), vec!["a", "", "b"]);
    assert_eq!(java_split("term=", '='), vec!["term"]);
}

#[test]
fn the_last_term_wins_and_other_keys_are_ignored() {
    let units = |text: &str| Some(text.encode_utf16().collect::<Vec<u16>>());
    assert_eq!(suggest_query("term=a&term=b").expect("parsed"), units("b"));
    assert_eq!(suggest_query("x=1&term=a").expect("parsed"), units("a"));
    assert_eq!(suggest_query("x=1").expect("parsed"), None);
    assert_eq!(
        suggest_query("").expect_err("unparsable").java_class,
        "java.lang.RuntimeException"
    );
    assert!(suggest_query("term=a=b").is_err());
}

// ---------------------------------------------------------------------------
// What Oak-built suggesters cannot show.

/// Writes `sessions` with froe's session replay, no merges: one segment a
/// session.
fn sessions(sessions: &[Vec<WriterCall>]) -> MemoryDirectory {
    let root = std::env::temp_dir().join(format!(
        "froe-suggest-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    let mut directory = MemoryDirectory::default();
    for (at, calls) in sessions.iter().enumerate() {
        let session = root.join(at.to_string());
        std::fs::create_dir_all(&session).expect("scratch");
        let runs = RunLocation::new(&session, "runs");
        let budget = SortBudget::of_bytes(1 << 24);
        let listing: Vec<String> = directory.files.keys().cloned().collect();
        let settings = WriterSettings {
            codec: SegmentCodec::Oak,
            merge_policy: MergePolicyChoice::No,
            timestamps: vec![0],
            near_real_time: false,
        };
        let outcome = run_session(
            SessionPlaces {
                files: &directory,
                listing: &listing,
                scratch: &session,
                runs: &runs,
                budget: &budget,
            },
            calls,
            &settings,
        )
        .expect("the session");
        for name in &outcome.removed {
            directory.files.remove(name);
        }
        for (name, path) in &outcome.written {
            directory
                .files
                .insert(name.clone(), std::fs::read(path).expect("a written file"));
        }
    }
    let _ = std::fs::remove_dir_all(&root);
    directory
}

/// Tokens one space apart.
fn tokens(words: &[&str]) -> Vec<Token> {
    let mut at = 0i32;
    words
        .iter()
        .map(|word| {
            let length = i32::try_from(word.len()).expect("short");
            let token = Token::new(word.as_bytes().to_vec(), 1, at, at + length);
            at += length + 1;
            token
        })
        .collect()
}

/// A field carrying only a doc value.
fn doc_value(name: &str, value: DocValue) -> Field {
    let mut field = Field::stored(name, StoredValue::Integer(0));
    field.stored = None;
    field.doc_value = Some(value);
    field
}

/// A suggester document: `text` and its doc values, `weight`.
fn suggestion(path: &str, text: &str, weight: i64) -> WriterCall {
    let words: Vec<&str> = text.split(' ').collect();
    let mut path_field = Field::indexed(":path", IndexOptions::Documents, tokens(&[path]));
    path_field.omit_norms = true;
    let mut text_field = Field::indexed(TEXT, IndexOptions::Documents, tokens(&words));
    text_field.omit_norms = true;
    WriterCall::Add {
        path: path.to_owned(),
        document: Document::new()
            .with(path_field)
            .with(text_field)
            .with(doc_value(TEXT, DocValue::Binary(text.as_bytes().to_vec())))
            .with(doc_value("weight", DocValue::Numeric(weight))),
    }
}

const TEXT: &str = "text";

/// `FirstNDocsCollector` keeps segment-local ids, which `createResults`
/// reads as composite ids: over two segments the second's documents 0 and
/// 1 read as the first segment's document 0 and the second's document 0.
#[test]
fn a_suggester_of_two_segments_reads_segment_local_ids() {
    let directory = sessions(&[
        vec![suggestion("/1", "alpha one", 1)],
        vec![
            suggestion("/2", "alpha two", 2),
            suggestion("/3", "alpha three", 3),
        ],
    ]);
    let reader = IndexReaderView::open(&directory)
        .expect("a read")
        .expect("a commit");
    assert_eq!(reader.leaf_count(), 2);
    let analyzer = Analyzer::new(AnalyzerSettings::default());
    let text: Vec<u16> = "alpha".encode_utf16().collect();
    let found = lookup(&reader, &analyzer, &text).expect("a lookup");
    let key = |text: &str, value| LookupResult {
        key: text.encode_utf16().collect(),
        value,
    };
    assert_eq!(
        found,
        vec![
            key("alpha one", 1),
            key("alpha one", 1),
            key("alpha two", 2)
        ]
    );
    // A trailing separator asks for the exact term, which no document has.
    let exact: Vec<u16> = "alph ".encode_utf16().collect();
    assert_eq!(
        lookup(&reader, &analyzer, &exact).expect("a lookup"),
        vec![]
    );
}

/// The analysis of a quoted key: one term, several at one position, a
/// phrase, and positions with alternatives.
#[test]
fn quoted_keys_build_lucene_s_field_queries() {
    let analyzed = |increments: &[i32]| TokenStreamResult {
        tokens: increments
            .iter()
            .enumerate()
            .map(|(at, &increment)| crate::index::lucene::analysis::Token {
                term: format!("t{at}"),
                term_utf16: format!("t{at}").encode_utf16().collect(),
                position_increment: increment,
                start_offset: 0,
                end_offset: 0,
                token_type: String::new(),
                payload: None,
            })
            .collect(),
        ..TokenStreamResult::default()
    };
    let bytes = |names: &[&str]| -> Vec<Vec<u8>> {
        names.iter().map(|name| name.as_bytes().to_vec()).collect()
    };
    assert!(matches!(key_query(&analyzed(&[])), KeyQuery::Nothing));
    assert!(
        matches!(key_query(&analyzed(&[1])), KeyQuery::AnyOf(terms) if terms == bytes(&["t0"]))
    );
    assert!(
        matches!(key_query(&analyzed(&[1, 0])), KeyQuery::AnyOf(terms) if terms == bytes(&["t0", "t1"]))
    );
    assert!(matches!(
        key_query(&analyzed(&[1, 2])),
        KeyQuery::Phrase(slots) if slots == vec![(0, bytes(&["t0"])), (2, bytes(&["t1"]))]
    ));
    assert!(matches!(
        key_query(&analyzed(&[1, 0, 1])),
        KeyQuery::Phrase(slots) if slots == vec![(0, bytes(&["t0", "t1"])), (1, bytes(&["t2"]))]
    ));
    // Two positions counted, one slot: the rewrite to a disjunction.
    assert!(
        matches!(key_query(&analyzed(&[2, 0])), KeyQuery::AnyOf(terms) if terms == bytes(&["t0", "t1"]))
    );
}

/// `ExactPhraseScorer`: the terms in order at consecutive positions, a
/// start of at least zero, alternatives at a position.
#[test]
fn phrases_match_exact_positions() {
    let document = |path: &str, words: &[&str]| {
        let mut path_field = Field::indexed(":path", IndexOptions::Documents, tokens(&[path]));
        path_field.omit_norms = true;
        path_field.stored = Some(StoredValue::Text(path.to_owned()));
        WriterCall::Add {
            path: path.to_owned(),
            document: Document::new().with(path_field).with(Field::indexed(
                ":suggest",
                IndexOptions::DocumentsAndFrequenciesAndPositions,
                tokens(words),
            )),
        }
    };
    let directory = sessions(&[vec![
        document("/a", &["quick", "brown", "fox"]),
        document("/b", &["brown", "quick"]),
        document("/c", &["fox"]),
    ]]);
    let reader = IndexReaderView::open(&directory)
        .expect("a read")
        .expect("a commit");
    let leaf = reader.leaf(0).expect("a leaf");
    let slot = |position: i32, words: &[&str]| {
        (
            position,
            words
                .iter()
                .map(|word| word.as_bytes().to_vec())
                .collect::<Vec<_>>(),
        )
    };
    let docs = |slots: &[(i32, Vec<Vec<u8>>)]| {
        phrase_documents(&leaf, ":suggest", slots).expect("a phrase")
    };
    assert_eq!(docs(&[slot(0, &["quick"]), slot(1, &["brown"])]), vec![0]);
    assert_eq!(docs(&[slot(0, &["brown"]), slot(1, &["quick"])]), vec![1]);
    assert_eq!(
        docs(&[slot(0, &["quick"]), slot(1, &["fox"])]),
        Vec::<i32>::new()
    );
    assert_eq!(docs(&[slot(0, &["quick"]), slot(2, &["fox"])]), vec![0]);
    assert_eq!(
        docs(&[slot(0, &["quick", "brown"]), slot(1, &["brown", "quick"])]),
        vec![0, 1]
    );
    // The start may not be negative: `fox` at 0 would need `quick` at -1.
    assert_eq!(
        docs(&[slot(1, &["fox"]), slot(2, &["nothing"])]),
        Vec::<i32>::new()
    );
    assert_eq!(docs(&[slot(2, &["fox"])]), vec![0]);
    assert_eq!(
        docs(&[slot(0, &["absent"]), slot(1, &["fox"])]),
        Vec::<i32>::new()
    );
}

/// `UnicodeUtil.UTF8toUTF16` decodes without validating.
#[test]
fn utf8_decodes_as_lucene_does() {
    let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
    assert_eq!(
        utf8_to_utf16("né café 😀".as_bytes()).expect("valid"),
        units("né café 😀")
    );
    // A stray continuation byte is its own char.
    assert_eq!(utf8_to_utf16(&[0x80]).expect("decoded"), vec![0x80]);
    // Continuation bytes are not checked.
    assert_eq!(utf8_to_utf16(&[0xc3, 0x29]).expect("decoded"), vec![0xe9]);
    // `0xFFFF` in four bytes becomes a broken pair.
    assert_eq!(
        utf8_to_utf16(&[0xf0, 0x8f, 0xbf, 0xbf]).expect("decoded"),
        vec![0xd7ff, 0xdfff]
    );
    assert!(utf8_to_utf16(&[0xe2, 0x82]).is_err());
}

/// The re-check's `parse("\"" + escape(key) + "\"")` over `:suggest`
/// (`suggestAnalyzed`) with an analyzer that throws at each stage, or whose
/// first token has position increment 0, against what the image builds
/// (`tests/fixtures/lucene-query-analyzer-failures/`), compared as far as
/// [`KeyQuery`] goes: which documents the query matches, or that it
/// throws (any exception ends `loadDocs`' loop).
#[test]
fn the_recheck_answers_every_analyzer_failure_as_the_image() {
    use crate::index::lucene::search::text::analysis_failures::{analyzer, vectors};
    let words = |dump: &str| -> Vec<String> {
        dump.split(":suggest|")
            .skip(1)
            .map(|rest| {
                rest.chars()
                    .take_while(char::is_ascii_alphanumeric)
                    .collect()
            })
            .collect()
    };
    // The image's query, as the key query it matches like.
    let expected = |result: &str| -> String {
        if result.starts_with("! ") {
            return "throws".to_owned();
        }
        let dump = result.split_once('\t').map_or("", |(_, dump)| dump);
        if dump == "bool[coord,0]()" {
            return "nothing".to_owned();
        }
        if dump.starts_with("term(") || dump.starts_with("bool[nocoord,0]") {
            return format!("any({})", words(dump).join(","));
        }
        let body = dump
            .split_once('(')
            .and_then(|(_, body)| body.strip_suffix(')'))
            .expect("a phrase dump");
        let slots: Vec<(String, Vec<String>)> = if dump.starts_with("phrase[0]") {
            body.split(", ")
                .map(|part| {
                    let (term, position) = part.split_once('@').expect("a position");
                    (position.to_owned(), words(term))
                })
                .collect()
        } else {
            body.split("}, ")
                .map(|part| {
                    let (position, terms) = part.split_once(':').expect("a position");
                    (position.to_owned(), words(terms))
                })
                .collect()
        };
        if let [(_, terms)] = &slots[..] {
            return format!("any({})", terms.join(","));
        }
        let slots: Vec<String> = slots
            .iter()
            .map(|(position, terms)| format!("{position}:{}", terms.join(",")))
            .collect();
        format!("phrase({})", slots.join(";"))
    };
    let text = |bytes: &Vec<u8>| String::from_utf8(bytes.clone()).expect("UTF-8");
    let vectors = vectors("suggest");
    assert!(vectors.len() > 20, "only {} vectors", vectors.len());
    let failures: Vec<String> = vectors
        .iter()
        .filter_map(|vector| {
            let analyzer = analyzer(vector.spec);
            let key: Vec<u16> = vector.text.encode_utf16().collect();
            let stream =
                analyzer.tokens_units(crate::index::lucene::analysis::field_names::SUGGEST, &key);
            let actual = match super::recheck_key_query(&stream) {
                Err(_) => "throws".to_owned(),
                Ok(KeyQuery::Nothing) => "nothing".to_owned(),
                Ok(KeyQuery::AnyOf(terms)) => {
                    format!(
                        "any({})",
                        terms.iter().map(text).collect::<Vec<_>>().join(",")
                    )
                }
                Ok(KeyQuery::Phrase(slots)) => {
                    let slots: Vec<String> = slots
                        .iter()
                        .map(|(position, terms)| {
                            let terms: Vec<String> = terms.iter().map(text).collect();
                            format!("{position}:{}", terms.join(","))
                        })
                        .collect();
                    format!("phrase({})", slots.join(";"))
                }
            };
            let want = expected(vector.expected);
            (actual != want)
                .then(|| format!("{} {}: want {want}, got {actual}", vector.spec, vector.text))
        })
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Review follow-up 3 (task 1375): a request without `term` against a live
/// suggester is `SuggestHelper`'s `RuntimeException` around the JVM's
/// helpful `NullPointerException` text for `suggestQuery.getText()`, as
/// the image words it (`tests/fixtures/query-review-1375-3/out/npe.tsv`).
#[test]
fn a_request_without_a_term_throws_the_image_s_null_pointer() {
    let (segments, root) = store("plain", &[]);
    let root = NodeState::new(&segments, root);
    let (node, definition, rules) = read_definition(&root);
    let suggest =
        Suggest::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("the feature");
    let data = open_index_directory(&segments, &node, &definition, ":data", None)
        .expect("a read")
        .expect(":data");
    let reader = IndexReaderView::open(&data)
        .expect("the reader")
        .expect("a commit");
    let leaf_views: Vec<LeafView<'_>> = reader.leaves().collect();
    let leaves: Vec<&dyn LeafReaderView> = leaf_views
        .iter()
        .map(|leaf| leaf as &dyn LeafReaderView)
        .collect();
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &segments,
        root,
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let plan = IndexPlan::new(DEFINITION.to_owned(), filter("suggest?x=1", None));
    let error = suggest
        .virtual_rows(&plan, &leaves, &cx)
        .expect_err("no term");
    assert_eq!(error.java_class, "java.lang.RuntimeException");
    assert_eq!(error.message, "could not handle Suggest query null");
    let cause = error.cause.expect("the cause");
    assert_eq!(cause.java_class, "java.lang.NullPointerException");
    assert_eq!(
        cause.message,
        "Cannot invoke \"org.apache.jackrabbit.oak.plugins.index.lucene.util.\
         SuggestHelper$SuggestQuery.getText()\" because \"suggestQuery\" is null"
    );
}
