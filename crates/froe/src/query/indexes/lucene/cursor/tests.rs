//! The Lucene cursor over froe-written indexes: QI §8.2 #13–#17 (order by
//! an ordered property, score order across batches, the relative property
//! plan, the synchronous property index, a failing request) and §8.4
//! #12–#14 (paging, a sort over mismatched doc values, an `IN` past the
//! clause limit), with the explanation column and the plan text.
//!
//! The committed stores hold synchronous definitions (no `async`), whose
//! `:data` froe's own commit writes, and a hybrid one whose lane has not
//! run, whose `:property-index` the commit writes. The expected rows follow
//! from the fixture's content; where an order is Lucene's (ties by
//! document), it is compared with one unbounded search over the same
//! reader.

use std::fmt::Write as _;

use super::batches;
use super::{Definition, LucenePropertyIndex, open_data};
use crate::content::property::PropertyType as ContentType;
use crate::index::lucene::search::api::LeafReaderView;
use crate::index::lucene::search::reader::view::IndexReaderView;
use crate::index::lucene::search::scoring::searcher::IndexSearcher;
use crate::index::lucene::writer::StoredValue;
use crate::java_hash::GenericJavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::lucene::planner::plan_result;
use crate::query::indexes::lucene::planner::text::description_head;
use crate::query::language::fulltext::full_text_constraint_str as full_text_constraint;
use crate::query::model::ast::{Operator, QueryOptions, Selector};
use crate::query::model::filter::Filter;
use crate::query::model::index_api::{
    IndexPlan, IndexRow, NodeTypeInfo, OrderEntry, QueryContext, QueryIndex,
};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, operations, standard_types};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::{EditOptions, apply_edit};

// ---------------------------------------------------------------------------
// Fixtures.

/// Nodes under `/content/q`.
const NODES: usize = 450;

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

/// A `propertyIndex` definition of `name`.
fn property(name: &str) -> Node {
    Node::typed("nt:unstructured")
        .string("name", name)
        .boolean("propertyIndex", true)
}

/// A compatVersion 2 definition with one rule for `node_type` holding
/// `properties`.
fn definition(node_type: &str, properties: Node) -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, "2")
        .boolean("evaluatePathRestrictions", true)
        .child(
            "indexRules",
            Node::typed("nt:unstructured")
                .child(
                    node_type,
                    Node::typed("nt:unstructured").child("properties", properties.ordered()),
                )
                .ordered(),
        )
}

/// QI §8.2's `qtest`: `status {propertyIndex, ordered}`, `count
/// {propertyIndex, ordered, type=Long}`, `title {analyzed,
/// nodeScopeIndex}`.
fn qtest() -> Node {
    definition(
        "nt:unstructured",
        Node::typed("nt:unstructured")
            .child("status", property("status").boolean("ordered", true))
            .child(
                "count",
                property("count")
                    .boolean("ordered", true)
                    .string("type", "Long"),
            )
            .child(
                "title",
                Node::typed("nt:unstructured")
                    .string("name", "title")
                    .boolean("analyzed", true)
                    .boolean("nodeScopeIndex", true),
            ),
    )
}

/// `mismatch`: `size {propertyIndex, ordered}` without a type, over Long
/// values: SORTED doc values (the undeclared type is STRING) that a LONG
/// sort meets (QI §8.4 #13).
fn mismatch() -> Node {
    definition(
        "nt:unstructured",
        Node::typed("nt:unstructured").child("size", property("size").boolean("ordered", true)),
    )
}

/// The title of node `i`: three shapes, so that scores tie in groups.
fn title(i: usize) -> &'static str {
    match i % 3 {
        0 => "apple",
        1 => "apple pear",
        _ => "apple apple",
    }
}

/// The status of node `i`: `a`, `b`, or none for every fifth node.
fn status(i: usize) -> Option<&'static str> {
    match i % 5 {
        4 => None,
        r if r % 2 == 0 => Some("a"),
        _ => Some("b"),
    }
}

/// The count of node `i`: none for every seventh node, else a value that
/// repeats (ties), negative for some.
fn count(i: usize) -> Option<i64> {
    (i % 7 != 6).then(|| i64::try_from(i % 23).expect("small") - 5)
}

/// Applies `lines` (JSON add-node operations) to the store at `scratch`.
fn commit(scratch: &Scratch, lines: &[String]) {
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    apply_edit(&scratch.0, operations(&borrowed), EditOptions::default()).expect("committed");
}

/// The store of `qtest` and `mismatch` over [`NODES`] nodes under
/// `/content/q`.
fn committed() -> Scratch {
    let scratch = Scratch::new("lucene-cursor");
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured")
                    .child("qtest", qtest())
                    .child("mismatch", mismatch()),
            ),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    let mut lines =
        vec![r#"{"op":"add-node","path":"/content/q","primaryType":"nt:unstructured"}"#.to_owned()];
    for i in 0..NODES {
        let mut properties = format!(
            r#""title":{{"type":"String","value":"{}"}},"size":{{"type":"Long","value":{i}}}"#,
            title(i)
        );
        if let Some(status) = status(i) {
            let _ = write!(
                properties,
                r#","status":{{"type":"String","value":"{status}"}}"#
            );
        }
        if let Some(count) = count(i) {
            let _ = write!(properties, r#","count":{{"type":"Long","value":{count}}}"#);
        }
        lines.push(format!(
            r#"{{"op":"add-node","path":"/content/q/n{i}","primaryType":"nt:unstructured","properties":{{{properties}}}}}"#
        ));
    }
    commit(&scratch, &lines);
    scratch
}

/// A selector's filter over `node_type`, whose supertypes (itself
/// included) are `supertypes`.
fn filter(node_type: &str, supertypes: &[&str]) -> Filter {
    let mut set = GenericJavaHashSet::new();
    for name in supertypes {
        set.insert((*name).to_owned());
    }
    let selector = Selector {
        node_type: node_type.to_owned(),
        node_type_name: Some(node_type.to_owned()),
        is_mixin: false,
        selector_name: "a".to_owned(),
        matches_all_types: node_type == "nt:base",
        supertypes: set,
        primary_types: GenericJavaHashSet::new(),
        mixin_types: GenericJavaHashSet::new(),
    };
    Filter::new(&selector, String::new(), QueryOptions::default())
}

/// `select * from [nt:unstructured]`.
fn unstructured() -> Filter {
    filter("nt:unstructured", &["nt:unstructured", "nt:base"])
}

fn string(value: &str) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(value.into()))
}

/// `restrictProperty(name, operator, value)`.
fn restrict(filter: &mut Filter, name: &str, operator: Operator, value: Option<&str>) {
    filter
        .restrict_property(name, operator, value.map(string), None, NO_STORE)
        .expect("restricted");
}

/// `contains(*, '<text>')`.
fn contains(filter: &mut Filter, text: &str) {
    filter.full_text_constraint = Some(
        full_text_constraint(None, text, &format!("'{text}'"), &Settings::IMAGE)
            .expect("Oak's parser accepts it"),
    );
}

/// An ascending or descending order entry.
fn order(name: &str, property_type: Option<PropertyType>, descending: bool) -> OrderEntry {
    OrderEntry {
        property_name: name.into(),
        property_type,
        descending,
    }
}

/// The query's context over `repository`.
fn context<'r>(repository: &'r Repository, settings: &'r Settings) -> QueryContext<'r> {
    QueryContext {
        provider: repository,
        root: repository.content_root().expect("a root"),
        settings,
        node_types: &NoTypes,
        data_store: None,
    }
}

/// The plan `index` makes of `filter` and `sort` from the definition at
/// `path`.
fn plan_of(cx: &QueryContext<'_>, filter: &Filter, sort: &[OrderEntry], path: &str) -> IndexPlan {
    LucenePropertyIndex::new(NO_STORE)
        .plans(filter, sort, cx)
        .expect("plans")
        .into_iter()
        .find(|plan| plan.plan_name == path)
        .unwrap_or_else(|| panic!("no plan from {path}"))
}

/// Every row the cursor of `plan` returns.
fn rows_of(cx: &QueryContext<'_>, plan: &IndexPlan) -> Result<Vec<IndexRow>, QueryError> {
    let index = LucenePropertyIndex::new(NO_STORE);
    let mut cursor = index.query(plan, cx)?;
    let mut rows = Vec::new();
    while let Some(row) = cursor.next_row()? {
        rows.push(row);
    }
    assert_eq!(cursor.read_count(), rows.len() as u64);
    Ok(rows)
}

/// The rows of `filter` and `sort` planned by the definition at `path`.
fn rows(scratch: &Scratch, filter: &Filter, sort: &[OrderEntry], path: &str) -> Vec<IndexRow> {
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    let plan = plan_of(&cx, filter, sort, path);
    rows_of(&cx, &plan).expect("rows")
}

/// A row's `jcr:score`.
fn score(row: &IndexRow) -> f64 {
    let (_, value) = row
        .columns
        .iter()
        .find(|(name, _)| name == "jcr:score")
        .expect("a score column");
    match value.as_ref().map(|value| &value.values[..]) {
        Some([Value::Double(score)]) => *score,
        other => panic!("not a double: {other:?}"),
    }
}

/// A row's column `name`, as a string.
fn column(row: &IndexRow, name: &str) -> Option<String> {
    let (_, value) = row.columns.iter().find(|(column, _)| column == name)?;
    match value.as_ref().map(|value| &value.values[..]) {
        Some([Value::String(text)]) => Some(text.clone().into_lossy()),
        other => panic!("not a string: {other:?}"),
    }
}

/// The paths of `rows`.
fn paths(rows: &[IndexRow]) -> Vec<String> {
    rows.iter().map(|row| row.path.clone()).collect()
}

/// The node of `/content/q/n<i>`.
fn node(i: usize) -> String {
    format!("/content/q/n{i}")
}

/// The paths of one unbounded search of `plan`'s request over the same
/// reader, in Lucene's order (score, then document), with their scores.
fn unbounded(cx: &QueryContext<'_>, plan: &IndexPlan) -> Vec<(String, f32)> {
    let result = plan_result(plan).expect("a result");
    let definition = Definition::read(result, cx).expect("the definition");
    let features = definition.features(&plan.filter).expect("features");
    let query = batches::request(plan, &definition, &features, NO_STORE, cx).expect("a query");
    let directory = open_data(&definition, cx).expect("opens").expect(":data");
    let reader = IndexReaderView::open(&directory)
        .expect("a reader")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, cx.settings.boolean_clause_limit);
    let hits = searcher.search(&query, None, 100_000).expect("hits");
    hits.score_docs
        .iter()
        .map(|hit| {
            let (leaf, local) = searcher.leaf_of(hit.doc).expect("inside");
            let document = leaf.document(local).expect("a document");
            let path = document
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
                .expect("a stored path");
            (path, hit.score)
        })
        .collect()
}

// ---------------------------------------------------------------------------
// QI §8.2 #13: order by an ordered property.

#[test]
fn an_ordered_property_sorts_the_rows_with_a_nan_score() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    // The index of `/content/q/n<i>` in the path.
    let number = |path: &str| -> usize {
        path.strip_prefix("/content/q/n")
            .and_then(|i| i.parse().ok())
            .expect("a node")
    };
    // `order by [count]`, `order by [count] desc` (LONG doc values) and
    // `order by [status]` (SORTED), each over the existence query of the
    // sort entry; ties keep document order, which one unbounded search of
    // the same constant-score query gives.
    let cases: [(&str, Option<PropertyType>, bool); 3] = [
        ("count", Some(PropertyType::Long), false),
        ("count", Some(PropertyType::Long), true),
        ("status", Some(PropertyType::String), false),
    ];
    for (name, property_type, descending) in cases {
        let sort = [order(name, property_type, descending)];
        let plan = plan_of(&cx, &unstructured(), &sort, "/oak:index/qtest");
        let found = rows_of(&cx, &plan).expect("rows");
        assert!(found.iter().all(|row| score(row).is_nan()));
        let documents = unbounded(&cx, &plan);
        let first = documents.first().expect("hits").1;
        assert!(
            documents
                .iter()
                .all(|(_, score)| score.to_bits() == first.to_bits())
        );
        let mut expected: Vec<String> = documents.into_iter().map(|(path, _)| path).collect();
        // A stable sort by value keeps the document order of ties.
        if name == "count" {
            let value = |path: &String| count(number(path)).expect("only nodes with a count");
            if descending {
                expected.sort_by_key(|path| std::cmp::Reverse(value(path)));
            } else {
                expected.sort_by_key(value);
            }
        } else {
            expected.sort_by_key(|path| status(number(path)).expect("only nodes with a status"));
        }
        assert_eq!(
            expected.len(),
            (0..NODES)
                .filter(|&i| if name == "count" {
                    count(i).is_some()
                } else {
                    status(i).is_some()
                })
                .count()
        );
        assert_eq!(paths(&found), expected, "{name} descending: {descending}");
    }
}

// ---------------------------------------------------------------------------
// QI §8.2 #14 and §8.4 #12: score order across the batch boundaries.

#[test]
fn score_order_survives_the_batch_boundaries() {
    let scratch = committed();
    let mut filter = unstructured();
    contains(&mut filter, "apple");
    let sort = [order("jcr:score", None, true)];
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    let plan = plan_of(&cx, &filter, &sort, "/oak:index/qtest");
    let found = rows_of(&cx, &plan).expect("rows");
    // Every node matches: the 450 hits span the batches of 50, 100, 200
    // and 400.
    assert_eq!(found.len(), NODES);
    let expected = unbounded(&cx, &plan);
    let found: Vec<(String, f64)> = found
        .iter()
        .map(|row| (row.path.clone(), score(row)))
        .collect();
    let expected: Vec<(String, f64)> = expected
        .into_iter()
        .map(|(path, score)| (path, f64::from(score)))
        .collect();
    assert_eq!(found, expected);
    // The three title shapes score in three groups, whose ties are many.
    let mut scores: Vec<u64> = found.iter().map(|(_, score)| score.to_bits()).collect();
    scores.dedup();
    assert_eq!(scores.len(), 3);
}

// ---------------------------------------------------------------------------
// QI §8.2 #15: the relative property plan.

#[test]
fn a_relative_property_plan_reports_each_parent_once() {
    let scratch = Scratch::new("lucene-cursor-relative");
    // An inherited `nt:base` rule registers under the subtypes the
    // registry records for `nt:base`.
    let mut types = standard_types();
    for node_type in &mut types {
        if node_type.name == "nt:base" {
            node_type.primary_subtypes = vec!["nt:unstructured"];
        }
    }
    disk_store(
        &scratch.0,
        &types,
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured").child(
                    "rel",
                    definition(
                        "nt:base",
                        Node::typed("nt:unstructured").child("status", property("status")),
                    ),
                ),
            ),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    let mut lines =
        vec![r#"{"op":"add-node","path":"/content/r","primaryType":"nt:unstructured"}"#.to_owned()];
    for i in 0..4 {
        lines.push(format!(
            r#"{{"op":"add-node","path":"/content/r/p{i}","primaryType":"nt:unstructured"}}"#
        ));
        let status = if i == 1 { "b" } else { "a" };
        lines.push(format!(
            r#"{{"op":"add-node","path":"/content/r/p{i}/jcr:content","primaryType":"nt:unstructured","properties":{{"status":{{"type":"String","value":"{status}"}}}}}}"#
        ));
    }
    // A second child of `p0` with the value: it maps to `p0` as well.
    lines.push(
        r#"{"op":"add-node","path":"/content/r/p0/other","primaryType":"nt:unstructured","properties":{"status":{"type":"String","value":"a"}}}"#
            .to_owned(),
    );
    commit(&scratch, &lines);
    let mut filter = filter("nt:base", &["nt:base"]);
    restrict(
        &mut filter,
        "jcr:content/status",
        Operator::Equal,
        Some("a"),
    );
    let found = rows(&scratch, &filter, &[], "/oak:index/rel");
    let mut found = paths(&found);
    found.sort();
    assert_eq!(
        found,
        vec!["/content/r/p0", "/content/r/p2", "/content/r/p3"]
    );
    // QL §13.1: the distinct filter checks the memory limit before each
    // path; the third parent is past a limit of 1.
    let repository = Repository::open(&scratch.0).expect("the store");
    let settings = Settings {
        limit_in_memory: 1,
        ..Settings::IMAGE
    };
    let cx = context(&repository, &settings);
    let plan = plan_of(&cx, &filter, &[], "/oak:index/rel");
    let Err(error) = rows_of(&cx, &plan) else {
        panic!("past the memory limit");
    };
    assert_eq!(error.java_class, "java.lang.UnsupportedOperationException");
    assert_eq!(
        error.message,
        "The query read more than 1 nodes in memory. To avoid running out of memory, \
         processing was stopped."
    );
}

// ---------------------------------------------------------------------------
// QI §8.2 #16: the synchronous property index.

#[test]
fn a_synchronous_property_index_answers_first_with_score_zero() {
    let scratch = Scratch::new("lucene-cursor-hybrid");
    let hybrid = definition(
        "nt:unstructured",
        Node::typed("nt:unstructured").child("status", property("status").boolean("sync", true)),
    )
    .multiple("async", ContentType::String, &["async", "sync"]);
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            (
                "oak:index",
                Node::typed("nt:unstructured").child("hybrid", hybrid),
            ),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    let mut lines =
        vec![r#"{"op":"add-node","path":"/content/q","primaryType":"nt:unstructured"}"#.to_owned()];
    for i in 0..20 {
        if let Some(status) = status(i) {
            lines.push(format!(
                r#"{{"op":"add-node","path":"/content/q/n{i}","primaryType":"nt:unstructured","properties":{{"status":{{"type":"String","value":"{status}"}}}}}}"#
            ));
        }
    }
    commit(&scratch, &lines);
    let mut filter = unstructured();
    restrict(&mut filter, "status", Operator::Equal, Some("a"));
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    let plan = plan_of(&cx, &filter, &[], "/oak:index/hybrid");
    let index = LucenePropertyIndex::new(NO_STORE);
    let description = index.plan_description(&plan, &cx).expect("a description");
    let head = description_head(&plan, plan_result(&plan).expect("a result"));
    assert_eq!(
        &description.lossy()[head.len()..],
        "    luceneQuery: status:a\n    propertyCondition: status a\n"
    );
    // The lane has not run: the Lucene index is empty, and every row comes
    // from `:property-index`, with score 0.
    let found = rows_of(&cx, &plan).expect("rows");
    let mut found_paths = paths(&found);
    found_paths.sort();
    let mut expected: Vec<String> = (0..20)
        .filter(|&i| status(i) == Some("a"))
        .map(node)
        .collect();
    expected.sort();
    assert_eq!(found_paths, expected);
    assert!(
        found
            .iter()
            .all(|row| score(row).to_bits() == 0.0_f64.to_bits())
    );
    assert!(
        found
            .iter()
            .all(|row| column(row, "oak:scoreExplanation").is_none())
    );
}

// ---------------------------------------------------------------------------
// QI §8.2 #17 and §8.4 #13–#14: a failing request is no rows.

#[test]
fn like_on_a_long_property_fails_the_explain_and_returns_no_rows() {
    let scratch = committed();
    let mut filter = unstructured();
    restrict(&mut filter, "count", Operator::Like, Some("1%"));
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    let plan = plan_of(&cx, &filter, &[], "/oak:index/qtest");
    let index = LucenePropertyIndex::new(NO_STORE);
    let error = index
        .plan_description(&plan, &cx)
        .expect_err("EXPLAIN fails");
    assert!(error.refusal.is_none(), "{error:?}");
    assert_eq!(rows_of(&cx, &plan).expect("no failure"), Vec::new());
}

#[test]
fn a_sort_over_mismatched_doc_values_returns_no_rows() {
    let scratch = committed();
    // `size` declares no type: its doc values are SORTED (the declared
    // type defaults to STRING). A LONG entry sorts it as LONG, which
    // Lucene's `getLongs` rejects inside `loadDocs`.
    let mut filter = unstructured();
    restrict(&mut filter, "size", Operator::NotEqual, None);
    let sort = [order("size", Some(PropertyType::Long), false)];
    assert_eq!(
        rows(&scratch, &filter, &sort, "/oak:index/mismatch"),
        Vec::new()
    );
    // An undefined entry sorts it as STRING: by the values' text.
    let sort = [order("size", None, false)];
    let found = rows(&scratch, &filter, &sort, "/oak:index/mismatch");
    let mut expected: Vec<usize> = (0..NODES).collect();
    expected.sort_by_key(ToString::to_string);
    assert_eq!(
        paths(&found),
        expected.into_iter().map(node).collect::<Vec<_>>()
    );
}

#[test]
fn an_in_list_past_the_clause_limit_returns_no_rows() {
    let scratch = committed();
    let mut filter = unstructured();
    // 1025 values, `a` (which half the nodes hold) among them.
    let values: Vec<PropertyValue> = std::iter::once(string("a"))
        .chain((1..1025).map(|i| string(&format!("v{i}"))))
        .collect();
    filter
        .restrict_property_as_list("status", values, NO_STORE)
        .expect("restricted");
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    // Planning builds no query; the EXPLAIN's `BooleanQuery.add` throws,
    // and the cursor's throws inside `loadDocs`.
    let plan = plan_of(&cx, &filter, &[], "/oak:index/qtest");
    let error = LucenePropertyIndex::new(NO_STORE)
        .plan_description(&plan, &cx)
        .expect_err("too many clauses");
    assert_eq!(
        (error.java_class.as_str(), error.message.lossy()),
        (
            "org.apache.lucene.search.BooleanQuery$TooManyClauses",
            "maxClauseCount is set to 1024"
        )
    );
    assert_eq!(rows_of(&cx, &plan).expect("no failure"), Vec::new());
    // 1024 values are a request: the nodes holding `a`.
    let mut filter = unstructured();
    let values: Vec<PropertyValue> = std::iter::once(string("a"))
        .chain((1..1024).map(|i| string(&format!("v{i}"))))
        .collect();
    filter
        .restrict_property_as_list("status", values, NO_STORE)
        .expect("restricted");
    let plan = plan_of(&cx, &filter, &[], "/oak:index/qtest");
    let found = rows_of(&cx, &plan).expect("rows");
    assert_eq!(
        found.len(),
        (0..NODES).filter(|&i| status(i) == Some("a")).count()
    );
}

// ---------------------------------------------------------------------------
// QI §8.4 #15 and §3.8: the explanation column and the plan text.

#[test]
fn the_explanation_column_is_the_hit_explanation() {
    let scratch = committed();
    let mut filter = unstructured();
    contains(&mut filter, "pear");
    restrict(
        &mut filter,
        "oak:scoreExplanation",
        Operator::NotEqual,
        None,
    );
    assert!(
        filter
            .property_restriction("oak:scoreExplanation")
            .is_some_and(crate::query::model::filter::PropertyRestriction::is_not_null_restriction)
    );
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    let plan = plan_of(&cx, &filter, &[], "/oak:index/qtest");
    let found = rows_of(&cx, &plan).expect("rows");
    assert_eq!(found.len(), NODES / 3);
    // Each row's explanation is the searcher's, its value the score.
    let result = plan_result(&plan).expect("a result");
    let definition = Definition::read(result, &cx).expect("the definition");
    let features = definition.features(&plan.filter).expect("features");
    let query = batches::request(&plan, &definition, &features, NO_STORE, &cx).expect("a query");
    let directory = open_data(&definition, &cx).expect("opens").expect(":data");
    let reader = IndexReaderView::open(&directory)
        .expect("a reader")
        .expect("a commit");
    let searcher = IndexSearcher::new(&reader, cx.settings.boolean_clause_limit);
    let hits = searcher.search(&query, None, 1000).expect("hits");
    for (row, hit) in found.iter().zip(&hits.score_docs) {
        let explanation = column(row, "oak:scoreExplanation").expect("an explanation");
        let expected = searcher
            .explain(&query, hit.doc)
            .expect("explained")
            .to_string();
        assert_eq!(explanation, expected);
        assert!(
            explanation.starts_with(&format!("{} = ", hit.score)),
            "{explanation}"
        );
    }
    // Without the restriction there is no such column.
    let mut filter = unstructured();
    contains(&mut filter, "pear");
    let found = rows(&scratch, &filter, &[], "/oak:index/qtest");
    assert!(
        found
            .iter()
            .all(|row| column(row, "oak:scoreExplanation").is_none())
    );
}

#[test]
fn the_plan_text_continues_with_the_request_and_the_order() {
    let scratch = committed();
    let mut filter = unstructured();
    restrict(&mut filter, "status", Operator::Equal, Some("a"));
    contains(&mut filter, "apple");
    let sort = [
        order("count", Some(PropertyType::Long), false),
        order("status", None, true),
    ];
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = context(&repository, &Settings::IMAGE);
    let plan = plan_of(&cx, &filter, &sort, "/oak:index/qtest");
    let description = LucenePropertyIndex::new(NO_STORE)
        .plan_description(&plan, &cx)
        .expect("a description");
    let head = description_head(&plan, plan_result(&plan).expect("a result"));
    assert!(description.lossy().starts_with(&head));
    assert_eq!(
        &description.lossy()[head.len()..],
        // The node-scope term searches `title`'s own field too (task 1356);
        // `FullTextTerm.toString` quotes the term.
        "    luceneQuery: +(full:title:apple :fulltext:apple) +status:a\n\
         \x20   sortOrder: [{ propertyName : count, propertyType : LONG, order : ASCENDING }, \
         { propertyName : status, propertyType : UNDEFINED, order : DESCENDING }]\n\
         \x20   fulltextCondition: \"apple\"\n"
    );
    assert_eq!(
        LucenePropertyIndex::new(NO_STORE).cost_info(&plan),
        format!(
            "{{ perEntry: {}, perExecution: {}, count: {} }}",
            crate::java_number::double_to_string(plan.cost_per_entry),
            crate::java_number::double_to_string(plan.cost_per_execution),
            plan.estimated_entry_count
        )
    );
}

// ---------------------------------------------------------------------------
// The full-text query's stack.

#[test]
fn deep_full_text_nesting_runs_on_the_sized_thread() {
    let scratch = committed();
    let depth = Settings::IMAGE.fulltext_nesting_limit - 1;
    let text = format!("{}apple{}", "(".repeat(depth), ")".repeat(depth));
    // Parsing the language's expression is the engine's work, on its own
    // sized thread; the index parses the text again on its own.
    let expression = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(move || {
            full_text_constraint(None, &text, &format!("'{text}'"), &Settings::IMAGE)
                .expect("Oak's parser accepts it")
        })
        .expect("a thread")
        .join()
        .expect("no panic");
    let mut filter = unstructured();
    filter.full_text_constraint = Some(expression);
    let found = rows(&scratch, &filter, &[], "/oak:index/qtest");
    assert_eq!(found.len(), NODES);
}
