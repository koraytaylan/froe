//! The Lucene planner over froe-written indexes: QI §8.2 #1–#5 and #18
//! (discovery, the plan text's head, the entry-count estimate with and
//! without a path restriction, index-node presence, the version gate, the
//! node-type flag, and `option(index name / tag)` with `selectionPolicy`),
//! and the cost arithmetic of QI §3.4 over hand-made statistics.
//!
//! The committed store holds synchronous definitions (no `async`), whose
//! `:data` froe's own commit writes; the expected estimates follow from the
//! fixture's counts by QI §3.4's formula, independently of the reader.

use super::cost::{self, PlannedProperty};
use super::statistics::IndexStatistics;
use super::text::description_head;
use super::{index_node, index_node_paths, plan_result, plans};
use crate::content::property::PropertyType as ContentType;
use crate::java_hash::GenericJavaHashSet;
use crate::query::model::ast::{Operator, QueryOptions, Selector};
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{IndexPlan, NodeTypeInfo, OrderEntry, QueryContext};
use crate::query::model::settings::{Settings, StrictPathRestriction};
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::store::Repository;
use crate::writer::content_edit::fixture::{Node, disk_store, operations, standard_types};
use crate::writer::content_edit::operation_tests::Scratch;
use crate::writer::content_edit::{EditOptions, apply_edit};

// ---------------------------------------------------------------------------
// Fixtures.

/// Nodes under `/content/q` with a `status`: `n0`–`n37` and `n1/x`, `n1/y`.
const WITH_STATUS: i32 = 40;

/// A node-type registry the planner does not consult.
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

/// A `compatVersion` `version` definition with one rule for `node_type`
/// holding `properties`.
fn definition(version: &str, node_type: &str, properties: Node) -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .prop("compatVersion", ContentType::Long, version)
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

/// QI §8.2's `qtest` definition.
fn qtest() -> Node {
    qtest_version("2")
}

/// QI §8.2's `qtest` rule: `status {propertyIndex, ordered}`,
/// `count {propertyIndex, ordered, type=Long}`,
/// `title {analyzed, nodeScopeIndex}`, `marker {propertyIndex,
/// nullCheckEnabled}`, in a definition of `compatVersion` `version`.
fn qtest_version(version: &str) -> Node {
    definition(
        version,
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
            )
            .child(
                "marker",
                property("marker").boolean("nullCheckEnabled", true),
            ),
    )
}

/// A rule for `nt:folder` indexing `jcr:primaryType`, so that every folder
/// is indexed (QI §8.2 #5).
fn folders() -> Node {
    definition(
        "2",
        "nt:folder",
        Node::typed("nt:unstructured").child("primaryType", property("jcr:primaryType")),
    )
}

/// The committed store: `qtest`, `tagged` (`tags=[x]`), `policy`
/// (`selectionPolicy=tag`, `tags=[x]`) and `folders`, then the content.
fn committed() -> Scratch {
    let scratch = Scratch::new("lucene-planner");
    let index = Node::typed("nt:unstructured")
        .child("qtest", qtest())
        .child(
            "tagged",
            qtest().multiple("tags", ContentType::String, &["x"]),
        )
        .child(
            "policy",
            qtest()
                .string("selectionPolicy", "tag")
                .multiple("tags", ContentType::String, &["x"]),
        )
        .child("folders", folders());
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            ("oak:index", index),
            ("content", Node::typed("nt:unstructured")),
        ],
    );
    let mut lines = vec![
        r#"{"op":"add-node","path":"/content/q","primaryType":"nt:unstructured"}"#.to_owned(),
        r#"{"op":"add-node","path":"/content/folders","primaryType":"nt:unstructured"}"#.to_owned(),
    ];
    for i in 0..50 {
        let mut properties = format!(
            r#""count":{{"type":"Long","value":{i}}},"title":{{"type":"String","value":"t{i}"}}"#
        );
        if i < 38 {
            let status = if i % 2 == 0 { "a" } else { "b" };
            properties += r#","status":{"type":"String","value":""#;
            properties += status;
            properties += r#""}"#;
        }
        if i % 10 == 0 {
            properties.push_str(r#","marker":{"type":"String","value":"m"}"#);
        }
        lines.push(format!(
            r#"{{"op":"add-node","path":"/content/q/n{i}","primaryType":"nt:unstructured","properties":{{{properties}}}}}"#
        ));
    }
    for name in ["x", "y"] {
        lines.push(format!(
            r#"{{"op":"add-node","path":"/content/q/n1/{name}","primaryType":"nt:unstructured","properties":{{"status":{{"type":"String","value":"a"}}}}}}"#
        ));
    }
    for i in 0..3 {
        lines.push(format!(
            r#"{{"op":"add-node","path":"/content/folders/f{i}","primaryType":"nt:folder"}}"#
        ));
    }
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    apply_edit(&scratch.0, operations(&borrowed), EditOptions::default()).expect("committed");
    scratch
}

/// A store nothing is committed to: definitions without `:data`, hybrid
/// ones before and after their lane ran, a compatVersion 1 one, and the
/// shapes discovery skips.
fn uncommitted() -> Scratch {
    let scratch = Scratch::new("lucene-planner-uncommitted");
    let hybrid = |lanes: &[&str]| qtest().multiple("async", ContentType::String, lanes);
    let index = Node::typed("nt:unstructured")
        .child("pending", qtest())
        .child("later", qtest().string("async", "async"))
        .child("hybrid", hybrid(&["fast", "nrt"]))
        .child("ran", hybrid(&["async", "nrt"]))
        .child(
            "old",
            qtest_version("1").multiple("async", ContentType::String, &["fast", "nrt"]),
        )
        .child(
            "property",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["status"]),
        )
        .child(
            "listed",
            Node::typed("oak:QueryIndexDefinition").multiple(
                "type",
                ContentType::String,
                &["lucene"],
            ),
        );
    let content = Node::typed("nt:unstructured")
        .child(
            "oak:index",
            Node::typed("nt:unstructured").child("nested", hybrid(&["fast", "nrt"])),
        )
        .child(
            "q",
            Node::typed("nt:unstructured").child(
                "deep",
                Node::typed("nt:unstructured").child(
                    "oak:index",
                    Node::typed("nt:unstructured").child("below", hybrid(&["fast", "nrt"])),
                ),
            ),
        )
        .child(
            "other",
            Node::typed("nt:unstructured").child(
                "oak:index",
                Node::typed("nt:unstructured").child("aside", hybrid(&["fast", "nrt"])),
            ),
        );
    disk_store(
        &scratch.0,
        &standard_types(),
        vec![
            ("oak:index", index),
            ("content", content),
            (
                ":async",
                Node::default().string("async", "2024-05-06T07:08:09.010Z"),
            ),
        ],
    );
    scratch
}

/// The plans of `filter` over the store at `scratch`, with `settings`.
fn plans_with(
    scratch: &Scratch,
    filter: &Filter,
    sort: &[OrderEntry],
    settings: &Settings,
) -> Vec<IndexPlan> {
    let repository = Repository::open(&scratch.0).expect("the store");
    let cx = QueryContext {
        provider: &repository,
        root: repository.content_root().expect("a root"),
        settings,
        node_types: &NoTypes,
        data_store: None,
    };
    plans(filter, sort, &cx).expect("plans")
}

/// [`plans_with`] the image's settings and no sort.
fn plans_of(scratch: &Scratch, filter: &Filter) -> Vec<IndexPlan> {
    plans_with(scratch, filter, &[], &Settings::IMAGE)
}

/// Each plan's name and estimate, by name.
fn estimates(plans: &[IndexPlan]) -> Vec<(String, i64)> {
    let mut estimates: Vec<(String, i64)> = plans
        .iter()
        .map(|plan| (plan.plan_name.clone(), plan.estimated_entry_count))
        .collect();
    estimates.sort();
    estimates
}

/// The plan named `name`.
fn named<'p>(plans: &'p [IndexPlan], name: &str) -> &'p IndexPlan {
    plans
        .iter()
        .find(|plan| plan.plan_name == name)
        .unwrap_or_else(|| panic!("no plan from {name}"))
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
        node_type_name: node_type.to_owned(),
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
    PropertyValue::single(PropertyType::String, Value::String(value.to_owned()))
}

/// `restrictProperty(name, operator, value)`.
fn restrict(filter: &mut Filter, name: &str, operator: Operator, value: Option<&str>) {
    filter
        .restrict_property(name, operator, value.map(string), None, NO_STORE)
        .expect("restricted");
}

/// `where [status] = 'a'`.
fn status_a() -> Filter {
    let mut filter = unstructured();
    restrict(&mut filter, "status", Operator::Equal, Some("a"));
    filter
}

/// Ceil of `WITH_STATUS / 5`, `5` being the default property weight.
const STATUS_ESTIMATE: i64 = 8;

// ---------------------------------------------------------------------------
// QI §8.2 #1: discovery and the plan text.

#[test]
fn an_equality_plans_with_the_head_of_its_description() {
    let scratch = committed();
    let plans = plans_of(&scratch, &status_a());
    // `policy` requires a tag; `folders` has no rule for the selector.
    assert_eq!(
        estimates(&plans),
        vec![
            ("/oak:index/qtest".to_owned(), STATUS_ESTIMATE),
            ("/oak:index/tagged".to_owned(), STATUS_ESTIMATE),
        ]
    );
    let plan = named(&plans, "/oak:index/qtest");
    let result = plan_result(plan).expect("a plan result");
    assert_eq!(
        description_head(plan, result),
        "lucene:qtest\n    indexDefinition: /oak:index/qtest\n    estimatedEntries: 8\n"
    );
    assert_eq!(plan.path_prefix, "");
    assert!(plan.is_fulltext_index && plan.is_delayed && plan.supports_path_restriction);
    assert!(!plan.includes_node_data && !plan.is_deprecated);
    assert!((plan.cost_per_execution - 1.0).abs() < f64::EPSILON);
    assert!((plan.cost_per_entry - 1.0).abs() < f64::EPSILON);
    assert!(plan.sort_order.is_none());
    assert!(result.non_full_text_constraints && !result.relativize);
    assert!(result.prop_defns.contains_key("status"));
    // No synchronous property: no property-index result.
    assert!(result.property_index_result.is_none());
}

#[test]
fn the_estimate_is_the_status_fields_doc_count_over_its_weight() {
    let scratch = committed();
    let repository = Repository::open(&scratch.0).expect("the store");
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &repository,
        root: repository.content_root().expect("a root"),
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let node = index_node(&cx, "/oak:index/qtest")
        .expect("opened")
        .expect("an index node");
    assert_eq!(node.statistics.doc_count_for("status"), WITH_STATUS);
    assert_eq!(node.statistics.doc_count_for("marker"), 5);
    // A property field no document has, and a hidden one.
    assert_eq!(node.statistics.doc_count_for("absent"), 0);
    assert_eq!(node.statistics.doc_count_for(":fulltext"), -1);
    assert!(node.statistics.num_docs() >= 52);
}

#[test]
fn discovery_walks_every_oak_index_along_the_filter_path() {
    let scratch = uncommitted();
    let repository = Repository::open(&scratch.0).expect("the store");
    let root = repository.content_root().expect("a root");
    let sorted = |path: &str| {
        let mut paths: Vec<String> = index_node_paths(&root, path)
            .expect("paths")
            .iter()
            .map(str::to_owned)
            .collect();
        paths.sort();
        paths
    };
    let top = [
        "/oak:index/hybrid",
        "/oak:index/later",
        "/oak:index/old",
        "/oak:index/pending",
        "/oak:index/ran",
    ];
    assert_eq!(sorted("/"), top);
    let mut deep: Vec<&str> = top.to_vec();
    deep.extend([
        "/content/oak:index/nested",
        "/content/q/deep/oak:index/below",
    ]);
    deep.sort_unstable();
    assert_eq!(sorted("/content/q/deep"), deep);
    // A missing element ends the walk.
    let mut nested: Vec<&str> = top.to_vec();
    nested.push("/content/oak:index/nested");
    nested.sort_unstable();
    assert_eq!(sorted("/content/missing/deep"), nested);
}

#[test]
fn a_nested_definition_plans_under_its_own_prefix() {
    let scratch = uncommitted();
    let mut filter = status_a();
    filter.restrict_path(Some("/content/q/deep"), PathRestriction::AllChildren);
    let plans = plans_of(&scratch, &filter);
    assert_eq!(
        estimates(&plans),
        vec![
            ("/content/oak:index/nested".to_owned(), 0),
            ("/content/q/deep/oak:index/below".to_owned(), 0),
            ("/oak:index/hybrid".to_owned(), 0),
        ]
    );
    assert_eq!(
        named(&plans, "/content/oak:index/nested").path_prefix,
        "/content"
    );
    assert_eq!(
        named(&plans, "/content/q/deep/oak:index/below").path_prefix,
        "/content/q/deep"
    );
}

// ---------------------------------------------------------------------------
// QI §8.2 #2: the estimate under a path restriction.

#[test]
fn path_restrictions_scale_the_estimate() {
    let scratch = committed();
    for (restriction, path, expected) in [
        // `(int) (8 * 0.9)`.
        (PathRestriction::AllChildren, "/content/q", 7),
        // `8 / 2`.
        (PathRestriction::DirectChildren, "/content/q", 4),
        (PathRestriction::Exact, "/content/q/n2", 1),
        (PathRestriction::Parent, "/content/q/n2", 1),
        // Descendants of the root: no restriction to evaluate, still scaled.
        (PathRestriction::AllChildren, "/", 7),
    ] {
        let mut filter = status_a();
        filter.restrict_path(Some(path), restriction);
        let plans = plans_of(&scratch, &filter);
        assert_eq!(
            named(&plans, "/oak:index/qtest").estimated_entry_count,
            expected,
            "{restriction:?} {path}"
        );
    }
}

#[test]
#[expect(
    clippy::cast_possible_truncation,
    reason = "Java's (int) of the scaled double, which is in range"
)]
fn a_path_restriction_alone_scales_num_docs() {
    let scratch = committed();
    let mut filter = unstructured();
    filter.restrict_path(Some("/content/q"), PathRestriction::AllChildren);
    let plans = plans_of(&scratch, &filter);
    // `title` is node-scope indexed, so every node of the type is indexed
    // and the path is evaluated.
    let qtest = named(&plans, "/oak:index/qtest");
    let repository = Repository::open(&scratch.0).expect("the store");
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &repository,
        root: repository.content_root().expect("a root"),
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let num_docs = index_node(&cx, "/oak:index/qtest")
        .expect("opened")
        .expect("a node")
        .statistics
        .num_docs();
    assert_eq!(
        qtest.estimated_entry_count,
        i64::from((f64::from(num_docs) * 0.9) as i32)
    );
}

#[test]
fn a_strict_path_restriction_refuses_a_definition_not_covering_the_path() {
    let scratch = committed();
    let mut settings = Settings::IMAGE;
    settings.strict_path_restriction = StrictPathRestriction::Enable;
    // Every definition includes every path.
    let plans = plans_with(&scratch, &status_a(), &[], &settings);
    assert_eq!(plans.len(), 2);
}

// ---------------------------------------------------------------------------
// QI §8.2 #3: no `:data` yet.

#[test]
fn a_definition_without_data_plans_only_while_its_hybrid_lane_has_not_run() {
    let scratch = uncommitted();
    let plans = plans_of(&scratch, &status_a());
    // `pending` (synchronous) and `later` (asynchronous) have no reader;
    // `ran`'s lane has run; `old` is compatVersion 1. `hybrid` opens with
    // an empty near-real-time reader.
    assert_eq!(estimates(&plans), vec![("/oak:index/hybrid".to_owned(), 0)]);
    let plan = named(&plans, "/oak:index/hybrid");
    assert_eq!(
        description_head(plan, plan_result(plan).expect("a result")),
        "lucene:hybrid\n    indexDefinition: /oak:index/hybrid\n    estimatedEntries: 0\n"
    );
}

// ---------------------------------------------------------------------------
// QI §8.2 #4: the version gate.

#[test]
fn a_compat_version_1_definition_never_plans_here() {
    let scratch = uncommitted();
    let repository = Repository::open(&scratch.0).expect("the store");
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: &repository,
        root: repository.content_root().expect("a root"),
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    assert!(
        index_node(&cx, "/oak:index/old")
            .expect("no failure")
            .is_none()
    );
    assert!(
        index_node(&cx, "/oak:index/hybrid")
            .expect("no failure")
            .is_some()
    );
    // The same with a full-text constraint, which only a V2 node serves.
    let mut filter = unstructured();
    filter.full_text_constraint = Some(crate::query::model::ast::FullTextExpression::Term {
        property: None,
        text: "t1".to_owned(),
        not: false,
        escaped: false,
        boost: None,
    });
    let plans = plans_of(&scratch, &filter);
    assert_eq!(estimates(&plans), vec![("/oak:index/hybrid".to_owned(), 0)]);
    // A node-scoped term over a node-scope-indexed rule: the parent path
    // is the node itself, which enables the non-full-text constraints too.
    let result = plan_result(&plans[0]).expect("a result");
    assert!(result.non_full_text_constraints);
    assert_eq!(result.parent_path_segment.as_deref(), Some("/"));
}

// ---------------------------------------------------------------------------
// QI §8.2 #5: node-type evaluation.

#[test]
fn a_rule_indexing_the_primary_type_evaluates_the_node_type() {
    let scratch = committed();
    let plans = plans_of(&scratch, &filter("nt:folder", &["nt:folder", "nt:base"]));
    // Only `folders` has a rule for the type; no restriction leaves the
    // estimate at `numDocs`: the three folders.
    assert_eq!(
        estimates(&plans),
        vec![("/oak:index/folders".to_owned(), 3)]
    );
    let result = plan_result(&plans[0]).expect("a result");
    assert!(result.node_type_restrictions);
    assert!(!result.sync_node_type_restrictions);
    // `qtest`'s rule indexes every `nt:unstructured` node too (`title` is
    // node-scope indexed), so the selector alone plans there.
    let plans = plans_of(&scratch, &unstructured());
    assert!(
        plan_result(named(&plans, "/oak:index/qtest"))
            .expect("a result")
            .node_type_restrictions
    );
    // A selector matching every type evaluates no type, and no definition
    // here has an `nt:base` rule.
    assert!(plans_of(&scratch, &filter("nt:base", &["nt:base"])).is_empty());
}

// ---------------------------------------------------------------------------
// QI §8.2 #18: `option(index name / tag)` and `selectionPolicy=tag`.

#[test]
fn index_options_and_the_tag_policy_select_definitions() {
    let scratch = committed();
    let with = |name: &str, value: &str| {
        let mut filter = status_a();
        restrict(&mut filter, name, Operator::Equal, Some(value));
        estimates(&plans_of(&scratch, &filter))
            .into_iter()
            .map(|(name, _)| name)
            .collect::<Vec<_>>()
    };
    assert_eq!(with(":indexName", "qtest"), ["/oak:index/qtest"]);
    // A name chosen by option is used even under the tag policy.
    assert_eq!(with(":indexName", "policy"), ["/oak:index/policy"]);
    assert!(with(":indexName", "missing").is_empty());
    assert_eq!(
        with(":indexTag", "x"),
        ["/oak:index/policy", "/oak:index/tagged"]
    );
    assert!(with(":indexTag", "y").is_empty());
}

// ---------------------------------------------------------------------------
// Sort support and restrictions the rule does not plan.

#[test]
fn an_ordered_property_serves_the_sort_and_divides_the_cost() {
    let scratch = committed();
    let sort = [
        OrderEntry {
            property_name: "count".to_owned(),
            property_type: None,
            descending: false,
        },
        OrderEntry {
            property_name: "jcr:score".to_owned(),
            property_type: None,
            descending: false,
        },
        OrderEntry {
            property_name: "title".to_owned(),
            property_type: None,
            descending: false,
        },
    ];
    let plans = plans_with(&scratch, &unstructured(), &sort, &Settings::IMAGE);
    let plan = named(&plans, "/oak:index/qtest");
    let order = plan.sort_order.as_ref().expect("a sort");
    assert_eq!(order.len(), 2);
    assert_eq!(order[0], sort[0]);
    // `jcr:score` is served descending, whatever was asked.
    assert_eq!(order[1].property_name, "jcr:score");
    assert!(order[1].descending);
    assert!((plan.cost_per_entry - 1.0 / 3.0).abs() < f64::EPSILON);
    assert_eq!(
        plan_result(plan).expect("a result").sorted_properties.len(),
        1
    );
    // `jcr:score` alone: served, but no reason to plan on its own (the
    // plan here comes from the node-type evaluation).
    let plans = plans_with(&scratch, &unstructured(), &sort[1..2], &Settings::IMAGE);
    let plan = named(&plans, "/oak:index/qtest");
    assert_eq!(plan.sort_order.as_ref().map(Vec::len), Some(1));
    assert!((plan.cost_per_entry - 0.5).abs() < f64::EPSILON);
}

#[test]
fn null_restrictions_plan_only_where_null_checks_are_enabled() {
    let scratch = committed();
    let mut filter = unstructured();
    restrict(&mut filter, "status", Operator::Equal, None);
    let plans = plans_of(&scratch, &filter);
    let qtest = named(&plans, "/oak:index/qtest");
    assert!(
        plan_result(qtest)
            .expect("a result")
            .prop_defns
            .get("status")
            .is_none()
    );
    let mut filter = unstructured();
    restrict(&mut filter, "marker", Operator::Equal, None);
    let plans = plans_of(&scratch, &filter);
    let qtest = named(&plans, "/oak:index/qtest");
    assert!(
        plan_result(qtest)
            .expect("a result")
            .prop_defns
            .get("marker")
            .is_some()
    );
    // `improvedIsNullCost` is off: the field's own count, 5, over the
    // weight 5 capped at 3 for a non-equality: ceil(5 / 3).
    assert_eq!(qtest.estimated_entry_count, 2);
}

// ---------------------------------------------------------------------------
// The cost arithmetic (QI §3.4) over hand-made statistics.

fn planned(key: &str) -> PlannedProperty<'_> {
    PlannedProperty {
        key,
        relative: false,
        weight: 5,
    }
}

fn maximum(filter: &Filter, statistics: &IndexStatistics, evaluate_paths: bool) -> i32 {
    cost::max_possible_num_docs([planned("a")], filter, statistics, evaluate_paths, false)
}

#[test]
fn equality_divides_by_the_weight_and_ranges_by_at_most_three() {
    let statistics = IndexStatistics::with_counts(100, &[("a", 41)]);
    let mut equal = unstructured();
    restrict(&mut equal, "a", Operator::Equal, Some("x"));
    assert_eq!(maximum(&equal, &statistics, false), 9);
    let mut range = unstructured();
    restrict(&mut range, "a", Operator::GreaterThan, Some("x"));
    assert_eq!(maximum(&range, &statistics, false), 14);
    let mut not_null = unstructured();
    restrict(&mut not_null, "a", Operator::NotEqual, None);
    assert_eq!(maximum(&not_null, &statistics, false), 41);
    // A scaled count above `numDocs` is ignored.
    let small = IndexStatistics::with_counts(5, &[("a", 41)]);
    assert_eq!(maximum(&equal, &small, false), 5);
}

#[test]
fn path_restrictions_scale_in_java_int_arithmetic() {
    let statistics = IndexStatistics::with_counts(100, &[("a", 49)]);
    let mut filter = unstructured();
    restrict(&mut filter, "a", Operator::Equal, Some("x"));
    // ceil(49 / 5) = 10.
    for (restriction, expected) in [
        (PathRestriction::NoRestriction, 10),
        (PathRestriction::AllChildren, 9),
        (PathRestriction::DirectChildren, 5),
        (PathRestriction::Exact, 1),
        (PathRestriction::Parent, 1),
    ] {
        filter.path_restriction = restriction;
        assert_eq!(
            maximum(&filter, &statistics, true),
            expected,
            "{restriction:?}"
        );
        assert_eq!(maximum(&filter, &statistics, false), 10, "{restriction:?}");
    }
}

#[test]
fn hidden_fields_are_skipped_and_relative_keys_use_their_name() {
    let statistics = IndexStatistics::with_counts(100, &[("b", 20)]);
    let filter = unstructured();
    let hidden = PlannedProperty {
        key: ":x",
        relative: false,
        weight: 1,
    };
    assert_eq!(
        cost::max_possible_num_docs([hidden], &filter, &statistics, false, false),
        100
    );
    let relative = PlannedProperty {
        key: "jcr:content/b",
        relative: true,
        weight: 1,
    };
    assert_eq!(
        cost::max_possible_num_docs([relative], &filter, &statistics, false, false),
        20
    );
    assert_eq!(statistics.doc_count_for("unlisted"), 0);
    assert_eq!(statistics.doc_count_for(":nullProps"), -1);
    assert_eq!(statistics.doc_count_for("tags_facet"), -1);
}

#[test]
fn the_cost_per_entry_divides_by_one_more_than_the_sort() {
    assert!((cost::cost_per_entry(1.0, 0) - 1.0).abs() < f64::EPSILON);
    assert!((cost::cost_per_entry(3.0, 2) - 1.0).abs() < f64::EPSILON);
    assert_eq!(
        cost::default_entry_count(Some(7), &IndexStatistics::with_counts(3, &[])),
        7
    );
    assert_eq!(
        cost::default_entry_count(None, &IndexStatistics::with_counts(3, &[])),
        3
    );
}

#[test]
fn a_value_pattern_past_froes_bounds_is_refused_not_dropped() {
    use super::Planning;
    use super::restrictions::beyond_bounds;
    use crate::index::IndexError;
    use crate::regex::{Limit, RegexError};
    let failed = |reason: String| IndexError::ValuePatternFailed {
        definition_path: "/oak:index/qtest".to_owned(),
        pattern: "(a|b)*".to_owned(),
        reason,
    };
    let refused = beyond_bounds(failed(RegexError::TooComplex(Limit::Depth).to_string()));
    assert!(
        matches!(&refused, Planning::Refused(error) if error.refusal == Some("R-query-stack-depth"))
    );
    // Java's own exception: logged, no plan.
    let logged = beyond_bounds(failed("java.util.regex.PatternSyntaxException".to_owned()));
    assert!(matches!(logged, Planning::Failed));
}
