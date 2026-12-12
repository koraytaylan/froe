//! QE §14 #1–#16 end to end: the traversal, node-type and property plans
//! the driver selects over the F1–F4 fixtures, their `EXPLAIN` texts and
//! the rows in each index's order.
//!
//! The fixture is shared with `qe_results` and `qe_joins`: F1, F2 and F4
//! as content, and `/oak:index` as Oak's editors leave it — the counter's
//! samples, the image's node-type and reference indexes over the fixture
//! nodes, and F3's `qeKind` (mirror) and `qeId` (unique) definitions.
//! Orders Oak takes from the store (a child map, a mirror tree) are read
//! back from the same store, as the spec states them.

use crate::content::NodeState;
use crate::content::property::PropertyType;
use crate::query::indexes::property::test_support::{hash_set_order, mirror_key};
use crate::query::model::settings::Settings;
use crate::writer::content_edit::fixture::{Node, standard_types, store};

use super::{Run, request, run_with};

/// The `jcr:uuid` of F4's referenceable node.
pub(super) const UUID: &str = "6a2f3c1e-8b4d-4f0a-9c7e-5d1b2a3e4f60";

/// The counter's samples: the estimates under the maximum bound are
/// 20100 for `/`, 1100 for `/content/qe/t` and 130 for `/content/qe/p`;
/// `/content/qe` and `/content` are unsampled (the fallback 2000).
const COUNTS: [(&str, i64); 3] = [
    ("/", 20_000),
    ("/content/qe/t", 1000),
    ("/content/qe/p", 30),
];

/// `TraversingIndex`'s line for a `NO_RESTRICTION` filter.
pub(super) const ALL_NODES: &str = "allNodes (warning: slow)";

/// The property plan's `values` line when every value is read.
const EVERY_VALUE: &str = "all values in the index (warning: may be slow)";

/// F2's titles, on `n00`…`n04`.
const TITLES: [&str; 5] = ["b", "B", "a", "é", "z"];

/// `/content/qe/p/nNN`.
pub(super) fn p(index: usize) -> String {
    format!("/content/qe/p/n{index:02}")
}

fn unstructured() -> Node {
    Node::typed("nt:unstructured")
}

/// F1: `/content/qe/t` with `b` (a `sling:Folder`), `a` (with `a1` and
/// `a2`) and `c`, created in that order.
fn f1() -> Node {
    let a = unstructured()
        .child("a1", unstructured())
        .child("a2", unstructured())
        .ordered();
    unstructured()
        .child("b", Node::typed("sling:Folder"))
        .child("a", a)
        .child("c", unstructured())
        .ordered()
}

/// F2's node `index`, with F3's `qeId`.
fn f2_node(index: usize) -> Node {
    let kind = if index.is_multiple_of(2) { "x" } else { "y" };
    let node = unstructured()
        .string("kind", kind)
        .string("qeId", &format!("id-{index:02}"));
    let node = match index {
        5 => node.string("num", "5"),
        7 => node,
        9 => node.multiple("num", PropertyType::Long, &["1", "2"]),
        10 => node.multiple("num", PropertyType::Long, &["1"]),
        _ => node.prop("num", PropertyType::Long, &index.to_string()),
    };
    match TITLES.get(index) {
        Some(title) => node.string("title", title),
        None => node,
    }
}

/// F2: `/content/qe/p/n00`…`n29`.
fn f2() -> Node {
    (0..30)
        .fold(unstructured(), |node, index| {
            node.child(&format!("n{index:02}"), f2_node(index))
        })
        .ordered()
}

/// F4: the referenceable `target`, `r1` and `r2` referencing it and `r3`
/// referencing it weakly.
fn f4() -> Node {
    unstructured()
        .child(
            "target",
            unstructured()
                .mixin("mix:referenceable")
                .string("jcr:uuid", UUID),
        )
        .child(
            "r1",
            unstructured().prop("ref", PropertyType::Reference, UUID),
        )
        .child(
            "r2",
            unstructured().prop("ref", PropertyType::Reference, UUID),
        )
        .child(
            "r3",
            unstructured().prop("weak", PropertyType::WeakReference, UUID),
        )
        .ordered()
}

fn definition(kind: &str) -> Node {
    Node::typed("oak:QueryIndexDefinition").string("type", kind)
}

/// F3's `qeKind`: a mirror `:index` with keys `x` and `y`, carrying
/// `entryCount` when given.
fn kind_index(entry_count: Option<i64>) -> Node {
    let mut index = Node::default();
    for (key, remainder) in [("x", 0), ("y", 1)] {
        let paths: Vec<String> = (0..30)
            .filter(|index| index % 2 == remainder)
            .map(|index| p(index)[1..].to_owned())
            .collect();
        let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
        index = index.child(key, mirror_key(&paths));
    }
    let mut definition = definition("property").names("propertyNames", &["kind"]);
    if let Some(count) = entry_count {
        definition = definition.prop("entryCount", PropertyType::Long, &count.to_string());
    }
    definition.child(":index", index)
}

/// F3's unique `qeId`: one key per value, its `entry` the path.
fn id_index() -> Node {
    let index = (0..30).fold(Node::default(), |index, at| {
        index.child(
            &format!("id-{at:02}"),
            Node::default().multiple("entry", PropertyType::String, &[&p(at)]),
        )
    });
    definition("property")
        .names("propertyNames", &["qeId"])
        .boolean("unique", true)
        .child(":index", index)
}

/// The image's node-type index, declared for the fixture's indexed types.
fn node_type_index() -> Node {
    let index = Node::default()
        .child("sling%3AFolder", mirror_key(&["content/qe/t/b"]))
        .child("mix%3Areferenceable", mirror_key(&["content/qe/r/target"]));
    definition("property")
        .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"])
        .names("declaringNodeTypes", &["sling:Folder", "mix:referenceable"])
        .child(":index", index)
}

/// The image's reference index over F4.
fn reference_index() -> Node {
    let references = mirror_key(&["content/qe/r/r1/ref", "content/qe/r/r2/ref"]);
    let weak = mirror_key(&["content/qe/r/r3/weak"]);
    definition("reference")
        .child(":references", Node::default().child(UUID, references))
        .child(":weakreferences", Node::default().child(UUID, weak))
}

/// A counter definition whose `:index` samples `counts` (`:cnt` on the
/// mirror node of each path).
pub(super) fn counter(counts: &[(&str, i64)]) -> Node {
    let data = counts.iter().fold(Node::default(), |data, (path, count)| {
        with_count(data, path, *count)
    });
    definition("counter").child(":index", data)
}

/// `node` with `:cnt = count` on the mirror node of `path`.
fn with_count(node: Node, path: &str, count: i64) -> Node {
    let mut names = path.split('/').filter(|name| !name.is_empty());
    let Some(first) = names.next() else {
        return node.prop(":cnt", PropertyType::Long, &count.to_string());
    };
    let rest: Vec<&str> = names.collect();
    let mut node = node;
    let position = node.children.iter().position(|(name, _)| name == first);
    let child = position.map_or_else(Node::default, |at| node.children.remove(at).1);
    let child = with_count(child, &rest.join("/"), count);
    node.children.push((first.to_owned(), child));
    node
}

/// F1, F2 and F4 under `/content/qe`, and `/oak:index` with the counter,
/// node-type and reference indexes, then `kind` and F3's `qeId` when
/// `kind` is given.
fn store_with(kind: Option<Node>) -> Vec<(&'static str, Node)> {
    let qe = unstructured()
        .child("t", f1())
        .child("p", f2())
        .child("r", f4());
    let mut index = unstructured()
        .child("counter", counter(&COUNTS))
        .child("nodetype", node_type_index())
        .child("reference", reference_index());
    if let Some(kind) = kind {
        index = index.child("qeKind", kind).child("qeId", id_index());
    }
    vec![
        ("content", unstructured().child("qe", qe)),
        ("oak:index", index),
    ]
}

/// The QE store, with F3's property indexes when `indexed`.
pub(super) fn qe_store(indexed: bool) -> Vec<(&'static str, Node)> {
    store_with(indexed.then(|| kind_index(None)))
}

/// Runs `statement` over the QE store with F3.
pub(super) fn qe(statement: &str) -> Run {
    run_with(qe_store(true), &request(statement), &Settings::IMAGE)
}

/// The `EXPLAIN` row of a run: its plan and statement columns.
pub(super) fn explained(run: &Run) -> (String, String) {
    assert_eq!(run.ok(), 1);
    let values = run.values();
    (values[0][0].clone(), values[0][1].clone())
}

/// The plan `EXPLAIN <statement>` prints over the QE store with F3.
pub(super) fn plan_of(statement: &str) -> String {
    explained(&qe(&format!("EXPLAIN {statement}"))).0
}

/// `SelectorImpl.getPlan` around an index plan.
pub(super) fn selector(node_type: &str, name: &str, plan: &str) -> String {
    format!("[{node_type}] as [{name}] /* {plan} */")
}

/// `TraversingIndex.getPlan`.
pub(super) fn traverse(line: &str, entries: &str) -> String {
    format!("traverse\n    {line}\n    estimatedEntries: {entries}\n")
}

/// `PropertyIndexPlan.toString`.
pub(super) fn property(name: &str, values: &str, cost: &str) -> String {
    format!(
        "property {name}\n    indexDefinition: /oak:index/{name}\n    values: {values}\n    \
         estimatedCost: {cost}\n"
    )
}

/// The node at `path` below the root of `content`'s store.
fn at<'p>(root: NodeState<'p>, path: &str) -> NodeState<'p> {
    path.split('/')
        .filter(|name| !name.is_empty())
        .fold(root, |node, name| {
            node.child_node(name).expect("readable").expect("present")
        })
}

/// The children's names of the node at `path` in `content`'s store, in
/// the persisted child-map order (`getChildNodeEntries`).
pub(super) fn child_order(content: Vec<(&str, Node)>, path: &str) -> Vec<String> {
    let (segments, head) = store(&standard_types(), content);
    let root = NodeState::new(&segments, head)
        .child_node("root")
        .expect("readable")
        .expect("a root");
    at(root, path)
        .child_node_entries()
        .expect("readable")
        .into_iter()
        .map(|(name, _)| name)
        .collect()
}

/// The paths of the children of `/content/qe/p`, in child-map order.
pub(super) fn p_order() -> Vec<String> {
    child_order(qe_store(true), "/content/qe/p")
        .into_iter()
        .map(|name| format!("/content/qe/p/{name}"))
        .collect()
}

/// The rows `qeKind`'s key `key` yields: its mirror tree's matches in
/// the mirror's own child-map order.
pub(super) fn key_rows(key: &str) -> Vec<String> {
    child_order(
        qe_store(true),
        &format!("/oak:index/qeKind/:index/{key}/content/qe/p"),
    )
    .into_iter()
    .map(|name| format!("/content/qe/p/{name}"))
    .collect()
}

/// The keys of `qeKind`'s `:index`, in child-map order.
fn key_order() -> Vec<String> {
    child_order(qe_store(true), "/oak:index/qeKind/:index")
}

/// `'a', 'b'` for the values given.
fn quoted(values: &[String]) -> String {
    values
        .iter()
        .map(|value| format!("'{value}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

// QE §14 #1, §6.1: direct children in child-map order (not `:childOrder`),
// by traversal, half the counter's estimate.
#[test]
fn direct_children_are_traversed_in_child_map_order() {
    let statement = "SELECT * FROM [nt:base] WHERE ISCHILDNODE('/content/qe/t')";
    let run = qe(statement);
    run.ok();
    let expected: Vec<String> = child_order(qe_store(true), "/content/qe/t")
        .into_iter()
        .map(|name| format!("/content/qe/t/{name}"))
        .collect();
    assert_eq!(run.paths(), expected);
    assert_eq!(
        plan_of(statement),
        selector(
            "nt:base",
            "nt:base",
            &traverse("onlyDirectChildren: /content/qe/t", "550.0")
        )
    );
}

// QE §14 #2, §6.1: a pre-order walk in child-map order, the start node
// excluded, `estimatedEntries` from the counter.
#[test]
fn descendants_are_traversed_pre_order() {
    let statement = "SELECT * FROM [nt:base] WHERE ISDESCENDANTNODE('/content/qe/t')";
    let run = qe(statement);
    run.ok();
    let mut expected = Vec::new();
    for name in child_order(qe_store(true), "/content/qe/t") {
        let path = format!("/content/qe/t/{name}");
        let below = child_order(qe_store(true), &path);
        expected.push(path.clone());
        expected.extend(below.into_iter().map(|child| format!("{path}/{child}")));
    }
    assert_eq!(expected.len(), 5);
    assert_eq!(run.paths(), expected);
    assert_eq!(
        plan_of(statement),
        selector(
            "nt:base",
            "nt:base",
            &traverse("allDescendents: /content/qe/t", "1100.0")
        )
    );
}

// QE §14 #3–#4, §6.1: one node, and a missing one planned the same.
#[test]
fn one_node_plans_cost_one_even_when_missing() {
    let same = "SELECT * FROM [nt:base] WHERE ISSAMENODE('/content/qe/t/a')";
    let run = qe(same);
    run.ok();
    assert_eq!(run.paths(), ["/content/qe/t/a"]);
    assert_eq!(
        plan_of(same),
        selector(
            "nt:base",
            "nt:base",
            &traverse("oneNode: /content/qe/t/a", "1.0")
        )
    );
    let missing = "SELECT * FROM [nt:base] WHERE [jcr:path] = '/content/qe/t/zz'";
    assert_eq!(qe(missing).ok(), 0);
    assert_eq!(
        plan_of(missing),
        selector(
            "nt:base",
            "nt:base",
            &traverse("oneNode: /content/qe/t/zz", "1.0")
        )
    );
}

// QE §14 #5, §6.3: the node-type index, its `primaryTypes` the
// selector's `HashSet` (the fixture registry gives `sling:Folder` no
// primary subtype, so the set is the type alone).
#[test]
fn a_primary_type_selector_reads_the_node_type_index() {
    let statement = "SELECT * FROM [sling:Folder] WHERE ISDESCENDANTNODE('/content/qe')";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), ["/content/qe/t/b"]);
    let primary = hash_set_order(&["sling:Folder"]).join(", ");
    assert_eq!(
        plan_of(statement),
        selector(
            "sling:Folder",
            "sling:Folder",
            &format!(
                "nodeType\n    path: /content/qe\n    primaryTypes: [{primary}]\n    \
                 mixinTypes: []\n"
            )
        )
    );
}

// QE §14 #6, §4.1: a mixin selector's type set; the row matches by its
// mixin.
#[test]
fn a_mixin_selector_matches_by_mixin() {
    let statement = "SELECT * FROM [mix:referenceable] WHERE ISDESCENDANTNODE('/content')";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), ["/content/qe/r/target"]);
    let mixins = hash_set_order(&["mix:versionable", "mix:referenceable"]).join(", ");
    assert_eq!(
        plan_of(statement),
        selector(
            "mix:referenceable",
            "mix:referenceable",
            &format!(
                "nodeType\n    path: /content\n    primaryTypes: []\n    \
                 mixinTypes: [{mixins}]\n"
            )
        )
    );
}

// QE §14 #7: without F3 the whole repository is traversed and filtered.
#[test]
fn without_an_index_the_repository_is_traversed() {
    let statement = "SELECT * FROM [nt:base] WHERE [kind] = 'x'";
    let bare = |statement: &str| run_with(qe_store(false), &request(statement), &Settings::IMAGE);
    let run = bare(statement);
    run.ok();
    let expected: Vec<String> = p_order()
        .into_iter()
        .filter(|path| {
            let index: usize = path[path.len() - 2..].parse().expect("a number");
            index.is_multiple_of(2)
        })
        .collect();
    assert_eq!(run.paths(), expected);
    let (plan, _) = explained(&bare(&format!("EXPLAIN {statement}")));
    assert_eq!(
        plan,
        selector("nt:base", "nt:base", &traverse(ALL_NODES, "20100.0"))
    );
}

// QE §14 #8, §6.2: the property plan, `2 + 15` counted matches; the rows
// in the mirror's order.
#[test]
fn an_equality_reads_the_property_index() {
    let statement = "SELECT * FROM [nt:base] WHERE [kind] = 'x'";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), key_rows("x"));
    assert_eq!(
        plan_of(statement),
        selector("nt:base", "nt:base", &property("qeKind", "'x'", "17.0"))
    );
}

/// The rows of `qeKind` read for `values`: the keys in reverse `HashSet`
/// order.
fn reverse_set_rows(values: &[&str]) -> Vec<String> {
    hash_set_order(values)
        .iter()
        .rev()
        .flat_map(|key| key_rows(key))
        .collect()
}

// QE §14 #9, §6.2.4: `IN` reads the keys in reverse `HashSet` order; the
// plan lists them forward. The count limit is `max(10, 100 / 2)`.
#[test]
fn an_in_list_reads_the_keys_in_reverse_set_order() {
    let statement = "SELECT * FROM [nt:base] WHERE [kind] IN ('y', 'x')";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), reverse_set_rows(&["y", "x"]));
    let values = quoted(&hash_set_order(&["y", "x"]));
    assert_eq!(
        plan_of(statement),
        selector("nt:base", "nt:base", &property("qeKind", &values, "32.0"))
    );
}

// QE §14 #10, §4.4, §2.3: `OR` of equalities folds into an `IN`; the
// union alternative (10 + 17 + 17) loses to the original (32).
#[test]
fn an_or_of_equalities_folds_into_an_in_list() {
    let statement = "SELECT * FROM [nt:base] WHERE [kind] = 'x' OR [kind] = 'y'";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), reverse_set_rows(&["x", "y"]));
    let values = quoted(&hash_set_order(&["x", "y"]));
    let (plan, shown) = explained(&qe(&format!("EXPLAIN {statement}")));
    assert_eq!(
        plan,
        selector("nt:base", "nt:base", &property("qeKind", &values, "32.0"))
    );
    assert_eq!(shown, statement);
}

// QE §14 #11, §2.2–§2.3: `[kind] = 'x' OR [num] = 3` keeps the original
// (traversal 20100 against 10 + 17 + 20100); with both branches indexed
// the union wins, `qn` first, and `EXPLAIN` shows the left-most branch's
// recomposed statement.
#[test]
fn an_or_over_two_properties_chooses_between_original_and_union() {
    let kept = "SELECT * FROM [nt:base] WHERE [kind] = 'x' OR [num] = 3";
    let run = qe(kept);
    run.ok();
    let expected: Vec<String> = p_order()
        .into_iter()
        .filter(|path| {
            let index: usize = path[path.len() - 2..].parse().expect("a number");
            index.is_multiple_of(2) || index == 3
        })
        .collect();
    assert_eq!(run.paths(), expected);
    let (plan, shown) = explained(&qe(&format!("EXPLAIN {kept}")));
    assert_eq!(
        plan,
        selector("nt:base", "nt:base", &traverse(ALL_NODES, "20100.0"))
    );
    assert_eq!(shown, kept);

    let union = "SELECT * FROM [nt:base] WHERE [kind] = 'x' OR [qeId] = 'id-03'";
    let kind = "[nt:base].[kind] = 'x'";
    let id = "[nt:base].[qeId] = 'id-03'";
    let order = hash_set_order(&[kind, id]);
    let branch_plan = |constraint: &str| {
        let plan = if constraint == kind {
            property("qeKind", "'x'", "17.0")
        } else {
            property("qeId", "'id-03'", "2.0")
        };
        selector("nt:base", "nt:base", &plan)
    };
    let branch_rows = |constraint: &str| {
        if constraint == kind {
            key_rows("x")
        } else {
            vec![p(3)]
        }
    };
    let run = qe(union);
    run.ok();
    let expected: Vec<String> = [&order[1], &order[0]]
        .into_iter()
        .flat_map(|constraint| branch_rows(constraint))
        .collect();
    assert_eq!(run.paths(), expected);
    let (plan, shown) = explained(&qe(&format!("EXPLAIN {union}")));
    assert_eq!(
        plan,
        format!(
            "{} union {}",
            branch_plan(&order[1]),
            branch_plan(&order[0])
        )
    );
    assert_eq!(shown, format!("SELECT * FROM [nt:base] WHERE {}", order[1]));
}

// Review finding E2 (task 1375): each union copy's comparison copies its
// operand with `PropertyValueImpl.createCopy()`, which drops the type of
// `PROPERTY(p, 'type')`. Typed, `qeId` (a STRING) is no NAME and `p03`
// would not match; the copy is untyped, so it does, as in the image.
#[test]
fn a_union_copy_drops_a_typed_property_s_type() {
    let typed = "SELECT * FROM [nt:base] WHERE [kind] = 'x' OR PROPERTY([qeId], 'NAME') = 'id-03'";
    let untyped = "SELECT * FROM [nt:base] WHERE [kind] = 'x' OR [qeId] = 'id-03'";
    let sorted = |statement: &str| {
        let run = qe(statement);
        run.ok();
        let mut paths = run.paths();
        paths.sort();
        paths
    };
    let rows = sorted(typed);
    assert!(rows.contains(&p(3)), "{rows:?}");
    assert_eq!(rows, sorted(untyped));
    let (plan, shown) = explained(&qe(&format!("EXPLAIN {typed}")));
    assert_eq!(plan, plan_of(untyped));
    assert!(!shown.contains("property("), "{shown}");
}

/// The walk of every `qeKind` key in `:index` child order, the key
/// stripped and each path once.
fn every_key_rows() -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for key in key_order() {
        for path in key_rows(&key) {
            if !rows.contains(&path) {
                rows.push(path);
            }
        }
    }
    rows
}

// QE §14 #12, §6.2.3: `IS NOT NULL` reads every value; the visitor
// counts 30 matches, under its limit of 100 so not multiplied by ten
// (`ContentMirrorStoreStrategy.count`: `if (count >= max) count *= 10`).
#[test]
fn is_not_null_reads_every_value() {
    let statement = "SELECT * FROM [nt:base] WHERE [kind] IS NOT NULL";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), every_key_rows());
    assert_eq!(
        plan_of(statement),
        selector(
            "nt:base",
            "nt:base",
            &property("qeKind", EVERY_VALUE, "32.0")
        )
    );
}

// QE §14 #13, §6.2.2: a range and a `LIKE` read every value too.
#[test]
fn ranges_and_like_read_every_value() {
    let every = selector(
        "nt:base",
        "nt:base",
        &property("qeKind", EVERY_VALUE, "32.0"),
    );
    let range = "SELECT * FROM [nt:base] WHERE [kind] > 'w'";
    let run = qe(range);
    run.ok();
    assert_eq!(run.paths(), every_key_rows());
    assert_eq!(plan_of(range), every);
    let like = "SELECT * FROM [nt:base] WHERE [kind] LIKE 'x%'";
    let run = qe(like);
    run.ok();
    let x = key_rows("x");
    let expected: Vec<String> = every_key_rows()
        .into_iter()
        .filter(|path| x.contains(path))
        .collect();
    assert_eq!(run.paths(), expected);
    assert_eq!(plan_of(like), every);
}

// QE §14 #14, §6.2.2: a unique hit costs `2 + 0`, which stops the search.
#[test]
fn a_unique_hit_costs_two() {
    let statement = "SELECT * FROM [nt:base] WHERE [qeId] = 'id-07'";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), [p(7)]);
    assert_eq!(
        plan_of(statement),
        selector("nt:base", "nt:base", &property("qeId", "'id-07'", "2.0"))
    );
}

// QE §14 #15, §6.2.4: a unique `IN` reads its keys in `HashSet` order,
// not reversed; three values cost `2 + 3`.
#[test]
fn a_unique_in_list_reads_its_keys_in_set_order() {
    let statement = "SELECT * FROM [nt:base] WHERE [qeId] IN ('id-03', 'id-01', 'id-02')";
    let run = qe(statement);
    run.ok();
    let order = hash_set_order(&["id-03", "id-01", "id-02"]);
    let expected: Vec<String> = order
        .iter()
        .map(|key| p(key[3..].parse().expect("a number")))
        .collect();
    assert_eq!(run.paths(), expected);
    assert_eq!(
        plan_of(statement),
        selector(
            "nt:base",
            "nt:base",
            &property("qeId", &quoted(&order), "5.0")
        )
    );
}

// QE §14 #16, §6.2.3: `ALL_CHILDREN` scales the mirror count. Counted, 15
// stays under 80% of `/content/qe/p`'s 130; with `entryCount` 1000000
// (10000 + 1) it is cut to `max(min(10001, 104), 10001 / 20100 * 130)`.
#[test]
fn a_descendant_restriction_scales_the_count() {
    let statement =
        "SELECT * FROM [nt:base] WHERE [kind] = 'x' AND ISDESCENDANTNODE('/content/qe/p')";
    let run = qe(statement);
    run.ok();
    assert_eq!(run.paths(), key_rows("x"));
    assert_eq!(
        plan_of(statement),
        selector("nt:base", "nt:base", &property("qeKind", "'x'", "17.0"))
    );
    let counted = || store_with(Some(kind_index(Some(1_000_000))));
    let run = run_with(counted(), &request(statement), &Settings::IMAGE);
    run.ok();
    assert_eq!(run.paths(), key_rows("x"));
    let explain = run_with(
        counted(),
        &request(&format!("EXPLAIN {statement}")),
        &Settings::IMAGE,
    );
    assert_eq!(
        explained(&explain).0,
        selector("nt:base", "nt:base", &property("qeKind", "'x'", "106.0"))
    );
}

// Review finding F5 (task 1375): `QueryManagerImpl.executeQuery`'s
// `catch (IllegalArgumentException e)` also wraps a subclass, such as the
// `PatternSyntaxException` of a property index's `valuePattern` while
// planning (probed, `fixtures/query-review-1375/`, `value-pattern*`). The
// query validator's own `PatternSyntaxException` is thrown while the
// repository starts, outside that `catch`, and stays unwrapped.
#[test]
fn a_pattern_syntax_exception_is_wrapped_only_inside_execute_query() {
    let index = unstructured().child(
        "vp",
        definition("property")
            .names("propertyNames", &["vp"])
            .string("valuePattern", "[")
            .child(":index", Node::default()),
    );
    let pattern =
        "java.util.regex.PatternSyntaxException: Unclosed character class near index 0\n[\n^";
    for statement in [
        "SELECT [jcr:path] FROM [nt:base] WHERE [vp] = 'a'",
        "EXPLAIN SELECT [jcr:path] FROM [nt:base] WHERE [vp] = 'a'",
        "SELECT [jcr:path] FROM [nt:base] WHERE [vp] IS NOT NULL",
    ] {
        let run = run_with(
            vec![("oak:index", index.clone())],
            &request(statement),
            &Settings::IMAGE,
        );
        assert_eq!(
            run.error().to_string(),
            format!("javax.jcr.query.InvalidQueryException: {pattern}"),
            "{statement}"
        );
    }
    let validator = unstructured().child(
        "queryValidator",
        unstructured().child(
            "v",
            unstructured()
                .string("pattern", "[")
                .string("comment", "c")
                .boolean("failQuery", true),
        ),
    );
    let run = run_with(
        vec![("oak:index", validator)],
        &request("SELECT [jcr:path] FROM [nt:base]"),
        &Settings::IMAGE,
    );
    assert_eq!(run.error().to_string(), pattern);
}
