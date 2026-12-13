//! compatVersion 1 over a froe-written index: QI §8.2 #4 (the version
//! gate: `LuceneIndex`'s `aggregate … ft:(…)` plan text where a V2
//! definition gets `lucene:…`, and its rows), with the `nt:file` →
//! `jcr:content` aggregation, a composite condition split per term, the
//! request's own forms, and the plan's costs.
//!
//! The store's `old` definition is an old-format, synchronous
//! compatVersion 1 one, reindexed by the commit: froe's synchronous editor
//! writes its `:data` and `:index-definition` as Oak's does (its rules
//! rewritten by `updateDefinition`). The rows Lucene orders by score are
//! compared with one unbounded search of the same request over the same
//! reader; the aggregation and the combinations are written out.

use std::collections::HashSet;

use super::request::{Reader, Request, lucene_request};
use super::{AggregateLuceneIndex, definition_node};
use crate::content::property::PropertyType as ContentType;
use crate::index::lucene::INDEX_DATA_CHILD_NAME;
use crate::index::lucene::analysis::Analyzer;
use crate::index::lucene::directory::OakDirectory;
use crate::index::lucene::search::api::LeafReaderView;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::searcher::IndexSearcher;
use crate::index::lucene::search::text::query_text::query_to_string;
use crate::index::lucene::writer::StoredValue;
use crate::java_hash::GenericJavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::lucene::auxiliary::similar::definition_analyzer;
use crate::query::indexes::lucene::cursor::LucenePropertyIndex;
use crate::query::indexes::lucene::planner::index_node_of_any_version;
use crate::query::language::fulltext::full_text_constraint_str as full_text_constraint;
use crate::query::model::ast::{Operator, QueryOptions, Selector};
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{IndexPlan, NodeTypeInfo, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, TypeDef, disk_store, operations, standard_types};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::{EditOptions, apply_edit};

/// The compatVersion 1 definition.
pub(super) const OLD: &str = "/oak:index/old";

/// A node-type registry the index does not consult.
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

/// Applies `lines` to the store at `scratch`.
pub(super) fn commit(scratch: &Scratch, lines: &[String]) {
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    apply_edit(&scratch.0, operations(&borrowed), EditOptions::default()).expect("committed");
}

/// `add-node` of `path` typed `primary`, with a `text` when given.
pub(super) fn add(path: &str, primary: &str, text: Option<&str>) -> String {
    let properties = text.map_or_else(String::new, |text| {
        format!(r#","properties":{{"text":{{"type":"String","value":"{text}"}}}}"#)
    });
    format!(r#"{{"op":"add-node","path":"{path}","primaryType":"{primary}"{properties}}}"#)
}

/// The store: `old` (compatVersion 1, old format) and `fresh` (a V2
/// full-text definition), over files, a plain node and a `jcr:content`
/// outside a file.
pub(super) fn committed() -> Scratch {
    let scratch = Scratch::new("lucene-compat");
    let mut types = standard_types();
    types.push(TypeDef::primary("nt:file"));
    // The registry's `rep:primarySubtypes` of `nt:base`, through which
    // Oak's `nt:base` rules apply to every primary type.
    let primaries: Vec<&'static str> = types
        .iter()
        .filter(|kind| !kind.mixin && kind.name != "nt:base")
        .map(|kind| kind.name)
        .collect();
    for kind in &mut types {
        if kind.name == "nt:base" {
            kind.primary_subtypes.clone_from(&primaries);
        }
    }
    let old = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "1")
        .boolean("reindex", true);
    let fresh = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "2")
        .boolean("reindex", true)
        .child(
            "indexRules",
            Node::typed("nt:unstructured")
                .child(
                    "nt:base",
                    Node::typed("nt:unstructured").child(
                        "properties",
                        Node::typed("nt:unstructured")
                            .child(
                                "text",
                                Node::typed("nt:unstructured")
                                    .string("name", "text")
                                    .boolean("analyzed", true)
                                    .boolean("nodeScopeIndex", true),
                            )
                            .ordered(),
                    ),
                )
                .ordered(),
        );
    disk_store(
        &scratch.0,
        &types,
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured")
                    .child("old", old)
                    .child("fresh", fresh),
            ),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    let lines = vec![
        add("/content/f", "nt:unstructured", None),
        add("/content/f/file1", "nt:file", None),
        add(
            "/content/f/file1/jcr:content",
            "nt:unstructured",
            Some("hello world"),
        ),
        add("/content/f/file2", "nt:file", None),
        add(
            "/content/f/file2/jcr:content",
            "nt:unstructured",
            Some("hello there, hello"),
        ),
        add("/content/f/plain", "nt:unstructured", Some("hello again")),
        add("/content/f/other", "nt:unstructured", None),
        add(
            "/content/f/other/jcr:content",
            "nt:unstructured",
            Some("hello hello hello"),
        ),
    ];
    commit(&scratch, &lines);
    scratch
}

/// The query's context over `repository`.
pub(super) fn context(repository: &Repository) -> QueryContext<'_> {
    QueryContext {
        provider: repository,
        root: repository.content_root().expect("a root"),
        settings: &Settings::IMAGE,
        node_types: &NoTypes,
        data_store: None,
    }
}

/// `select * from [nt:base] where contains(<property>, '<text>')`.
pub(super) fn filter(property: Option<&str>, text: &str) -> Filter {
    let mut supertypes = GenericJavaHashSet::new();
    supertypes.insert("nt:base".to_owned());
    let selector = Selector {
        node_type: "nt:base".to_owned(),
        node_type_name: Some("nt:base".to_owned()),
        is_mixin: false,
        selector_name: "a".to_owned(),
        matches_all_types: true,
        supertypes,
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
    };
    let mut filter = Filter::new(&selector, String::new(), QueryOptions::default());
    filter.full_text_constraint = Some(
        full_text_constraint(property, text, &format!("'{text}'"), &Settings::IMAGE)
            .expect("Oak's parser accepts it"),
    );
    filter
}

/// The one plan of `filter`.
pub(super) fn plan_of(cx: &QueryContext<'_>, filter: &Filter) -> IndexPlan {
    let mut plans = AggregateLuceneIndex::new(NO_STORE)
        .plans(filter, &[], cx)
        .expect("plans");
    assert_eq!(plans.len(), 1, "one plan");
    plans.remove(0)
}

/// The plan text of `filter`'s plan.
fn description(cx: &QueryContext<'_>, filter: &Filter) -> String {
    let plan = plan_of(cx, filter);
    AggregateLuceneIndex::new(NO_STORE)
        .plan_description(&plan, cx)
        .expect("a description")
        .into_lossy()
}

/// The rows' paths of `filter`'s plan, with the cursor's count checked.
fn rows(cx: &QueryContext<'_>, filter: &Filter) -> Vec<String> {
    let plan = plan_of(cx, filter);
    let index = AggregateLuceneIndex::new(NO_STORE);
    let mut cursor = index.query(&plan, cx).expect("a cursor");
    let mut paths = Vec::new();
    while let Some(row) = cursor.next_row().expect("a row") {
        assert!(!row.is_virtual);
        let score = row
            .columns
            .iter()
            .find(|(name, _)| name == "jcr:score")
            .and_then(|(_, value)| value.as_ref());
        assert!(matches!(
            score.map(|value| &value.values[..]),
            Some([Value::Double(_)])
        ));
        paths.push(row.path);
    }
    assert_eq!(cursor.read_count(), paths.len() as u64);
    paths
}

/// The paths of one unbounded search of `LuceneIndex`'s request for a
/// condition of every property, in Lucene's order.
fn hits(cx: &QueryContext<'_>, text: &str) -> Vec<String> {
    let node = index_node_of_any_version(cx, OLD)
        .expect("opens")
        .expect("an index node");
    let state = definition_node(cx, OLD).expect("the definition");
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
    let analyzer: Analyzer = definition_analyzer(&node.definition.rules, OLD).expect("an analyzer");
    let mut filter = filter(None, text);
    filter.matches_all_types = true;
    let query = lucene_request(&Request {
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
    let searcher = IndexSearcher::new(&reader, cx.settings.boolean_clause_limit);
    let found = searcher.search(&query, None, 1000).expect("hits");
    found
        .score_docs
        .iter()
        .map(|hit| {
            let (leaf, local) = searcher.leaf_of(hit.doc).expect("inside");
            let document = leaf.document(local).expect("a document");
            document
                .fields
                .iter()
                .find_map(|(number, value)| match value {
                    StoredValue::Text(text)
                        if leaf
                            .field_by_number(*number)
                            .is_some_and(|field| field.name == ":path") =>
                    {
                        Some(text.clone())
                    }
                    _ => None,
                })
                .expect("a stored path")
        })
        .collect()
}

/// Sling's aggregation of `hits`: each path, then the file of a file's
/// `jcr:content`, each once.
fn aggregated(hits: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut rows = Vec::new();
    for hit in hits {
        let mut paths = vec![hit.clone()];
        for file in ["/content/f/file1", "/content/f/file2"] {
            if *hit == format!("{file}/jcr:content") {
                paths.push(file.to_owned());
            }
        }
        rows.extend(paths.into_iter().filter(|path| seen.insert(path.clone())));
    }
    rows
}

// ---------------------------------------------------------------------------
// QI §8.2 #4: the version gate.

// The engine's type tests on the selector's index: `AggregateIndex
// implements AdvanceFulltextQueryIndex` and is no `NativeQueryIndex`;
// `LucenePropertyIndex extends FulltextIndex`, which is both.
#[test]
fn the_aggregate_index_is_full_text_but_not_native() {
    let aggregate = AggregateLuceneIndex::new(NO_STORE);
    assert!(aggregate.is_full_text_query_index());
    assert!(!aggregate.is_native_query_index());
    let lucene = LucenePropertyIndex::new(NO_STORE);
    assert!(lucene.is_full_text_query_index());
    assert!(lucene.is_native_query_index());
}

#[test]
fn a_compat_version_1_definition_is_answered_by_the_aggregate_lucene_index() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let hello = filter(None, "hello");
    assert_eq!(
        description(&cx, &hello),
        r#"aggregate :fulltext:hello ft:("hello")"#
    );
    // The V2 definition is `LucenePropertyIndex`'s, with its own text; the
    // V1 one is not.
    let property_plans = LucenePropertyIndex::new(NO_STORE)
        .plans(&hello, &[], &cx)
        .expect("plans");
    let names: Vec<&str> = property_plans
        .iter()
        .map(|plan| plan.plan_name.as_str())
        .collect();
    assert_eq!(names, ["/oak:index/fresh"]);
    let text = LucenePropertyIndex::new(NO_STORE)
        .plan_description(&property_plans[0], &cx)
        .expect("a description");
    assert!(text.lossy().starts_with("lucene:fresh\n"), "{text:?}");
    // The rows: Lucene's hits in score order, each `jcr:content` of a file
    // followed by the file.
    let found = hits(&cx, "hello");
    assert_eq!(found.len(), 4, "{found:?}");
    let expected = aggregated(&found);
    assert_eq!(expected.len(), 6);
    assert_eq!(rows(&cx, &hello), expected);
}

#[test]
fn the_plan_carries_the_definition_s_costs_and_no_name() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let plan = plan_of(&cx, &filter(None, "hello"));
    let num_docs = index_node_of_any_version(&cx, OLD)
        .expect("opens")
        .expect("an index node")
        .statistics
        .num_docs();
    assert_eq!(plan.estimated_entry_count, i64::from(num_docs));
    assert_eq!(plan.cost_per_entry.to_bits(), 1.5_f64.to_bits());
    assert_eq!(plan.cost_per_execution.to_bits(), 1.0_f64.to_bits());
    assert!(plan.is_fulltext_index && plan.is_delayed && !plan.includes_node_data);
    assert!(plan.sort_order.is_none() && plan.plan_name.is_empty());
    // The aggregation filter matches every type.
    assert!(plan.filter.matches_all_types);
}

#[test]
fn without_a_full_text_condition_or_a_v1_definition_there_is_no_plan() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let mut bare = filter(None, "hello");
    bare.full_text_constraint = None;
    let index = AggregateLuceneIndex::new(NO_STORE);
    assert!(index.plans(&bare, &[], &cx).expect("plans").is_empty());
    // Before the change the definition is V2: no plan here.
    let v2 = committed_v2();
    let repository = Repository::open(&v2.0).expect("the store");
    let cx = context(&repository);
    assert!(
        index
            .plans(&filter(None, "hello"), &[], &cx)
            .expect("plans")
            .is_empty()
    );
}

/// The store before `old` becomes compatVersion 1.
fn committed_v2() -> Scratch {
    let scratch = Scratch::new("lucene-compat-v2");
    let old = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "2");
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
    commit(
        &scratch,
        &[add("/content/a", "nt:unstructured", Some("hello"))],
    );
    scratch
}

// ---------------------------------------------------------------------------
// The composite conditions `AggregateIndex` splits.

#[test]
fn an_and_is_the_intersection_of_its_terms_cursors() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let both = filter(None, "hello world");
    // One plan per term, each `planDescription` and a space, in the
    // `HashMap` order of their paths (` and(1)` before ` and(0)`).
    assert_eq!(
        description(&cx, &both),
        r#"aggregate :fulltext:world ft:("world") :fulltext:hello ft:("hello") "#
    );
    let plan = plan_of(&cx, &both);
    assert_eq!(plan.plan_name, "null,null");
    assert_eq!(
        plan.estimated_entry_count,
        2 * plan_of(&cx, &filter(None, "hello")).estimated_entry_count
    );
    // `hello`'s rows that `world`'s cursor also returns.
    let world: HashSet<String> = rows(&cx, &filter(None, "world")).into_iter().collect();
    assert_eq!(
        world,
        HashSet::from([
            "/content/f/file1/jcr:content".to_owned(),
            "/content/f/file1".to_owned()
        ])
    );
    let expected: Vec<String> = aggregated(&hits(&cx, "hello"))
        .into_iter()
        .filter(|path| world.contains(path))
        .collect();
    assert_eq!(rows(&cx, &both), expected);
}

#[test]
fn an_or_concatenates_its_terms_cursors() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    assert_eq!(
        rows(&cx, &filter(None, "world OR there")),
        [
            "/content/f/file1/jcr:content",
            "/content/f/file1",
            "/content/f/file2/jcr:content",
            "/content/f/file2",
        ]
    );
}

#[test]
fn a_negated_term_keeps_the_condition_whole() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let without = filter(None, "hello -world");
    assert_eq!(
        description(&cx, &without),
        r#"aggregate +:fulltext:hello -:fulltext:world ft:("hello" -"world")"#
    );
    let found = rows(&cx, &without);
    assert_eq!(found, aggregated(&hits(&cx, "hello -world")));
    assert!(
        !found
            .iter()
            .any(|path| path.starts_with("/content/f/file1"))
    );
}

// ---------------------------------------------------------------------------
// `LuceneIndex.getLuceneRequest`'s own forms.

/// The request text of `filter` for the plan text.
fn request_text(cx: &QueryContext<'_>, filter: &Filter, non_full_text: bool) -> String {
    let node = index_node_of_any_version(cx, OLD)
        .expect("opens")
        .expect("an index node");
    let analyzer = definition_analyzer(&node.definition.rules, OLD).expect("an analyzer");
    let query = lucene_request(&Request {
        filter,
        reader: Reader::Plan,
        non_full_text_constraints: non_full_text,
        definition: &node.definition,
        analyzer: &analyzer,
        settings: cx.settings,
        binaries: NO_STORE,
    })
    .expect("a request")
    .into_query()
    .expect("a query");
    query_to_string(&query)
}

#[test]
fn the_request_is_lucene_index_s_own() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    // A wildcard in the gap before a token joins it to that token
    // (`tokenize`); several tokens are a phrase, or MUST clauses when one
    // is a wildcard.
    assert_eq!(
        request_text(&cx, &filter(None, "hel*"), true),
        ":fulltext:hel*"
    );
    assert_eq!(
        request_text(&cx, &filter(None, "\"hello world\""), true),
        r#":fulltext:"hello world""#
    );
    assert_eq!(
        request_text(&cx, &filter(None, "\"he* world\""), true),
        ":fulltext:he*world"
    );
    assert_eq!(
        request_text(&cx, &filter(None, "\"big he*\""), true),
        "+:fulltext:big +:fulltext:he*"
    );
    // A relative property searches its last element; the plan text names
    // the parent, and the path is left to the engine.
    let mut relative = filter(Some("jcr:content/text"), "hello");
    relative.path_restriction = PathRestriction::Exact;
    relative.path = "/content/f/file1".into();
    assert_eq!(
        description(&cx, &relative),
        r#"aggregate text:hello ft:(jcr:content/text:"hello") parent:jcr:content"#
    );
    // Without a parent, an exact path is a `:path` term, and a restriction
    // of a type the rule does not include is left to the engine.
    let mut exact = filter(None, "hello");
    exact.path_restriction = PathRestriction::Exact;
    exact.path = "/content/f/plain".into();
    exact
        .restrict_property(
            "text",
            Operator::Equal,
            Some(PropertyValue::single(
                PropertyType::String,
                Value::String("x".into()),
            )),
            None,
            NO_STORE,
        )
        .expect("restricted");
    assert_eq!(
        request_text(&cx, &exact, true),
        "+:fulltext:hello +:path:/content/f/plain"
    );
}

// `BooleanQuery.add` throws `TooManyClauses` at the clause past the
// image's `booleanClauseLimit` (1024).
#[test]
fn an_or_past_the_clause_limit_throws_too_many_clauses() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let node = index_node_of_any_version(&cx, OLD)
        .expect("opens")
        .expect("an index node");
    let analyzer = definition_analyzer(&node.definition.rules, OLD).expect("an analyzer");
    let request = |terms: usize| {
        let words: Vec<String> = (0..terms).map(|i| format!("w{i}")).collect();
        let filter = filter(None, &words.join(" OR "));
        lucene_request(&Request {
            filter: &filter,
            reader: Reader::Plan,
            non_full_text_constraints: true,
            definition: &node.definition,
            analyzer: &analyzer,
            settings: cx.settings,
            binaries: NO_STORE,
        })
        .map(|_| ())
    };
    assert_eq!(request(1024), Ok(()));
    let error = request(1025).expect_err("too many clauses");
    assert_eq!(
        error.java_class,
        "org.apache.lucene.search.BooleanQuery$TooManyClauses"
    );
    assert_eq!(error.message, "maxClauseCount is set to 1024");
}

#[test]
fn a_relative_condition_on_a_property_no_document_has_finds_nothing() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    // `:fulltext` holds every property, so `hello` on `jcr:content/x`
    // searches `x`, which no document has: no rows, and no error.
    assert_eq!(
        rows(&cx, &filter(Some("jcr:content/x"), "hello")),
        Vec::<String>::new()
    );
}

#[test]
fn a_relative_parent_property_is_an_illegal_argument() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository);
    let Err(error) =
        AggregateLuceneIndex::new(NO_STORE).plans(&filter(Some("../x"), "hello"), &[], &cx)
    else {
        panic!("Oak throws");
    };
    assert_eq!(error.java_class, "java.lang.IllegalArgumentException");
    assert_eq!(error.message, "Relative parent is not supported:../x");
}

// ---------------------------------------------------------------------------
// QI §8.2 #4 end to end: the engine trusts the `aggregate lucene` rows.

/// The paths of the rows `query::run` delivers.
#[derive(Default)]
struct Paths(Vec<String>);

impl crate::query::RowSink for Paths {
    fn columns(&mut self, _: &crate::query::QueryColumns) -> std::io::Result<()> {
        Ok(())
    }

    fn row(&mut self, row: &crate::query::QueryRow) -> std::io::Result<()> {
        self.0.push(row.path.clone().unwrap_or_default());
        Ok(())
    }
}

/// A store whose only full-text definition is `old` (compatVersion 1),
/// with `z1`–`z3` as the image's `qv1` phase writes them and an `nt:file`
/// whose own node holds no text.
pub(super) fn version_one_only() -> Scratch {
    let scratch = Scratch::new("lucene-compat-engine");
    let mut types = standard_types();
    types.push(TypeDef::primary("nt:file"));
    let old = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "1")
        .boolean("reindex", true);
    disk_store(
        &scratch.0,
        &types,
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured").child("old", old),
            ),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    let lines = vec![
        add("/content/v", "nt:unstructured", None),
        add("/content/v/z1", "nt:unstructured", Some("zebra hello")),
        add("/content/v/z2", "nt:unstructured", Some("zebra")),
        add("/content/v/z3", "nt:unstructured", Some("zebra crossing")),
        add("/content/v/file", "nt:file", None),
        add(
            "/content/v/file/jcr:content",
            "nt:unstructured",
            Some("zebra"),
        ),
    ];
    commit(&scratch, &lines);
    scratch
}

/// The paths `statement` (SQL-2) gives over `repository`.
fn run_paths(repository: &Repository, statement: &str) -> Vec<String> {
    let request = crate::query::QueryRequest {
        statement: statement.to_owned(),
        language: crate::query::Language::Sql2,
        no_literals: false,
        limit: None,
        offset: None,
        bindings: Vec::new(),
        data_store: None,
    };
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(crate::query::STACK_SIZE)
            .spawn_scoped(scope, || {
                let mut paths = Paths::default();
                crate::query::run(repository, &repository.head(), &request, &mut paths)
                    .expect("Oak answers");
                paths.0
            })
            .expect("the query thread starts")
            .join()
            .expect("no panic")
    })
}

// Every row the V1 cursor yields stands, though evaluating `CONTAINS` on
// the node would reject `/content/v/file` (its text is its `jcr:content`'s)
// and, without `fullTextComparisonWithoutIndex`, every node; that
// evaluation's `evaluateStop` would also have ended the cursor after the
// first row.
#[test]
fn the_engine_keeps_every_aggregated_row() {
    let scratch = version_one_only();
    let repository = Repository::open(&scratch.0).expect("the store");
    let plan = run_paths(
        &repository,
        "EXPLAIN SELECT [jcr:path] FROM [nt:base] AS s WHERE CONTAINS(s.*, 'zebra')",
    );
    assert_eq!(plan.len(), 1);
    let rows = run_paths(
        &repository,
        "SELECT [jcr:path] FROM [nt:base] AS s WHERE CONTAINS(s.*, 'zebra')",
    );
    let found: HashSet<&str> = rows.iter().map(String::as_str).collect();
    for path in [
        "/content/v/z1",
        "/content/v/z2",
        "/content/v/z3",
        "/content/v/file",
    ] {
        assert!(found.contains(path), "{path} in {rows:?}");
    }
    let either = run_paths(
        &repository,
        "SELECT [jcr:path] FROM [nt:base] AS s \
         WHERE CONTAINS(s.*, 'zebra') OR CONTAINS(s.*, 'crossing')",
    );
    assert_eq!(either.len(), rows.len(), "{either:?}");
    let hello = run_paths(
        &repository,
        "SELECT [jcr:path] FROM [nt:unstructured] AS s WHERE CONTAINS(s.*, 'hello')",
    );
    assert_eq!(hello, ["/content/v/z1"]);
}

/// The paths `filter`'s cursor delivers before its error, and the error.
fn paths_until_error(cx: &QueryContext<'_>, filter: &Filter) -> (Vec<String>, QueryError) {
    let plan = plan_of(cx, filter);
    let index = AggregateLuceneIndex::new(NO_STORE);
    let mut cursor = index.query(&plan, cx).expect("a cursor");
    let mut paths = Vec::new();
    loop {
        match cursor.next_row() {
            Ok(Some(row)) => paths.push(row.path),
            Ok(None) => panic!("no error after {} rows", paths.len()),
            Err(error) => return (paths, error),
        }
    }
}

// QL §13.1: `LucenePathCursor`'s distinct filter checks the memory limit
// before each path (three known paths are past a limit of 2; the file the
// aggregation adds after its `jcr:content` is not one of them), and the
// read limit at each thousandth read, losing the row read.
#[test]
fn the_cursor_stops_at_the_memory_and_read_limits() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let hello = filter(None, "hello");
    let memory = Settings {
        limit_in_memory: 2,
        ..Settings::IMAGE
    };
    let cx = QueryContext {
        settings: &memory,
        ..context(&repository)
    };
    let (paths, error) = paths_until_error(&cx, &hello);
    assert_eq!(
        paths,
        [
            "/content/f/other/jcr:content",
            "/content/f/file2/jcr:content",
            "/content/f/file2",
            "/content/f/plain"
        ]
    );
    assert_eq!(error.java_class, "java.lang.UnsupportedOperationException");
    assert_eq!(
        error.message,
        "The query read more than 2 nodes in memory. To avoid running out of memory, \
         processing was stopped."
    );
    // The read limit is checked at every 10000th read.
    let scratch = Scratch::new("lucene-compat-reads");
    let old = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "1")
        .boolean("reindex", true);
    let mut many = Node::typed("nt:unstructured");
    for i in 0..10_000 {
        many = many.child(
            &format!("n{i}"),
            Node::typed("nt:unstructured").string("text", "hello"),
        );
    }
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured").child("old", old),
            ),
            (
                "content",
                Node::typed("nt:unstructured").child("many", many),
            ),
        ],
    );
    commit(&scratch, &[add("/content/other", "nt:unstructured", None)]);
    let repository = Repository::open(&scratch.0).expect("the store");
    let reads = Settings {
        limit_reads: 9_999,
        ..Settings::IMAGE
    };
    let cx = QueryContext {
        settings: &reads,
        ..context(&repository)
    };
    let (paths, error) = paths_until_error(&cx, &hello);
    assert_eq!(paths.len(), 9_999);
    assert_eq!(
        error.java_class,
        "org.apache.jackrabbit.oak.query.RuntimeNodeTraversalException"
    );
    assert_eq!(
        error.message,
        "The query read or traversed more than 9999 nodes. To avoid affecting other tasks, \
         processing was stopped."
    );
}
