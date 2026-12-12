//! QI §8.1 #15–#16 and QE §14 #5–#6 over stores shaped as Oak writes
//! the node-type index. Every expected `HashSet` order was worked out
//! from `String.hashCode` outside froe (a table of 16 slots doubling
//! past three quarters full, insertion order within a slot), and agrees
//! with task 1328's registry tests for the same sets.

use super::{IS_INDEXED_DEPTH_LIMIT, cost, plan_text, query};
use crate::content::NodeState;
use crate::content::property::PropertyType as StoredType;
use crate::java_hash::GenericJavaHashSet;
use crate::query::QueryError;
use crate::query::indexes::property::test_support::{
    ImageOutcome, at, depth_first, image_outcome, mirror_key, with_root,
};
use crate::query::model::ast::{Operator, QueryOptions, Selector};
use crate::query::model::filter::{Filter, PathRestriction, PropertyRestriction};
use crate::query::model::settings::Settings;
use crate::query::model::values::conversion::NO_STORE;
use crate::query::model::values::{PropertyType, PropertyValue, Value};
use crate::writer::content_edit::fixture::Node;

/// `mix:referenceable`'s fourteen stored primary subtypes, in the
/// order task 1328 stores them.
const REFERENCEABLE_PRIMARIES: &str = "nt:resource nt:frozenNode rep:Authorizable rep:User \
    rep:Group rep:SystemUser rep:Token rep:Members nt:versionHistory nt:version oak:Resource \
    rep:AuthorizableFolder sling:VanityPath nt:linkedFile";

fn set(names: &[&str]) -> GenericJavaHashSet<String> {
    let mut set = GenericJavaHashSet::new();
    for name in names {
        set.insert((*name).to_owned());
    }
    set
}

/// A selector's filter with the `SelectorImpl` constructor's sets: the
/// stored names, then the type itself.
fn selector(name: &str, supertypes: &[&str], primaries: &[&str], mixins: &[&str]) -> Filter {
    let selector = Selector {
        node_type: name.to_owned(),
        node_type_name: Some(name.to_owned()),
        is_mixin: false,
        selector_name: name.to_owned(),
        matches_all_types: name == "nt:base",
        supertypes: set(supertypes),
        primary_types: set(primaries),
        mixin_types: set(mixins),
    };
    Filter::new(&selector, String::new(), QueryOptions::default())
}

/// `[nt:folder]`: QI §8.1 #16.
fn folder() -> Filter {
    selector(
        "nt:folder",
        &["nt:hierarchyNode", "mix:created", "nt:base", "nt:folder"],
        &["sling:Folder", "sling:OrderedFolder", "nt:folder"],
        &[],
    )
}

/// `[mix:referenceable]`: QE §14 #6.
fn referenceable() -> Filter {
    selector(
        "mix:referenceable",
        &["mix:referenceable"],
        &REFERENCEABLE_PRIMARIES.split(' ').collect::<Vec<_>>(),
        &["mix:versionable", "qe:Tagged", "mix:referenceable"],
    )
}

fn descendants(mut filter: Filter, path: &str) -> Filter {
    filter.restrict_path(Some(path), PathRestriction::AllChildren);
    filter
}

/// The `:index` of a node-type index: one mirror for both properties.
fn content() -> Node {
    let keys: [(&str, &[&str]); 7] = [
        ("nt%3Afolder", &["content/qe/f1", "content/qe/f1/f2"]),
        ("sling%3AFolder", &["content/qe/t/b", "content/x/s"]),
        ("sling%3AOrderedFolder", &["content/qe/o"]),
        ("nt%3Aunstructured", &["content/qe/t", "content/qe/t/a"]),
        ("nt%3Aresource", &["content/qe/r/res"]),
        (
            "mix%3Areferenceable",
            &["content/qe/r/target", "content/qe/r/res"],
        ),
        ("qe%3ATagged", &["content/qe/r/tagged"]),
    ];
    keys.into_iter()
        .fold(Node::default(), |index, (key, paths)| {
            index.child(key, mirror_key(paths))
        })
}

fn definition(build: impl FnOnce(Node) -> Node) -> Node {
    build(
        Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"]),
    )
}

fn store(definitions: Vec<(&str, Node)>) -> Node {
    let oak_index = definitions.into_iter().fold(
        Node::typed("nt:unstructured"),
        |node, (name, definition)| node.child(name, definition),
    );
    Node::default().child("oak:index", oak_index)
}

fn standard() -> Node {
    store(vec![(
        "nodetype",
        definition(|node| node.child(":index", content())),
    )])
}

fn rows(root: &NodeState<'_>, filter: &Filter) -> Result<Vec<String>, QueryError> {
    let settings = Settings::IMAGE;
    let mut cursor = query(filter, root, &settings)?;
    let mut rows = Vec::new();
    while let Some(row) = cursor.next_row()? {
        rows.push(row.path);
    }
    Ok(rows)
}

/// The paths under `key` of the `nodetype` definition, in Oak's order
/// within one key, worked out independently of the walk; none for a
/// key the index does not hold.
fn key_rows(root: &NodeState<'_>, key: &str) -> Vec<String> {
    let index = at(root, "oak:index/nodetype/:index");
    let mut paths = Vec::new();
    if let Some(key) = index.child_node(key).expect("readable") {
        depth_first(&key, "", &mut paths);
    }
    paths
}

/// The rows of `keys` read in the order given, each path once.
fn keys_rows(root: &NodeState<'_>, keys: &[&str]) -> Vec<String> {
    let mut rows: Vec<String> = Vec::new();
    for key in keys {
        for path in key_rows(root, key) {
            if !rows.contains(&path) {
                rows.push(path);
            }
        }
    }
    rows
}

/// QI §8.1 #16, QE §14 #5: the encoded set iterates `nt%3Afolder`,
/// `sling%3AFolder`, `sling%3AOrderedFolder`; the mirror reads the keys
/// in reverse; the plan prints the un-encoded set.
#[test]
fn a_folder_selector_reads_its_type_keys_in_reverse_set_order() {
    with_root(&standard(), |root| {
        let filter = folder();
        let expected = keys_rows(
            root,
            &["sling%3AOrderedFolder", "sling%3AFolder", "nt%3Afolder"],
        );
        assert_eq!(rows(root, &filter).expect("rows"), expected);
        assert_eq!(
            plan_text(&filter),
            "nodeType\n    path: /\n    primaryTypes: [nt:folder, sling:Folder, \
             sling:OrderedFolder]\n    mixinTypes: []\n"
        );
        // 2 + the five hits under the three keys, and 2 for no mixins.
        assert_eq!(
            cost(&filter, root).expect("cost").to_bits(),
            9.0f64.to_bits()
        );

        let below = descendants(folder(), "/content/qe");
        let expected: Vec<String> = expected
            .into_iter()
            .filter(|path| path.starts_with("/content/qe/"))
            .collect();
        assert_eq!(rows(root, &below).expect("rows"), expected);
        assert!(
            plan_text(&below)
                .lossy()
                .contains("    path: /content/qe\n")
        );
    });
}

/// QE §14 #6, QI §8.1 #16: a mixin selector's primary types, then its
/// mixin types; a node found under both appears once, at its first
/// (primary) position.
#[test]
fn a_mixin_selector_reads_primaries_first_and_keeps_each_path_once() {
    with_root(&standard(), |root| {
        let filter = referenceable();
        let expected = keys_rows(
            root,
            &[
                "nt%3Aresource",
                "mix%3Aversionable",
                "qe%3ATagged",
                "mix%3Areferenceable",
            ],
        );
        assert_eq!(expected[0], "/content/qe/r/res");
        assert_eq!(expected.len(), 3);
        assert_eq!(rows(root, &filter).expect("rows"), expected);
        assert_eq!(
            plan_text(&filter),
            "nodeType\n    path: /\n    primaryTypes: [rep:Group, nt:versionHistory, \
             oak:Resource, nt:linkedFile, rep:Token, nt:version, rep:Members, \
             rep:AuthorizableFolder, sling:VanityPath, rep:SystemUser, nt:frozenNode, \
             nt:resource, rep:User, rep:Authorizable]\n    mixinTypes: [qe:Tagged, \
             mix:versionable, mix:referenceable]\n"
        );
        // Primary: 2 + 1 hit; mixin: 2 + 1 + 2 hits.
        assert_eq!(
            cost(&filter, root).expect("cost").to_bits(),
            8.0f64.to_bits()
        );
    });
}

fn infinite(filter: &Filter, root: &NodeState<'_>) -> bool {
    cost(filter, root).expect("cost").is_infinite()
}

fn option(filter: &mut Filter, name: &str, value: &str) {
    let value = PropertyValue::single(PropertyType::String, Value::String(value.into()));
    filter
        .restrict_property(name, Operator::Equal, Some(value), None, NO_STORE)
        .expect("restricted");
}

/// QI §2.5.1: the gates, and `OPTION(INDEX NAME nodetype)` in lower
/// case, which also overrides a tag.
#[test]
fn the_cost_gates_follow_node_type_index_get_cost() {
    with_root(&standard(), |root| {
        assert!(infinite(&selector("nt:base", &[], &[], &[]), root));
        let mut native = folder();
        native.property_restrictions.put(
            "native*lucene".into(),
            PropertyRestriction::new("native*lucene".to_owned()),
        );
        assert!(infinite(&native, root));
        for (name, value, expected) in [
            (":indexName", "nodetype", false),
            (":indexName", "nodeType", true),
            (":indexTag", "x", true),
        ] {
            let mut filter = folder();
            option(&mut filter, name, value);
            assert_eq!(infinite(&filter, root), expected, "{name} = {value}");
        }
        let mut both = folder();
        option(&mut both, ":indexName", "nodetype");
        option(&mut both, ":indexTag", "x");
        assert!(!infinite(&both, root));
    });
}

/// QI §8.1 #15: a disabled node-type index is no index; executing it
/// anyway is Oak's `IllegalStateException`.
#[test]
fn a_disabled_node_type_index_declines() {
    let disabled = store(vec![(
        "nodetype",
        Node::typed("oak:QueryIndexDefinition")
            .string("type", "disabled")
            .names("propertyNames", &["jcr:primaryType", "jcr:mixinTypes"])
            .child(":index", content()),
    )]);
    with_root(&disabled, |root| {
        let filter = folder();
        assert!(infinite(&filter, root));
        let error = rows(root, &filter).expect_err("no index");
        assert_eq!(error.java_class, "java.lang.IllegalStateException");
        let text = filter.to_java_string(NO_STORE).expect("text");
        assert_eq!(
            error.message,
            format!("NodeType index is used even when no index is available for filter {text}")
        );
    });
}

/// QI §2.5.1 `getIndexNode`: a definition declaring one of the
/// selector's supertypes wins at once, wherever it is stored; one
/// without `declaringNodeTypes` is the fallback; a declaring one that
/// does not match is never used.
#[test]
fn declaring_node_types_choose_the_definition() {
    let plain_content = Node::default()
        .child("nt%3Afolder", mirror_key(&["content/plain"]))
        .child("mix%3Areferenceable", mirror_key(&["content/plain/r"]));
    let typed_content = Node::default()
        .child("nt%3Afolder", mirror_key(&["content/typed"]))
        .child("mix%3Areferenceable", mirror_key(&["content/typed/r"]));
    let both = store(vec![
        (
            "plain",
            definition(|node| node.child(":index", plain_content.clone())),
        ),
        (
            "typed",
            definition(|node| {
                node.names("declaringNodeTypes", &["nt:folder"])
                    .child(":index", typed_content.clone())
            }),
        ),
    ]);
    with_root(&both, |root| {
        assert_eq!(rows(root, &folder()).expect("rows"), ["/content/typed"]);
        assert_eq!(
            rows(root, &referenceable()).expect("rows"),
            ["/content/plain/r"]
        );
    });
    let typed_only = store(vec![(
        "typed",
        definition(|node| {
            node.names("declaringNodeTypes", &["nt:folder"])
                .child(":index", typed_content)
        }),
    )]);
    with_root(&typed_only, |root| {
        assert!(!infinite(&folder(), root));
        assert!(infinite(&referenceable(), root));
    });
}

/// QI §2.8 and task 1303's note: of two definitions alike, the first in
/// `/oak:index`'s raw stored order answers.
#[test]
fn the_first_definition_in_raw_stored_order_answers() {
    let names = ["zeta", "alpha", "mid", "b"];
    let definitions = names
        .iter()
        .map(|name| {
            let path = format!("content/{name}");
            let key = mirror_key(&[path.as_str()]);
            let content = Node::default().child("nt%3Afolder", key);
            (*name, definition(|node| node.child(":index", content)))
        })
        .collect();
    with_root(&store(definitions), |root| {
        let first = at(root, "oak:index")
            .child_node_entries()
            .expect("readable")
            .into_iter()
            .next()
            .expect("a definition")
            .0;
        assert_eq!(
            rows(root, &folder()).expect("rows"),
            [format!("/content/{first}")]
        );
    });
}

/// QI §2.5.1 `isIndexed`: an index below an ancestor of the path makes
/// the path indexed, but the cost is taken at the root only; each
/// property may be found at a different level.
#[test]
fn an_index_below_the_root_is_found_but_not_costed() {
    let nested = Node::default().child(
        "content",
        store(vec![(
            "nodetype",
            definition(|node| node.child(":index", content())),
        )]),
    );
    with_root(&nested, |root| {
        assert!(infinite(&descendants(folder(), "/content/qe"), root));
        let error = rows(root, &descendants(folder(), "/content/qe")).expect_err("no index");
        assert_eq!(error.java_class, "java.lang.IllegalArgumentException");
        assert_eq!(error.message, "No index for jcr:primaryType");
        // The node at the path itself is never checked.
        let error = rows(root, &descendants(folder(), "/content")).expect_err("not indexed");
        assert_eq!(error.java_class, "java.lang.IllegalStateException");
    });
    let split = store(vec![(
        "primary",
        Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .names("propertyNames", &["jcr:primaryType"])
            .child(":index", content()),
    )])
    .child(
        "content",
        store(vec![(
            "mixin",
            Node::typed("oak:QueryIndexDefinition")
                .string("type", "property")
                .names("propertyNames", &["jcr:mixinTypes"])
                .child(":index", content()),
        )]),
    );
    with_root(&split, |root| {
        let filter = descendants(folder(), "/content/qe");
        assert!(super::is_indexed(root, &filter.path, &filter).expect("indexed"));
        // The mixin half has no definition at the root.
        assert!(infinite(&filter, root));
    });
}

/// Oak recurses once per path element while the path is not indexed;
/// froe refuses past its bound rather than answer where Oak's stack
/// may overflow.
#[test]
fn the_is_indexed_recursion_is_bounded() {
    with_root(&Node::default(), |root| {
        let path = |elements: usize| "/a".repeat(elements);
        let filter = folder();
        let shallow = path(IS_INDEXED_DEPTH_LIMIT + 1);
        assert!(!super::is_indexed(root, &shallow.into(), &filter).expect("answered"));
        let deep = path(IS_INDEXED_DEPTH_LIMIT + 2);
        let error = super::is_indexed(root, &deep.into(), &filter).expect_err("refused");
        assert_eq!(error.refusal, Some("R-query-stack-depth"));
    });
}

/// QI §2.4: a unique definition answers its keys in forward set order
/// and counts one per key.
#[test]
fn a_unique_node_type_index_reads_keys_in_set_order() {
    let entry = |path: &str| Node::default().multiple("entry", StoredType::String, &[path]);
    let content = Node::default()
        .child("nt%3Afolder", entry("/content/u/folder"))
        .child("sling%3AFolder", entry("/content/u/sling"))
        .child("sling%3AOrderedFolder", entry("/content/u/ordered"));
    let unique = store(vec![(
        "nodetype",
        definition(|node| node.boolean("unique", true).child(":index", content)),
    )]);
    with_root(&unique, |root| {
        assert_eq!(
            rows(root, &folder()).expect("rows"),
            [
                "/content/u/folder",
                "/content/u/sling",
                "/content/u/ordered"
            ]
        );
        assert_eq!(
            cost(&folder(), root).expect("cost").to_bits(),
            7.0f64.to_bits()
        );
    });
}

/// QI §2.5.1: the definition's value pattern filters the un-encoded
/// names; one that does not compile is the constructor's exception.
#[test]
fn the_value_pattern_filters_the_type_names() {
    let excluding = store(vec![(
        "nodetype",
        definition(|node| {
            node.multiple("valueExcludedPrefixes", StoredType::String, &["sling:"])
                .child(":index", content())
        }),
    )]);
    with_root(&excluding, |root| {
        let expected = keys_rows(root, &["nt%3Afolder"]);
        assert_eq!(rows(root, &folder()).expect("rows"), expected);
        assert_eq!(
            cost(&folder(), root).expect("cost").to_bits(),
            6.0f64.to_bits()
        );
    });
    let broken = store(vec![(
        "nodetype",
        definition(|node| node.string("valuePattern", "(").child(":index", content())),
    )]);
    with_root(&broken, |root| {
        let error = cost(&folder(), root).expect_err("does not compile");
        assert_eq!(error.java_class, "java.util.regex.PatternSyntaxException");
        assert!(
            error.message.lossy().starts_with("Unclosed group"),
            "{}",
            error.message.lossy()
        );
    });
}

/// `[nt:file]`, the image probe's selector (`pattern/*`, `binary/*`).
fn file() -> Filter {
    selector(
        "nt:file",
        &["nt:hierarchyNode", "mix:created", "nt:base", "nt:file"],
        &["nt:file"],
        &[],
    )
}

/// The image's outcome of a probe case planning `[nt:file]`: its
/// exception, or that it planned.
fn image_plans(id: &str) -> Result<(), (String, String)> {
    match image_outcome(id) {
        ImageOutcome::Rows(plan) => {
            assert!(plan.contains("/* nodeType"), "{plan}");
            Ok(())
        }
        ImageOutcome::Thrown(class, message) => Err((class, message)),
    }
}

/// froe's planning of `[nt:file]`: its exception, or that it planned.
fn froe_plans(root: &NodeState<'_>) -> Result<(), (String, String)> {
    match cost(&file(), root) {
        Ok(cost) => {
            assert!(cost.is_finite(), "{cost}");
            Ok(())
        }
        Err(error) => {
            assert!(error.refusal.is_none(), "refused: {error}");
            Err((error.java_class, error.message.into_lossy()))
        }
    }
}

/// The node-type index's value pattern throws what Oak's `ValuePattern`
/// throws matching a type name: a `\b{g}` read past the end, and a
/// single non-`STRING` prefix's `null`.
#[test]
fn value_pattern_failures_are_the_images_exceptions() {
    let cases = [
        (
            "pattern/nodetype/grapheme/0",
            Node::default().string("valuePattern", "nt:fil(?=e)\\b{g}e"),
        ),
        (
            "pattern/nodetype/include-long/0",
            Node::default().prop("valueIncludedPrefixes", StoredType::Long, "5"),
        ),
        (
            "pattern/nodetype/exclude-long/0",
            Node::default().prop("valueExcludedPrefixes", StoredType::Long, "5"),
        ),
    ];
    for (id, pattern) in cases {
        let root = store(vec![(
            "nodetype",
            definition(|mut node| {
                node.properties.extend(pattern.properties);
                node.child(":index", content())
            }),
        )]);
        with_root(&root, |root| {
            assert_eq!(froe_plans(root), image_plans(id), "{id}");
        });
    }
}

/// `getIndexNode` reads `type` with `getValue(Type.STRING)` and the
/// name lists with `getValue(Type.STRINGS)`: a `BINARY` value inline is
/// its text, an external one throws `readString`'s
/// `IllegalStateException` (the image's `binary/*` cases).
#[test]
fn binary_definition_properties_read_as_the_image_reads_them() {
    let external = "010080fa0120dc6af933f12f5f9068b32e17c6974f8bb4040687f099783531a0c7665aa861ec";
    let names = ["jcr:primaryType", "jcr:mixinTypes"];
    let base = || Node::typed("oak:QueryIndexDefinition");
    let cases: Vec<(&str, Node)> = vec![
        (
            "binary/type/inline",
            base()
                .prop("type", StoredType::Binary, "property")
                .names("propertyNames", &names),
        ),
        (
            "binary/type/external/0",
            base()
                .external("type", &[external], false)
                .names("propertyNames", &names),
        ),
        (
            "binary/propertyNames/inline",
            base()
                .string("type", "property")
                .multiple("propertyNames", StoredType::Binary, &names),
        ),
        (
            "binary/propertyNames/external",
            base()
                .string("type", "property")
                .external("propertyNames", &[external], false),
        ),
        (
            "binary/declaringNodeTypes/inline",
            base()
                .string("type", "property")
                .names("propertyNames", &names)
                .prop("declaringNodeTypes", StoredType::Binary, "nt:file"),
        ),
        (
            "binary/declaringNodeTypes/external",
            base()
                .string("type", "property")
                .names("propertyNames", &names)
                .external("declaringNodeTypes", &[external], false),
        ),
    ];
    for (id, definition) in cases {
        let root = store(vec![("nodetype", definition.child(":index", content()))]);
        with_root(&root, |root| {
            assert_eq!(froe_plans(root), image_plans(id), "{id}");
        });
    }
}

/// A deeper `isIndexed` level asks `getIndexNode` at a node the root's
/// level never asked: the root's primary walk stopped at the root's
/// definition, so `/a`'s unreadable one throws only one level down.
#[test]
fn a_deeper_is_indexed_level_reads_what_the_root_level_skipped() {
    let external = "010080fa0120dc6af933f12f5f9068b32e17c6974f8bb4040687f099783531a0c7665aa861ec";
    let primary_only = Node::typed("oak:QueryIndexDefinition")
        .string("type", "property")
        .names("propertyNames", &["jcr:primaryType"])
        .child(":index", content());
    let unreadable = Node::typed("oak:QueryIndexDefinition")
        .external("type", &[external], false)
        .child(":index", Node::default());
    let root = store(vec![("nodetype", primary_only)]).child(
        "a",
        Node::default().child("oak:index", Node::default().child("bad", unreadable)),
    );
    with_root(&root, |root| {
        let error = super::is_indexed(root, &"/a/b/c".into(), &folder()).expect_err("throws");
        assert_eq!(error.java_class, "java.lang.IllegalStateException");
        assert!(
            error.message.lossy().starts_with("String is too long: "),
            "{}",
            error.message.lossy()
        );
        // `/a` is the path's own node at the first level when the path
        // has one element, so it is never asked.
        assert!(!super::is_indexed(root, &"/a".into(), &folder()).expect("answered"));
    });
}
