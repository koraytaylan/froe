//! Task 1375 review finding F7b: a selector type whose type node has no
//! single-`NAME` `jcr:nodeTypeName`. Oak's `getNodeTypeName()` is then
//! `null`, and the query runs as the image runs it
//! (`tests/fixtures/query-review-1375-f7b/out/`): its own nodes no longer
//! match (only its subtypes' do), every `EXPLAIN` fails on `quote(null)`
//! while the rows are fetched, and the node-type index, when it serves the
//! selector, fails on `encode`'s `null` while the query is prepared.

use super::{Collected, Run, on_query_thread, request};
use crate::content::NodeState;
use crate::content::property::PropertyType;
use crate::query::ErrorPhase;
use crate::query::engine::evaluate::StoreBinaries;
use crate::query::indexes::node_type::NodeTypeIndex;
use crate::query::indexes::node_type::reference::ReferenceIndex;
use crate::query::indexes::property::plan::PropertyIndex;
use crate::query::indexes::property::test_support::mirror_key;
use crate::query::indexes::type_registry::TypeRegistry;
use crate::query::model::index_api::{QueryContext, QueryIndex};
use crate::query::model::settings::Settings;
use crate::writer::content_edit::fixture::{
    Node, TypeDef, standard_types, store_editing_types, with_primary_subtypes,
};

use super::super::execute;

/// The image's NPE of `quote(null)`.
const QUOTE_NULL: &str = "java.lang.NullPointerException: Cannot invoke \
                          \"String.replaceAll(String, String)\" because \"pathOrName\" is null";

/// The image's NPE of `PropertyIndexUtil.encode` over a `null`.
const ENCODE_NULL: &str =
    "java.lang.NullPointerException: Cannot invoke \"String.isEmpty()\" because \"v\" is null";

/// The fixture registry plus `my:Odd` (primary), its subtype
/// `my:OddChild` and the mixin `my:Tag`; `my:Odd` and `my:Tag` have a
/// STRING `jcr:nodeTypeName`, as the probe rewrote them.
fn types() -> Vec<TypeDef> {
    let mut types = standard_types();
    types.push(TypeDef {
        supertypes: vec!["nt:unstructured", "nt:base"],
        ..TypeDef::primary("my:Odd")
    });
    types.push(TypeDef {
        supertypes: vec!["my:Odd", "nt:unstructured", "nt:base"],
        ..TypeDef::primary("my:OddChild")
    });
    types.push(TypeDef::mixin("my:Tag"));
    with_primary_subtypes(types)
}

/// The types whose `jcr:nodeTypeName` the probe rewrote.
const BROKEN: &[&str] = &["my:Odd", "my:Tag"];

/// The type node with its `jcr:nodeTypeName` a STRING when `name` is
/// one of `broken`.
fn nameless(broken: &[&str], name: &str, mut node: Node) -> Node {
    if broken.contains(&name) {
        for property in &mut node.properties {
            if property.name == "jcr:nodeTypeName" {
                property.property_type = PropertyType::String;
            }
        }
    }
    node
}

/// `/c` with `o1` (`my:Odd`), `o2` (`my:OddChild`) and `u`
/// (`nt:unstructured` with the mixin `my:Tag`), and `/oak:index` when
/// `node_type_index` is given.
fn content(node_type_index: Option<Node>) -> Vec<(&'static str, Node)> {
    let c = Node::typed("nt:unstructured")
        .child("o1", Node::typed("my:Odd").string("p", "x"))
        .child("o2", Node::typed("my:OddChild").string("p", "x"))
        .child(
            "u",
            Node::typed("nt:unstructured")
                .mixin("my:Tag")
                .string("p", "x"),
        );
    let mut content = vec![("c", c)];
    if let Some(index) = node_type_index {
        content.push((
            "oak:index",
            Node::typed("nt:unstructured").child("nodetype", index),
        ));
    }
    content
}

/// The image's node-type index declared for `nt:unstructured`, a
/// supertype of `my:Odd`: it then serves `[my:Odd]` and reads its sets.
fn node_type_index() -> Node {
    let index = Node::default()
        .child("my%3AOdd", mirror_key(&["c/o1"]))
        .child("my%3AOddChild", mirror_key(&["c/o2"]))
        .child("nt%3Aunstructured", mirror_key(&["c", "c/u"]))
        .child("my%3ATag", mirror_key(&["c/u"]));
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "property")
        .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"])
        .names("declaringNodeTypes", &["nt:unstructured"])
        .child(":index", index)
}

fn run(statement: &str, node_type_index: Option<Node>) -> Run {
    run_breaking(statement, node_type_index, BROKEN)
}

/// [`run`] with the `jcr:nodeTypeName` of `broken` rewritten.
fn run_breaking(
    statement: &str,
    node_type_index: Option<Node>,
    broken: &'static [&'static str],
) -> Run {
    let request = request(statement);
    on_query_thread(move || {
        let edit = |name: &str, node: Node| nameless(broken, name, node);
        let (segments, head) = store_editing_types(&types(), &edit, content(node_type_index));
        let root = NodeState::new(&segments, head)
            .child_node("root")
            .expect("readable")
            .expect("a root");
        let registry = TypeRegistry::new(&root).expect("a registry");
        let settings = Settings::IMAGE;
        let cx = QueryContext {
            provider: &segments,
            root,
            settings: &settings,
            node_types: &registry,
            data_store: None,
        };
        let binaries = StoreBinaries {
            provider: &segments,
        };
        let property = PropertyIndex::new(&binaries);
        let indexes: Vec<&dyn QueryIndex> = vec![&property, &NodeTypeIndex, &ReferenceIndex];
        let mut collected = Collected::default();
        let outcome = execute(&cx, &indexes, &request, &mut collected);
        Run { collected, outcome }
    })
}

/// `types.tsv` `qe:Odd select`, `qe:Tag select`: the type's own nodes no
/// longer match; a subtype's still do.
#[test]
fn a_nameless_type_selects_only_its_subtypes() {
    assert_eq!(
        run("SELECT [jcr:path] FROM [my:Odd]", None).paths(),
        ["/c/o2"]
    );
    assert_eq!(
        run("SELECT [jcr:path] FROM [my:Odd] WHERE [p] = 'x'", None).paths(),
        ["/c/o2"]
    );
    let tag = run("SELECT [jcr:path] FROM [my:Tag]", None);
    assert_eq!(tag.ok(), 0);
    assert_eq!(
        run("SELECT [jcr:path] FROM [my:OddChild]", None).paths(),
        ["/c/o2"]
    );
}

/// `types.tsv` `*-explain`: `SelectorImpl.toString()` throws while the
/// rows are fetched, after the columns, for a single selector and for a
/// join alike.
#[test]
fn every_explain_of_a_nameless_type_fails_on_quote() {
    for statement in [
        "EXPLAIN SELECT [jcr:path] FROM [my:Odd]",
        "EXPLAIN SELECT [jcr:path] FROM [my:Tag] WHERE [p] = 'x'",
        "EXPLAIN SELECT [a].[jcr:path] FROM [my:Odd] AS a \
         INNER JOIN [nt:unstructured] AS b ON ISCHILDNODE(a, b)",
        "EXPLAIN SELECT [a].[jcr:path] FROM [nt:unstructured] AS b \
         INNER JOIN [my:Odd] AS a ON ISCHILDNODE(a, b)",
    ] {
        let run = run(statement, None);
        let error = run.error();
        assert_eq!(error.to_string(), QUOTE_NULL, "{statement}");
        assert_eq!(error.phase, ErrorPhase::WhileIterating, "{statement}");
        assert!(run.collected.columns.is_some(), "{statement}");
        assert!(run.collected.rows.is_empty(), "{statement}");
    }
    // The intact subtype explains as ever.
    let child = run("EXPLAIN SELECT [jcr:path] FROM [my:OddChild]", None);
    assert_eq!(child.ok(), 1);
}

/// `indexed.tsv` `qe:Odd *`: with the node-type index declared for a
/// supertype, costing it reads the selector's primary types, and
/// `encode` throws on their `null` while the query is prepared — for the
/// query and its `EXPLAIN` alike. The mixin's supertypes hold no declared
/// type, so the index is not asked and the query runs.
#[test]
fn the_node_type_index_fails_on_a_null_type_while_costing() {
    for statement in [
        "SELECT [jcr:path] FROM [my:Odd]",
        "EXPLAIN SELECT [jcr:path] FROM [my:Odd]",
        "SELECT [jcr:path] FROM [my:Odd] WHERE [p] = 'x' OR [q] = 'y'",
    ] {
        let run = run(statement, Some(node_type_index()));
        let error = run.error();
        assert_eq!(error.to_string(), ENCODE_NULL, "{statement}");
        assert_eq!(error.phase, ErrorPhase::BeforeRows, "{statement}");
    }
    let tag = run("SELECT [jcr:path] FROM [my:Tag]", Some(node_type_index()));
    assert_eq!(tag.ok(), 0);
    let explain = run(
        "EXPLAIN SELECT [jcr:path] FROM [my:Tag]",
        Some(node_type_index()),
    );
    assert_eq!(explain.error().to_string(), QUOTE_NULL);
}

/// `base.tsv`: with `nt:base` nameless, `[nt:base]` no longer matches all
/// types, yet every node is of one of its primary subtypes, so the rows
/// stay; its `EXPLAIN` fails on `quote(null)` all the same.
#[test]
fn a_nameless_nt_base_keeps_every_row() {
    let all = run_breaking("SELECT [jcr:path] FROM [nt:base]", None, &["nt:base"]);
    assert!(
        all.path_set()
            .is_superset(&super::set(&["/c", "/c/o1", "/c/o2", "/c/u"]))
    );
    let explain = run_breaking(
        "EXPLAIN SELECT [jcr:path] FROM [nt:base]",
        None,
        &["nt:base"],
    );
    assert_eq!(explain.error().to_string(), QUOTE_NULL);
    assert_eq!(
        run_breaking("SELECT [jcr:path] FROM [my:Odd]", None, &["nt:base"]).paths(),
        ["/c/o1", "/c/o2"]
    );
}
