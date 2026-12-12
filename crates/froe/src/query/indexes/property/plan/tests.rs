//! The property index's planning, plan text and rows over stores shaped as
//! Oak's editor writes them: QI §8.1 #5–#15 and #19, QE §14 #8–#16.

#![expect(
    clippy::float_cmp,
    reason = "the costs are Java doubles, compared exactly"
)]

use crate::content::NodeState;
use crate::content::property::PropertyType as StoredType;
use crate::java_hash::GenericJavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::property::test_support::{
    at, depth_first, filter, hash_set_order, mirror_key, with_root,
};
use crate::query::model::ast::{FullTextExpression, Operator};
use crate::query::model::filter::{Filter, PathRestriction};
use crate::query::model::index_api::{NodeTypeInfo, QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::writer::content_edit::fixture::Node;

use super::{PropertyIndex, ancestor_path, depth_of, text};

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

/// What the index answers for a filter: the cost, the plan text and the
/// rows (or the error of the first step that fails).
#[derive(Debug)]
struct Answer {
    cost: f64,
    plan: String,
    rows: Result<Vec<String>, QueryError>,
}

fn answer(root: &NodeState<'_>, filter: &Filter) -> Result<Answer, QueryError> {
    let settings = Settings::IMAGE;
    let cx = QueryContext {
        provider: root.provider(),
        root: *root,
        settings: &settings,
        node_types: &NoTypes,
        data_store: None,
    };
    let index = PropertyIndex::new(NO_STORE);
    let plans = index.plans(filter, &[], &cx)?;
    let [plan] = plans.as_slice() else {
        panic!("one plan");
    };
    let cost = plan.simple_cost.expect("a simple cost");
    let description = index.plan_description(plan, &cx)?;
    let rows = index.query(plan, &cx).and_then(|mut cursor| {
        let mut rows = Vec::new();
        while let Some(row) = cursor.next_row()? {
            rows.push(row.path);
        }
        Ok(rows)
    });
    Ok(Answer {
        cost,
        plan: description.into_lossy(),
        rows,
    })
}

fn string(value: &str) -> PropertyValue {
    PropertyValue::single(PropertyType::String, Value::String(value.into()))
}

/// A `[nt:base]` filter with `restrictions` added in order.
fn restricted(restrictions: &[(&str, Operator, Option<&str>)]) -> Filter {
    let mut filter = filter(PathRestriction::NoRestriction, "/");
    for (name, operator, value) in restrictions {
        filter
            .restrict_property(name, *operator, value.map(string), None, NO_STORE)
            .expect("restricted");
    }
    filter
}

fn equal(name: &str, value: &str) -> Filter {
    restricted(&[(name, Operator::Equal, Some(value))])
}

/// A property definition over `names` whose `:index` holds `keys`.
fn definition(names: &[&str], keys: Vec<(&str, Node)>) -> Node {
    typed_definition("property", names, keys)
}

/// A definition of type `kind` over `names` whose `:index` holds `keys`.
fn typed_definition(kind: &str, names: &[&str], keys: Vec<(&str, Node)>) -> Node {
    let mut index = Node::default();
    for (key, node) in keys {
        index = index.child(key, node);
    }
    Node::typed("oak:QueryIndexDefinition")
        .string("type", kind)
        .names("propertyNames", names)
        .child(":index", index)
}

/// A repository whose `/oak:index` holds `definitions`.
fn repository(definitions: Vec<(&str, Node)>) -> Node {
    let mut index = Node::typed("nt:unstructured");
    for (name, definition) in definitions {
        index = index.child(name, definition);
    }
    Node::default().child("oak:index", index)
}

const X: [&str; 3] = ["content/a", "content/a/b", "content/c"];
const Y: [&str; 2] = ["content/y", "content/a"];

fn foo_index() -> Node {
    foo_index_of("property")
}

fn foo_index_of(kind: &str) -> Node {
    typed_definition(
        kind,
        &["foo"],
        vec![("x", mirror_key(&X)), ("y", mirror_key(&Y))],
    )
}

/// Oak's walk of the keys of `/oak:index/<index>` in `keys`' order, each
/// path once, computed independently of the strategy.
fn walk(root: &NodeState<'_>, index: &str, keys: &[&str]) -> Vec<String> {
    let mut paths = Vec::new();
    for key in keys {
        let node = at(root, &format!("oak:index/{index}/:index/{key}"));
        let mut found = Vec::new();
        depth_first(&node, "", &mut found);
        for path in found {
            if !paths.contains(&path) {
                paths.push(path);
            }
        }
    }
    paths
}

fn plan_text(name: &str, values: &str, cost: &str) -> String {
    format!(
        "property {name}\n    indexDefinition: /oak:index/{name}\n    values: {values}\n    \
         estimatedCost: {cost}\n"
    )
}

const EVERY_VALUE: &str = "all values in the index (warning: may be slow)";

/// QE §14 #8, #9 and #12 (QI §8.1 #1–#3): `=`, `IN` in reverse `HashSet`
/// key order with the plan in forward order, and `IS NOT NULL`, with the
/// visitor's counts.
#[test]
fn equality_in_and_not_null_plan_and_walk_as_oak() {
    with_root(&repository(vec![("foo", foo_index())]), |root| {
        let x = answer(root, &equal("foo", "x")).expect("planned");
        assert_eq!((x.cost, x.plan), (5.0, plan_text("foo", "'x'", "5.0")));
        assert_eq!(x.rows.expect("rows"), walk(root, "foo", &["x"]));

        let mut filter = filter(PathRestriction::NoRestriction, "/");
        filter
            .restrict_property_as_list("foo", vec![string("y"), string("x")], NO_STORE)
            .expect("restricted");
        assert_eq!(hash_set_order(&["y", "x"]), ["x", "y"]);
        let list = answer(root, &filter).expect("planned");
        assert_eq!(list.cost, 7.0);
        assert_eq!(list.plan, plan_text("foo", "'x', 'y'", "7.0"));
        // The keys are walked in reverse set order, each path once.
        assert_eq!(list.rows.expect("rows"), walk(root, "foo", &["y", "x"]));

        let all = answer(root, &restricted(&[("foo", Operator::NotEqual, None)])).expect("planned");
        assert_eq!(
            (all.cost, all.plan),
            (7.0, plan_text("foo", EVERY_VALUE, "7.0"))
        );
        assert_eq!(all.rows.expect("rows").len(), 4);
    });
}

/// `PropertyIndex.getPlan`'s cache: kept while the filter's text is the
/// one it was planned for, planned again for another filter.
#[test]
fn a_plan_is_made_again_for_another_filter() {
    with_root(&repository(vec![("foo", foo_index())]), |root| {
        let settings = Settings::IMAGE;
        let cx = QueryContext {
            provider: root.provider(),
            root: *root,
            settings: &settings,
            node_types: &NoTypes,
            data_store: None,
        };
        let index = PropertyIndex::new(NO_STORE);
        let mut plans = index.plans(&equal("foo", "x"), &[], &cx).expect("planned");
        let plan = &mut plans[0];
        assert_eq!(plan.plan_name, "foo");
        let description = index.plan_description(plan, &cx).expect("described");
        assert_eq!(description, plan_text("foo", "'x'", "5.0"));
        plan.filter = equal("foo", "y");
        let description = index.plan_description(plan, &cx).expect("described");
        assert_eq!(description, plan_text("foo", "'y'", "4.0"));
        assert_eq!(index.cost_info(plan), "5.0");
    });
}

/// QI §8.1 #5, QE §14 #13: `IS NULL` is never served; `LIKE` and ranges
/// read every value.
#[test]
fn is_null_is_not_served_and_ranges_and_like_read_every_value() {
    with_root(&repository(vec![("foo", foo_index())]), |root| {
        let null = answer(root, &restricted(&[("foo", Operator::Equal, None)])).expect("planned");
        assert_eq!(null.cost, f64::INFINITY);
        assert_eq!(null.plan, text::NOT_APPLICABLE);
        let error = null.rows.expect_err("no plan");
        assert_eq!(error.java_class, "java.lang.IllegalStateException");
        assert!(error.message.lossy().starts_with(
            "Property index is used even when no index is available for filter Filter(query="
        ));
        for operator in [Operator::Like, Operator::GreaterThan] {
            let value = if operator == Operator::Like {
                "x%"
            } else {
                "a"
            };
            let range =
                answer(root, &restricted(&[("foo", operator, Some(value))])).expect("planned");
            assert_eq!(range.plan, plan_text("foo", EVERY_VALUE, "7.0"));
        }
    });
}

/// QI §8.1 #12: `entryCount` and `keyCount` decide the cost.
#[test]
fn entry_and_key_counts_decide_the_cost() {
    let counted = definition(&["foo"], vec![("x", mirror_key(&X))])
        .prop("entryCount", StoredType::Long, "1000000")
        .prop("keyCount", StoredType::Long, "100");
    with_root(&repository(vec![("foo", counted)]), |root| {
        let x = answer(root, &equal("foo", "x")).expect("planned");
        assert_eq!(x.plan, plan_text("foo", "'x'", "10003.0"));
        let all = answer(root, &restricted(&[("foo", Operator::NotEqual, None)])).expect("planned");
        assert_eq!(all.plan, plan_text("foo", EVERY_VALUE, "1000002.0"));
    });
}

/// QI §8.1 #11: a key past `MAX_COST` hits extrapolates by depth, and
/// every key past it is counted ten times.
#[test]
fn past_max_cost_the_visitor_extrapolates() {
    let paths: Vec<String> = (0..150).map(|i| format!("n{i:03}")).collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let index = definition(&["foo"], vec![("x", mirror_key(&paths))]);
    with_root(&repository(vec![("foo", index)]), |root| {
        // 100 hits at depth 1: (long) (100 * 1.1) = 110.
        assert_eq!(
            answer(root, &equal("foo", "x")).expect("planned").cost,
            112.0
        );
        // 100 hits at depth 2 below `:index`: 121, then ten times it.
        let all = answer(root, &restricted(&[("foo", Operator::NotEqual, None)])).expect("planned");
        assert_eq!(all.cost, 1212.0);
    });
}

/// QE §14 #14 and #15 (QI §8.1 #9): a unique lookup costs 2.0; a list is
/// walked in forward set order.
#[test]
fn unique_definitions_cost_two_and_walk_forward() {
    let entry = |path: &str| Node::default().multiple("entry", StoredType::String, &[path]);
    let unique = definition(
        &["uid"],
        vec![
            ("a", entry("/content/a")),
            ("b", entry("/content/b")),
            ("c", entry("/content/c")),
        ],
    )
    .boolean("unique", true);
    with_root(&repository(vec![("uid", unique)]), |root| {
        let one = answer(root, &equal("uid", "b")).expect("planned");
        assert_eq!((one.cost, one.plan), (2.0, plan_text("uid", "'b'", "2.0")));
        assert_eq!(one.rows.expect("rows"), ["/content/b"]);
        let mut filter = filter(PathRestriction::NoRestriction, "/");
        let list = ["c", "a", "b"].map(string).to_vec();
        filter
            .restrict_property_as_list("uid", list, NO_STORE)
            .expect("restricted");
        let three = answer(root, &filter).expect("planned");
        assert_eq!(three.plan, plan_text("uid", "'a', 'b', 'c'", "5.0"));
        assert_eq!(
            three.rows.expect("rows"),
            ["/content/a", "/content/b", "/content/c"]
        );
    });
}

/// QI §8.1 #13–#15, QE §14 #40: ties keep the first definition in raw
/// child order; `OPTION(INDEX NAME …)`, tags, the `tag` policy,
/// `useIfExists` and `type` select among definitions.
#[test]
fn definitions_are_selected_as_oak_selects_them() {
    let store = repository(vec![
        ("a", foo_index()),
        (
            "b",
            foo_index().multiple("tags", StoredType::String, &["t"]),
        ),
        ("c", foo_index().string("selectionPolicy", "tag")),
        ("d", foo_index().string("useIfExists", "/content/missing")),
        ("e", foo_index_of("disabled")),
    ]);
    with_root(&store, |root| {
        let raw: Vec<String> = root
            .child_node("oak:index")
            .expect("readable")
            .expect("present")
            .child_node_entries()
            .expect("readable")
            .into_iter()
            .map(|(name, _)| name)
            .filter(|name| name == "a" || name == "b")
            .collect();
        let chosen = answer(root, &equal("foo", "x")).expect("planned").plan;
        assert_eq!(chosen, plan_text(&raw[0], "'x'", "5.0"));
        for (option, value, expected) in [
            (":indexName", "b", Some("b")),
            (":indexName", "c", Some("c")),
            (":indexName", "d", None),
            (":indexTag", "t", Some("b")),
            (":indexTag", "nope", None),
        ] {
            let filter = restricted(&[
                ("foo", Operator::Equal, Some("x")),
                (option, Operator::Equal, Some(value)),
            ]);
            let plan = answer(root, &filter).expect("planned").plan;
            match expected {
                Some(name) => assert_eq!(plan, plan_text(name, "'x'", "5.0"), "{option} {value}"),
                None => assert_eq!(plan, text::NOT_APPLICABLE, "{option} {value}"),
            }
        }
    });
}

/// QI §8.1 #7: `includedPaths` and `excludedPaths` against the filter's
/// path; QI §8.1 #6, QE §14 #16: a descendant path the counter knows has
/// no nodes scales the cost to nothing.
#[test]
fn path_filters_and_the_descendant_scaling() {
    let included = foo_index().multiple("includedPaths", StoredType::String, &["/content/inc"]);
    let excluded = foo_index().multiple("excludedPaths", StoredType::String, &["/content/inc/ex"]);
    let counter = Node::typed("oak:QueryIndexDefinition")
        .string("type", "counter")
        .child(
            ":index",
            Node::default().prop(":cnt", StoredType::Long, "1000"),
        );
    let store = repository(vec![
        ("inc", included),
        ("exc", excluded),
        ("counter", counter),
    ]);
    with_root(&store, |root| {
        let under = |path: &str| {
            let mut filter = equal("foo", "x");
            filter.restrict_path(Some(path), PathRestriction::AllChildren);
            answer(root, &filter).expect("planned")
        };
        // Without a path, `/` contains `exc`'s exclude and is not inside
        // `inc`'s include.
        let anywhere = answer(root, &equal("foo", "x")).expect("planned");
        assert_eq!(anywhere.plan, text::NOT_APPLICABLE);
        // Both apply under `/content/inc/a`; the walk prunes to the path,
        // and the counter knows of no node there.
        let inside = under("/content/inc/a");
        assert_eq!(inside.cost, 2.0);
        assert_eq!(inside.rows.expect("rows"), Vec::<String>::new());
        // Only `inc` applies at `/content/inc`, which contains the exclude;
        // only `exc` outside `inc`; neither at `/content`.
        assert_eq!(under("/content/inc").plan, plan_text("inc", "'x'", "2.0"));
        assert_eq!(under("/content/other").plan, plan_text("exc", "'x'", "2.0"));
        assert_eq!(under("/content").plan, text::NOT_APPLICABLE);
    });
}

/// QI §8.1 #8: `declaringNodeTypes` against the selector's supertypes, and
/// a relative condition served only without them, through the ancestor
/// cursor.
#[test]
fn declaring_node_types_and_relative_conditions() {
    let keys = vec![(
        "x",
        mirror_key(&[
            "content/a/jcr:content",
            "content/b/jcr:content",
            "content/c",
        ]),
    )];
    let typed =
        definition(&["foo"], keys.clone()).names("declaringNodeTypes", &["nt:unstructured"]);
    with_root(&repository(vec![("typed", typed)]), |root| {
        let mut unstructured = equal("foo", "x");
        unstructured.supertypes.insert("nt:unstructured".to_owned());
        assert_eq!(answer(root, &unstructured).expect("planned").cost, 5.0);
        assert_eq!(
            answer(root, &equal("foo", "x")).expect("planned").cost,
            f64::INFINITY
        );
        let mut relative = equal("jcr:content/foo", "x");
        relative.supertypes.insert("nt:unstructured".to_owned());
        assert_eq!(
            answer(root, &relative).expect("planned").cost,
            f64::INFINITY
        );
    });
    with_root(
        &repository(vec![("foo", definition(&["foo"], keys))]),
        |root| {
            let parents = answer(root, &equal("jcr:content/foo", "x")).expect("planned");
            assert_eq!(parents.plan, plan_text("foo", "'x'", "5.0"));
            let mut expected = Vec::new();
            for path in walk(root, "foo", &["x"]) {
                let parent = ancestor_path(&path, 1).to_owned();
                if !expected.contains(&parent) {
                    expected.push(parent);
                }
            }
            assert_eq!(expected.len(), 3);
            assert_eq!(parents.rows.expect("rows"), expected);
        },
    );
    assert_eq!(depth_of("jcr:content/foo"), 2);
    assert_eq!(depth_of("/"), 0);
    assert_eq!(ancestor_path("/a/b/c", 2), "/a");
    assert_eq!(ancestor_path("/a", 1), "/");
    assert_eq!(ancestor_path("a", 1), "");
}

/// QI §8.1 #10: `valuePattern` and the value prefixes.
#[test]
fn value_patterns_admit_values_and_prefixes() {
    let patterned = foo_index().string("valuePattern", "a.*");
    with_root(&repository(vec![("foo", patterned)]), |root| {
        assert!(answer(root, &equal("foo", "abc")).expect("planned").cost < f64::INFINITY);
        assert_eq!(
            answer(root, &equal("foo", "zzz")).expect("planned").cost,
            f64::INFINITY
        );
        let all = restricted(&[("foo", Operator::NotEqual, None)]);
        assert_eq!(answer(root, &all).expect("planned").cost, f64::INFINITY);
    });
    let prefixed = foo_index().multiple("valueIncludedPrefixes", StoredType::String, &["ab"]);
    with_root(&repository(vec![("foo", prefixed)]), |root| {
        let like = |pattern: &str| restricted(&[("foo", Operator::Like, Some(pattern))]);
        assert!(answer(root, &like("abc%")).expect("planned").cost < f64::INFINITY);
        assert_eq!(
            answer(root, &like("a%")).expect("planned").cost,
            f64::INFINITY
        );
    });
}

/// A `valuePattern` past froe's regex bounds — nested deeper than the
/// parser's bound, or a match whose backtracking outgrows the depth bound
/// — has an outcome that depends on Oak's stack: refused, not planned.
#[test]
fn a_value_pattern_past_froes_bounds_is_refused() {
    let nested = format!("{}a{}", "(".repeat(101), ")".repeat(101));
    let deep = foo_index().string("valuePattern", &nested);
    with_root(&repository(vec![("foo", deep)]), |root| {
        let error = answer(root, &equal("foo", "x")).expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
    });
    let runaway = foo_index().string("valuePattern", "(a|b)*c");
    with_root(&repository(vec![("foo", runaway)]), |root| {
        let error = answer(root, &equal("foo", &"ab".repeat(5000))).expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-stack-depth"), "{error}");
    });
}

/// The planner's exceptions: a pattern that does not compile, a prefix
/// stored as a single non-`STRING` value once a value reaches it, and a
/// relative `includedPaths`.
#[test]
fn definitions_oak_cannot_plan_raise_its_exceptions() {
    let broken = foo_index().string("valuePattern", "(");
    with_root(&repository(vec![("foo", broken)]), |root| {
        let error = answer(root, &equal("foo", "x")).expect_err("no plan");
        assert_eq!(error.java_class, "java.util.regex.PatternSyntaxException");
        assert!(
            error
                .message
                .lossy()
                .starts_with("Unclosed group near index 1")
        );
    });
    let null = foo_index().prop("valueIncludedPrefixes", StoredType::Long, "1");
    with_root(&repository(vec![("foo", null)]), |root| {
        let error = answer(root, &equal("foo", "x")).expect_err("no plan");
        assert_eq!(
            (error.java_class.as_str(), error.message.lossy()),
            (
                "java.lang.NullPointerException",
                "Cannot invoke \"String.length()\" because \"prefix\" is null"
            )
        );
        // A range has no prefix: `matchesPrefix(null)` answers false first.
        let range = restricted(&[("foo", Operator::GreaterThan, Some("a"))]);
        assert_eq!(answer(root, &range).expect("planned").cost, f64::INFINITY);
    });
    let relative = foo_index().string("includedPaths", "content");
    with_root(&repository(vec![("foo", relative)]), |root| {
        let error = answer(root, &equal("foo", "x")).expect_err("no plan");
        assert_eq!(
            error.message,
            "Invalid path in included paths list: content. Paths must be absolute."
        );
    });
}

/// QI §2.2.1 and §8.1 #19: full-text and native conditions, and a filter
/// without property restrictions (`[jcr:path] = …` restricts the path;
/// `lower([foo])` restricts a function name), cost infinity.
#[test]
fn the_cost_gates() {
    with_root(&repository(vec![("foo", foo_index())]), |root| {
        let mut full_text = equal("foo", "x");
        full_text.full_text_constraint = Some(FullTextExpression::Term {
            property: None,
            text: "x".to_owned(),
            not: false,
            escaped: false,
            boost: None,
        });
        let native = restricted(&[
            ("foo", Operator::Equal, Some("x")),
            ("native*lucene", Operator::Equal, Some("x")),
        ]);
        let mut path = filter(PathRestriction::NoRestriction, "/");
        path.restrict_path(Some("/content/a"), PathRestriction::Exact);
        let function = equal("function*lower*@foo", "x");
        for filter in [full_text, native, path, function] {
            assert_eq!(answer(root, &filter).expect("planned").cost, f64::INFINITY);
        }
    });
}

/// A `LIKE` without wildcards becomes an `EQUAL` on its lower bound,
/// which can end in a lone surrogate: Java encodes it as `%3F`.
#[test]
fn a_lone_surrogate_bound_is_encoded_as_java_encodes_it() {
    let index = definition(&["foo"], vec![("a%3F", mirror_key(&["content/s"]))]);
    with_root(&repository(vec![("foo", index)]), |root| {
        let mut filter = filter(PathRestriction::NoRestriction, "/");
        filter
            .restrict_property_units("foo", Operator::Equal, &[0x61, 0xD800], None, NO_STORE)
            .expect("restricted");
        let lone = answer(root, &filter).expect("planned");
        assert_eq!(lone.plan, plan_text("foo", "'a%3F'", "3.0"));
        assert_eq!(lone.rows.expect("rows"), ["/content/s"]);
    });
}

/// `PropertyIndex.wrongIndex` reads `tags` with `getValue(Type.STRINGS)`:
/// an inline `BINARY` tag is its text, an external one throws
/// `readString`'s `IllegalStateException`; a `BINARY` `type` is no
/// `getString("type")`, so the definition is skipped (the image's
/// `binary/tags/*` and `binary/type/property-index`).
#[test]
fn binary_definition_properties_read_as_the_image_reads_them() {
    let external = "010080fa0120dc6af933f12f5f9068b32e17c6974f8bb4040687f099783531a0c7665aa861ec";
    let tagged = || {
        restricted(&[
            ("foo", Operator::Equal, Some("x")),
            (":indexTag", Operator::Equal, Some("x")),
        ])
    };
    let inline = repository(vec![(
        "foo",
        foo_index().prop("tags", StoredType::Binary, "x"),
    )]);
    with_root(&inline, |root| {
        let plan = answer(root, &tagged()).expect("planned").plan;
        assert_eq!(plan, plan_text("foo", "'x'", "5.0"));
    });
    let unreadable = repository(vec![(
        "foo",
        foo_index().external("tags", &[external], false),
    )]);
    with_root(&unreadable, |root| {
        let error = answer(root, &tagged()).expect_err("throws");
        assert_eq!(error.java_class, "java.lang.IllegalStateException");
        assert_eq!(
            error.message,
            "String is too long: 2327288095263717552; possibly trying to read a BLOB using \
             getString; can not convert BLOB to String"
        );
    });
    let binary_type = repository(vec![(
        "foo",
        Node::typed("oak:QueryIndexDefinition")
            .prop("type", StoredType::Binary, "property")
            .names("propertyNames", &["foo"])
            .child(":index", Node::default().child("x", mirror_key(&X))),
    )]);
    with_root(&binary_type, |root| {
        let plan = answer(root, &equal("foo", "x")).expect("planned").plan;
        assert_eq!(plan, text::NOT_APPLICABLE);
    });
}

/// The mirror's `ALL_CHILDREN` scaling reads the counter as
/// `NodeCounter` does, `/` first: a count stored as text that is no
/// `long` throws `Long.parseLong`'s exception, at the root or at the
/// filter's path (the image's `counter/root/*/1` and `counter/content/*/1`
/// cases).
#[test]
fn the_descendant_scaling_throws_what_the_node_counter_throws() {
    let below_content = Node::default()
        .prop(":cnt", StoredType::Long, "5000")
        .child("content", Node::default().string(":cnt", "abc"));
    let at_root = Node::default().string(":cnt", "abc");
    for data in [below_content, at_root] {
        let counter = Node::typed("oak:QueryIndexDefinition")
            .string("type", "counter")
            .child(":index", data);
        let store = repository(vec![("foo", foo_index()), ("counter", counter)])
            .child("content", Node::typed("nt:unstructured"));
        with_root(&store, |root| {
            let mut filter = equal("foo", "x");
            filter.restrict_path(Some("/content"), PathRestriction::AllChildren);
            let error = answer(root, &filter).expect_err("throws");
            assert_eq!(error.java_class, "java.lang.NumberFormatException");
            assert_eq!(error.message, "For input string: \"abc\"");
        });
    }
}
