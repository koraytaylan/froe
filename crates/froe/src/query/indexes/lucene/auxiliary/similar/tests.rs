//! `rep:similar` against the pinned image: QI §8.5 #13 (M1, `MoreLikeThis`
//! over stored text) and #14 (M2, feature vectors with the rerank), with
//! every `mlt.*` parameter, the `HashMap` order that decides `mlt.maxdf`
//! against `mlt.maxdfp`, `FreqQ`'s tie order, a deleted source, two
//! similarity properties, similarity tags, and each way the request fails.
//!
//! The oracle is `tests/fixtures/query-similar/`: `SimilarProbe.java` has
//! oak-lucene 1.90.0's own `LuceneDocumentMaker` and `DefaultIndexWriter`
//! write `:data` for each script, then replays `LucenePropertyIndex`'s
//! `mlt?` branch over it in the image (`run.sh CASE`). `expected.tsv` holds,
//! per native string, the query's `toString`, its top 50 hits with their
//! scores' bits, and the reranked hits. The tests store the dumped
//! directory under the script's definition as Oak stores it, build each
//! query through [`LuceneFeature::query`], search it with froe's
//! `IndexSearcher`, and rerank through [`Similar::rerank`].

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use super::{FreqQueue, Interesting, Similar, java_split, parameter_map};
use crate::content::node::NodeState;
use crate::content::property::PropertyType;
use crate::index::definition::IndexDefinition;
use crate::index::lucene::documents::rules::IndexingRules;
use crate::index::lucene::search::api::LeafReaderView;
use crate::index::lucene::search::reader::view::{IndexReaderView, LeafView, open_index_directory};
use crate::index::lucene::search::scoring::searcher::IndexSearcher;
use crate::index::lucene::search::text::query_text::query_to_string;
use crate::index::lucene::writer::StoredValue;
use crate::java_hash::{GenericJavaHashSet, JavaListValuedHashMap};
use crate::java_text::JavaText;
use crate::query::indexes::lucene::{LuceneFeature, LuceneHit};
use crate::query::model::ast::QueryOptions;
use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
use crate::query::model::index_api::{IndexPlan, NodeTypeInfo, QueryContext};
use crate::query::model::settings::Settings;
use crate::query::model::values::{PropertyValue, Value};
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node};
use crate::writer::index::lucene_directory::{DirectoryListing, OakDirectoryWriter};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::{
    ChildNodesToWrite, PropertyToWrite, PropertyValuesToWrite, sort_properties_for_template,
};

/// `IndexDefinition.getFunctionName()` of the probe's definition.
const FUNCTION: &str = "native*lucene";

/// The definition's path.
const DEFINITION: &str = "/oak:index/lucene";

// ---------------------------------------------------------------------------
// The image's answers.

fn case_root(case: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/query-similar")
        .join(case)
}

/// One `expected.tsv` line.
struct Expected {
    request: String,
    query: String,
    hits: String,
    reranked: String,
}

fn expected(case: &str) -> Vec<Expected> {
    let text = std::fs::read_to_string(case_root("out").join(case).join("expected.tsv"))
        .expect("expected.tsv");
    text.lines()
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            assert_eq!(columns.len(), 4, "{line}");
            Expected {
                request: columns[0].to_owned(),
                query: columns[1].to_owned(),
                hits: columns[2].to_owned(),
                reranked: columns[3].to_owned(),
            }
        })
        .collect()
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

/// One setting of a `prop` line: its key, a flag's value or `None`, and a
/// string value.
type Setting = (String, Option<bool>, String);

/// The script's `prop` lines: each property definition's name and
/// settings, `true`/`false` flags or string values, in order.
fn properties(case: &str) -> Vec<(String, Vec<Setting>)> {
    let script =
        std::fs::read_to_string(case_root("scripts").join(case)).expect("the probe's script");
    script
        .lines()
        .filter_map(|line| line.trim().strip_prefix("prop "))
        .map(|line| {
            let mut words = line.split_whitespace();
            let name = words.next().expect("a name").to_owned();
            let settings = words
                .map(|word| match word.split_once('=') {
                    Some((key, value)) => (key.to_owned(), None, value.to_owned()),
                    None => match word.strip_prefix('!') {
                        Some(flag) => (flag.to_owned(), Some(false), String::new()),
                        None => (word.to_owned(), Some(true), String::new()),
                    },
                })
                .collect();
            (name, settings)
        })
        .collect()
}

/// The dumped `:data`.
fn dumped(case: &str) -> BTreeMap<String, Vec<u8>> {
    let mut files = BTreeMap::new();
    for entry in std::fs::read_dir(case_root("out").join(case).join("data")).expect("data") {
        let entry = entry.expect("an entry");
        let name = entry.file_name().into_string().expect("a UTF-8 name");
        if !name.starts_with('.') {
            files.insert(name, std::fs::read(entry.path()).expect("a file"));
        }
    }
    files
}

// ---------------------------------------------------------------------------
// The store.

/// A store whose `/oak:index/lucene` is the script's definition (rule
/// `nt:base`, its properties in script order) over the case's `:data`.
fn store(case: &str) -> (MemorySegments, RecordIdentifier) {
    let mut writer = fixture::writer();
    let mut directory = OakDirectoryWriter::new(&mut writer, 4096, DirectoryListing::Saved);
    for (name, bytes) in dumped(case) {
        directory
            .add_file(&name, std::io::Cursor::new(bytes))
            .expect("a file");
    }
    let data = directory.finish().expect("a directory");
    let mut list = Node::typed("nt:unstructured");
    for (name, settings) in properties(case) {
        let mut property = Node::typed("nt:unstructured").string("name", &name);
        for (key, flag, value) in settings {
            property = match flag {
                Some(flag) => property.boolean(&key, flag),
                None => property.string(&key, &value),
            };
        }
        list = list.child(&name, property);
    }
    let rules = Node::typed("nt:unstructured").child(
        "nt:base",
        Node::typed("nt:unstructured").child("properties", list.ordered()),
    );
    let children = vec![
        (":data".to_owned(), data),
        ("indexRules".to_owned(), fixture::write(&mut writer, &rules)),
    ];
    let mut definition_properties = vec![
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
    sort_properties_for_template(&mut definition_properties);
    let definition = writer
        .write_node(
            Some("oak:QueryIndexDefinition"),
            &[],
            &ChildNodesToWrite::Many(children),
            &definition_properties,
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

/// No node types: similarity never asks.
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

/// The filter `similar(…)` or `native('lucene', …)` produces.
fn filter(request: &str) -> Filter {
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

/// The definition node of [`store`], read as the index reads it: without
/// the reindex's refusals of `useInSimilarity` and `similarityTags`, which
/// Oak's query reads like any other setting.
fn read_definition<'a>(root: &NodeState<'a>) -> (NodeState<'a>, IndexDefinition, IndexingRules) {
    let node = root
        .child_node("oak:index")
        .expect("a read")
        .expect("oak:index")
        .child_node("lucene")
        .expect("a read")
        .expect("the definition");
    let definition = IndexDefinition::read(&node, DEFINITION).expect("the definition");
    let rules =
        IndexingRules::read_for_synchronous_editor(&node, DEFINITION, root, &mut Vec::new())
            .expect("the rules");
    (node, definition, rules)
}

/// The `:path` of a hit.
fn path_of(leaf: &dyn LeafReaderView, doc: i32) -> String {
    let stored = leaf.document(doc).expect("the stored fields");
    stored
        .fields
        .iter()
        .find_map(|(number, value)| match value {
            StoredValue::Text(text)
                if leaf.field_by_number(*number).expect("a field").name == ":path" =>
            {
                Some(text.clone())
            }
            _ => None,
        })
        .expect(":path")
}

/// `path=floatBits|…`, as the probe prints hits.
fn hit_text(leaves: &[&dyn LeafReaderView], hits: &[LuceneHit]) -> String {
    hits.iter()
        .map(|hit| {
            format!(
                "{}={:x}",
                path_of(leaves[hit.leaf], hit.doc),
                hit.score.to_bits()
            )
        })
        .collect::<Vec<_>>()
        .join("|")
}

/// Answers every line of `case` and compares it with the image.
fn answer_case(case: &str) {
    let (segments, root) = store(case);
    let root = NodeState::new(&segments, root);
    let (node, definition, rules) = read_definition(&root);
    let similar = Similar::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("feature");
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
    let searcher = IndexSearcher::new(&reader, settings.boolean_clause_limit);
    let lines = expected(case);
    assert!(!lines.is_empty());
    for line in lines {
        let request = &line.request;
        let plan = IndexPlan::new(DEFINITION.to_owned(), filter(request));
        assert!(similar.wants(&plan.filter), "{request}");
        // The plan text: no reader, no query.
        assert_eq!(similar.query(&plan, None, &cx).expect("no error"), None);
        let built = similar.query(&plan, Some(&leaves), &cx);
        if let Some(thrown) = line.query.strip_prefix('!') {
            let error = built.expect_err(request);
            assert!(error.refusal.is_none(), "{request}");
            assert_eq!(
                format!("{}: {}", error.java_class, escape(error.message.lossy())),
                thrown,
                "{request}"
            );
            continue;
        }
        let built = built.unwrap_or_else(|error| panic!("{request}: {error:?}"));
        let Some(query) = built else {
            assert_eq!(line.query, "null", "{request}");
            continue;
        };
        assert_eq!(escape(&query_to_string(&query)), line.query, "{request}");
        let top = searcher.search(&query, None, 50).expect("a search");
        let hits: Vec<LuceneHit> = top
            .score_docs
            .iter()
            .map(|hit| {
                let (leaf, doc) = searcher.leaf_of(hit.doc).expect("a leaf");
                LuceneHit {
                    leaf: leaf.ord(),
                    doc,
                    score: hit.score,
                }
            })
            .collect();
        assert_eq!(hit_text(&leaves, &hits), line.hits, "{request}");
        match similar.rerank(&plan, &hits, &leaves) {
            Ok(None) => assert_eq!(line.reranked, "-", "{request}"),
            Ok(Some(reranked)) => {
                assert_eq!(hit_text(&leaves, &reranked), line.reranked, "{request}");
            }
            Err(error) => {
                assert!(error.refusal.is_none(), "{request}");
                assert_eq!(format!("!{}", error.java_class), line.reranked, "{request}");
            }
        }
    }
}

/// QI §8.5 #13 (M1): the source's stored `full:text` values, each
/// parameter, the `HashMap` order of `mlt.maxdf` against `mlt.maxdfp`,
/// `FreqQ`'s 25-term cut among tied scores, a path not found (the path is
/// analyzed as text), another first field, and every way the parameters
/// fail.
#[test]
fn more_like_this_matches_the_image() {
    answer_case("text");
}

/// `docFreq` counts a deleted document and `numDocs` does not; a deleted
/// source is not found.
#[test]
fn more_like_this_over_deletions_matches_the_image() {
    answer_case("deleted");
}

/// QI §8.5 #14 (M2): min-hash clauses and similarity tags, the rerank by
/// distance with its NaN discard, threshold and 15-hit cut, a source
/// without a vector or not found, and the parameter loop stopping at
/// `stream.body`.
#[test]
fn feature_vectors_match_the_image() {
    answer_case("vectors");
}

/// The QI §8.5 #14 (M2) fixture of `qi_auxiliary`: node-scope indexed
/// string vectors build a query, and the rerank starts from the first hit.
#[test]
fn the_interop_vectors_build_a_query_and_rerank() {
    answer_case("interop");
}

/// Two similarity properties in tree order, one reranked; an empty LSH
/// clause; a shorter vector making the rerank throw.
#[test]
fn two_similarity_properties_match_the_image() {
    answer_case("two");
}

// ---------------------------------------------------------------------------
// What the image's answers cannot show directly.

/// Only the definition's function restriction starting `mlt?` is wanted.
#[test]
fn only_a_similarity_request_is_wanted() {
    let (segments, root) = store("interop");
    let root = NodeState::new(&segments, root);
    let (_, definition, rules) = read_definition(&root);
    let similar = Similar::new(&definition, &rules, Some(FUNCTION.to_owned())).expect("feature");
    assert!(similar.wants(&filter("mlt?stream.body=/a")));
    assert!(!similar.wants(&filter("suggest?term=a")));
    assert!(!similar.wants(&filter("text:mlt?")));
    let without = Similar::new(&definition, &rules, None).expect("feature");
    assert!(!without.wants(&filter("mlt?stream.body=/a")));
}

/// `FreqQ` pops the best score first and, among ties, in the heap's own
/// order — not insertion order.
#[test]
fn the_queue_pops_ties_in_heap_order() {
    let mut queue = FreqQueue::new(5);
    for (word, score) in [("a", 1.0), ("b", 2.0), ("c", 1.0), ("d", 2.0), ("e", 1.0)] {
        queue.insert_with_overflow(Interesting {
            word: word.encode_utf16().collect(),
            field: String::new(),
            score,
        });
    }
    let mut order = String::new();
    while let Some(entry) = queue.pop() {
        order.push_str(&String::from_utf16_lossy(&entry.word));
    }
    // Lucene's heap after the five adds is [b, d, c, a, e]; popping moves
    // the last element up each time.
    assert_eq!(order, "bdace");
}

/// The parameter map keeps the last value of a key, in `HashMap` order.
#[test]
fn parameters_parse_as_oak_parses_them() {
    let map = parameter_map(&crate::java_text::JavaText::from(
        "mlt.maxdfp=1&mlt.maxdf=2&mlt.fl=:path&mlt.fl=x",
    ))
    .expect("parsed");
    let entries: Vec<(&str, &JavaText)> = map.iter().collect();
    assert_eq!(entries.len(), 3);
    assert!(entries.contains(&("mlt.fl", &"x".into())));
    assert!(parameter_map(&crate::java_text::JavaText::from("")).is_err());
    assert!(parameter_map(&crate::java_text::JavaText::from("&&")).is_err());
    assert!(parameter_map(&crate::java_text::JavaText::from("a=b=c")).is_err());
    assert_eq!(java_split(",", ','), Vec::<&str>::new());
}

/// `MoreLikeThisHelper.getMoreLikeThis` over an analyzer that throws at
/// one stage: its `catch (Exception e)` rethrows
/// `RuntimeException("could not handle MLT query …")` without the cause; a
/// `java.lang.Error` passes it unchanged (and `loadDocs`' after it); what
/// froe cannot decide is refused. `close()` is swallowed, and a failure
/// past `maxNumTokensParsed` is never reached unless `end()` throws.
#[test]
fn analyzer_failures_keep_oaks_exception_class() {
    use crate::index::lucene::analysis::custom::tests::scripted::scripted_failure;
    use crate::index::lucene::analysis::custom::{
        ANALYSIS_UNDECIDABLE, AnalysisError, JavaException, StreamStage,
    };
    use crate::index::lucene::analysis::{Analyzer, AnalyzerSettings};
    use crate::query::QueryError;
    let run =
        |stage: StreamStage, failure: AnalysisError, parsed: &str| -> Result<(), QueryError> {
            let analyzer = Analyzer::new(AnalyzerSettings::default())
                .with_custom_default(scripted_failure(Some(stage), failure, vec![1; 2]));
            let leaves: [&dyn LeafReaderView; 0] = [];
            let parameters = format!("mlt.fl=text&mlt.mintf=1&mlt.mindf=0{parsed}&stream.body=x");
            super::more_like_this(&leaves, &analyzer, &JavaText::from(&parameters), 1024)
                .map(|_| ())
                .map_err(|thrown| {
                    thrown.into_query_error(format!("could not handle MLT query {parameters}"))
                })
        };
    let java = |class: &str| AnalysisError::Java(JavaException::new(class, "boom"));
    let message = "could not handle MLT query mlt.fl=text&mlt.mintf=1&mlt.mindf=0&stream.body=x";
    for (stage, class) in [
        (StreamStage::Open, "java.io.IOException"),
        (StreamStage::Reset, "java.io.IOException"),
        (
            StreamStage::IncrementToken,
            "java.lang.IllegalStateException",
        ),
        (StreamStage::End, "java.lang.IllegalArgumentException"),
    ] {
        let error = run(stage, java(class), "").expect_err("thrown");
        assert_eq!(
            (error.java_class.as_str(), error.message.lossy()),
            ("java.lang.RuntimeException", message),
            "{stage:?}"
        );
        assert!(error.cause.is_none(), "{stage:?}");
    }
    let error = run(
        StreamStage::IncrementToken,
        java("java.lang.StackOverflowError"),
        "",
    )
    .expect_err("an error");
    assert_eq!(
        (error.java_class.as_str(), error.message.lossy()),
        ("java.lang.StackOverflowError", "boom")
    );
    assert!(error.refusal.is_none());
    let error = run(
        StreamStage::IncrementToken,
        AnalysisError::Unsupported("an undecidable chain".to_owned()),
        "",
    )
    .expect_err("refused");
    assert_eq!(error.refusal, Some(ANALYSIS_UNDECIDABLE));
    // `close()` goes through `closeWhileHandlingException`.
    run(
        StreamStage::Close,
        java("java.lang.IllegalStateException"),
        "",
    )
    .expect("swallowed");
    // `break` past `maxNumTokensParsed` skips the failing `incrementToken`,
    // but not `end()`.
    run(
        StreamStage::IncrementToken,
        java("java.lang.IllegalStateException"),
        "&mlt.maxntp=1",
    )
    .expect("never reached");
    let error = run(
        StreamStage::End,
        java("java.lang.IllegalStateException"),
        "&mlt.maxntp=1",
    )
    .expect_err("end throws");
    assert_eq!(error.java_class, "java.lang.RuntimeException");
}
