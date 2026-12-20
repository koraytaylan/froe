//! Save boundaries and in-session child order, reproduced rather than
//! refused (`write-session-semantics.md` §0, §4, §5): the cases plan 0011
//! refused as `R-copy` and `R-child-order`, each now checked against the
//! order Oak's session builder produces.
//!
//! The expected orders are computed independently of the production model:
//! untouched names by the map-record sort of §4.2, touched names by the
//! closed form of §4.3 over the JDK-verified spread hash.

use crate::content::node::PropertyValues;
use crate::content::provider::tests::CountingSegmentProvider;
use crate::hashing::{compare_utf16_strings, map_entry_hash};
use crate::java_hash::spread_hash;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{Node, apply, node, operations, standard_types, store};
use crate::writer::content_edit::model::{ContentPath, NodeSpec, Operation, save_segments};
use crate::writer::content_edit::node_types::value_text;
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::content_edit::tree::EditTree;
use crate::writer::memory_segments::MemorySegments;

fn content() -> (MemorySegments, RecordIdentifier) {
    let mut bag = Node::typed("nt:unstructured");
    for name in ["a", "b", "c", "d", "e", "f", "g", "h"] {
        bag = bag.child(name, Node::typed("nt:folder"));
    }
    let mut mixin_ordered = Node::typed("nt:folder").mixin("mix:orderable");
    for name in ["k1", "k2", "k3", "k4", "k5"] {
        mixin_ordered = mixin_ordered.child(name, Node::typed("nt:folder"));
    }
    let unlisted = Node::typed("nt:unstructured")
        .child("p", Node::typed("nt:folder"))
        .child("q", Node::typed("nt:folder"))
        .child("r", Node::typed("nt:folder"))
        .names(":childOrder", &["p"]);
    // A `:childOrder` stored as a single STRING rather than NAMES.
    let stringly = Node::typed("nt:unstructured")
        .child("p", Node::typed("nt:folder"))
        .child("q", Node::typed("nt:folder"))
        .string(":childOrder", "q");
    let plain = Node::typed("nt:folder")
        .child(
            "x",
            Node::typed("nt:folder").child("deep", Node::typed("nt:folder")),
        )
        .child("y", Node::typed("nt:folder"));
    store(
        &standard_types(),
        vec![(
            "content",
            Node::typed("sling:Folder")
                .child("bag", bag)
                .child("mixin-ordered", mixin_ordered)
                .child("unlisted", unlisted)
                .child("stringly", stringly)
                .child("plain", plain),
        )],
    )
}

fn add_siblings(path: &ContentPath, names: &[String], leaf: &NodeSpec) -> Operation {
    Operation::AddNode {
        path: path.clone(),
        node: NodeSpec {
            primary_type: Some("nt:unstructured".to_owned()),
            children: names
                .iter()
                .map(|name| (name.clone(), leaf.clone()))
                .collect(),
            ..NodeSpec::default()
        },
    }
}

#[test]
fn wide_nested_and_flat_edits_keep_their_order_across_root_flushes() {
    const WIDTH: u32 = 4096;
    let names: Vec<_> = (0..WIDTH).rev().map(|i| format!("n{i}")).collect();
    let leaf = NodeSpec {
        primary_type: Some("nt:folder".to_owned()),
        ..NodeSpec::default()
    };
    let (store, head) = content();
    let mut tree = EditTree::new(&store, head).unwrap();
    let nested = ContentPath::parse("/content/nested").unwrap();
    let add = add_siblings(&nested, &names, &leaf);
    tree.apply(0, &add).unwrap();
    assert_eq!(tree.child_names(&nested).unwrap(), names);
    // Parent creation, type and empty order, then child creation, order
    // append and primary type per sibling, including across update.limit.
    let limit = super::session_builder::UPDATE_LIMIT + 1;
    assert_eq!(tree.session.flushes(), (3 + 3 * WIDTH) / limit);
    assert_eq!(tree.session.update_count(), (3 + 3 * WIDTH) % limit);

    let flat = ContentPath::parse("/content/unlisted").unwrap();
    for (i, name) in names.iter().enumerate() {
        tree.apply(
            i + 1,
            &Operation::AddNode {
                path: flat.child(name).unwrap(),
                node: leaf.clone(),
            },
        )
        .unwrap();
    }
    let mut expected = vec!["p".to_owned()];
    expected.extend_from_slice(&names);
    assert_eq!(tree.child_order_at(&flat).unwrap(), Some(expected));
    assert_eq!(tree.session.flushes(), (3 + 6 * WIDTH) / limit);
    assert_eq!(tree.session.update_count(), (3 + 6 * WIDTH) % limit);

    // Removal still counts two updates per child across the next flush.
    for (index, name) in names.iter().enumerate() {
        tree.apply(
            names.len() + 1 + index,
            &Operation::RemoveNode {
                path: nested.child(name).unwrap(),
            },
        )
        .unwrap();
    }
    assert_eq!(tree.child_order_at(&nested).unwrap(), Some(Vec::new()));
    assert_eq!(tree.session.flushes(), (3 + 8 * WIDTH) / limit);
    assert_eq!(tree.session.update_count(), (3 + 8 * WIDTH) % limit);
}

#[test]
fn sibling_removals_do_not_reread_the_order_for_every_child() {
    fn reads_for(width: usize) -> usize {
        let mut parent = Node::typed("nt:unstructured");
        let mut removals = Vec::new();
        for index in 0..width {
            let name = format!("child-{index}");
            parent = parent.child(&name, Node::typed("nt:folder"));
            removals.push(Operation::RemoveNode {
                path: ContentPath::parse(&format!("/content/{name}")).unwrap(),
            });
        }
        // Remove unlisted siblings first, leaving the stored order unchanged.
        let listed: Vec<_> = parent.children[width / 2..]
            .iter()
            .map(|(name, _)| name.clone())
            .collect();
        let listed: Vec<_> = listed.iter().map(String::as_str).collect();
        let (store, head) = store(
            &standard_types(),
            vec![("content", parent.names(":childOrder", &listed))],
        );
        let provider = CountingSegmentProvider::new(&store);
        let tree = EditTree::resolve(&provider, head, &removals).unwrap();
        let path = ContentPath::parse("/content").unwrap();
        assert_eq!(tree.child_order_at(&path).unwrap(), Some(Vec::new()));
        store
            .segments
            .keys()
            .map(|key| provider.segment_reads_for(*key))
            .sum()
    }

    // Quadrupling both widths permits extra child-map levels but rules
    // out a full order scan per removal, which costs sixteen times as much.
    let small = reads_for(128);
    let large = reads_for(512);
    assert!(large < small * 6, "{small} versus {large} segment reads");
}

#[test]
fn removal_drops_all_occurrences_and_keeps_unrelated_stale_names_on_disk() {
    let parent = Node::typed("nt:unstructured")
        .child("a", Node::typed("nt:folder"))
        .child("b", Node::typed("nt:folder"))
        .child("c", Node::typed("nt:folder"))
        .names(":childOrder", &["a", "b", "missing", "c", "b", "missing"]);
    let (mut store, head) = store(&standard_types(), vec![("content", parent)]);
    let written = apply(
        &mut store,
        head,
        &[
            r#"{"op":"remove-node","path":"/content/a"}"#,
            r#"{"op":"remove-node","path":"/content/b"}"#,
            r#"{"op":"add-node","path":"/content/d","primaryType":"nt:folder"}"#,
        ],
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        order(&store, written.head, "/content").unwrap(),
        ["missing", "c", "missing", "d"]
    );
}

#[test]
fn removing_added_siblings_clears_the_order_change_when_the_base_is_restored() {
    let (store, head) = content();
    let operations = operations(&[
        r#"{"op":"add-node","path":"/content/unlisted/a","primaryType":"nt:folder"}"#,
        r#"{"op":"add-node","path":"/content/unlisted/b","primaryType":"nt:folder"}"#,
        r#"{"op":"remove-node","path":"/content/unlisted/a"}"#,
        r#"{"op":"remove-node","path":"/content/unlisted/b"}"#,
    ]);
    let tree = EditTree::resolve(&store, head, &operations).unwrap();
    assert!(tree.is_unchanged());
}

#[test]
fn a_removed_name_can_be_readded_only_at_the_end() {
    let parent = Node::typed("nt:unstructured")
        .child("a", Node::typed("nt:folder"))
        .child("b", Node::typed("nt:folder"))
        .child("c", Node::typed("nt:folder"))
        .names(":childOrder", &["a", "b", "c", "b"]);
    let (store, head) = store(&standard_types(), vec![("content", parent)]);
    let operations = operations(&[
        r#"{"op":"remove-node","path":"/content/a"}"#,
        r#"{"op":"remove-node","path":"/content/b"}"#,
        r#"{"op":"add-node","path":"/content/b","primaryType":"nt:folder"}"#,
    ]);
    let tree = EditTree::resolve(&store, head, &operations).unwrap();
    let path = ContentPath::parse("/content").unwrap();
    assert_eq!(tree.child_order_at(&path).unwrap().unwrap(), ["c", "b"]);
}

#[test]
fn removal_reports_conversion_failure_before_a_later_missing_sibling() {
    let parent = Node::typed("nt:unstructured")
        .child("a", Node::typed("nt:folder"))
        .external(":childOrder", &["absent-blob"], false);
    let (store, head) = store(&standard_types(), vec![("content", parent)]);
    let operations = operations(&[
        r#"{"op":"remove-node","path":"/content/a"}"#,
        r#"{"op":"remove-node","path":"/content/missing"}"#,
    ]);
    assert!(matches!(
        EditTree::resolve(&store, head, &operations),
        Err(EditError::Refused {
            operation: Some(0),
            problem: EditProblem::Refused {
                rule: "R-external-blob-store",
                ..
            },
        })
    ));
}

#[test]
fn a_duplicate_nested_child_is_refused_at_its_full_path() {
    let (store, head) = content();
    let add = Operation::AddNode {
        path: ContentPath::parse("/content/nested").unwrap(),
        node: NodeSpec {
            primary_type: Some("nt:unstructured".to_owned()),
            children: ["a", "b", "a"]
                .into_iter()
                .map(|name| {
                    (
                        name.to_owned(),
                        NodeSpec {
                            primary_type: Some("nt:folder".to_owned()),
                            ..NodeSpec::default()
                        },
                    )
                })
                .collect(),
            ..NodeSpec::default()
        },
    };
    assert!(matches!(
        EditTree::resolve(&store, head, &[add]),
        Err(EditError::Refused {
            problem: EditProblem::NodeExists { path },
            ..
        }) if path == "/content/nested/a"
    ));
}

#[test]
fn an_append_moves_all_stale_occurrences_and_preserves_other_duplicates() {
    let (store, head) = store(
        &standard_types(),
        vec![(
            "content",
            Node::typed("nt:unstructured").names(":childOrder", &["b", "p", "b", "p"]),
        )],
    );
    let ops = operations(&[
        r#"{"op":"add-node","path":"/content/a","primaryType":"nt:folder"}"#,
        r#"{"op":"add-node","path":"/content/b","primaryType":"nt:folder"}"#,
        r#"{"op":"add-node","path":"/content/c","primaryType":"nt:folder"}"#,
    ]);
    let tree = EditTree::resolve(&store, head, &ops).unwrap();
    let path = ContentPath::parse("/content").unwrap();
    assert_eq!(
        tree.child_order_at(&path).unwrap().unwrap(),
        ["p", "p", "a", "b", "c"]
    );
}

#[test]
fn restoring_the_stored_order_clears_the_property_change() {
    let (store, head) = store(
        &standard_types(),
        vec![(
            "content",
            Node::typed("nt:unstructured")
                .child("a", Node::typed("nt:folder"))
                .child("b", Node::typed("nt:folder"))
                .ordered(),
        )],
    );
    let ops = operations(&[
        r#"{"op":"remove-node","path":"/content/b"}"#,
        r#"{"op":"add-node","path":"/content/b","primaryType":"nt:folder"}"#,
    ]);
    let mut tree = EditTree::resolve(&store, head, &ops).unwrap();
    let path = ContentPath::parse("/content").unwrap();
    let parent = tree.existing_node_mut(&path).unwrap();
    assert!(!parent.properties.contains_key(":childOrder"));
}

fn texts(
    store: &MemorySegments,
    head: RecordIdentifier,
    at: &str,
    name: &str,
) -> Option<Vec<String>> {
    let property = node(store, head, at)?.property(name).unwrap()?;
    Some(match property.values {
        PropertyValues::Single(value) => vec![value_text(&value)],
        PropertyValues::Multiple(values) => values.iter().map(value_text).collect(),
    })
}

fn order(store: &MemorySegments, head: RecordIdentifier, at: &str) -> Option<Vec<String>> {
    texts(store, head, at, ":childOrder")
}

fn applied(lines: &[&str]) -> (MemorySegments, RecordIdentifier) {
    let (mut store, head) = content();
    let written = apply(&mut store, head, lines).unwrap().unwrap();
    (store, written.head)
}

fn set(path: &str) -> String {
    format!(
        r#"{{"op":"set","path":"{path}","property":"p","value":{{"type":"String","value":"1"}}}}"#
    )
}

/// §4.2: a written child map enumerates by unsigned map hash, then name.
fn base_order(names: &[&str]) -> Vec<String> {
    let mut names: Vec<String> = names.iter().map(|name| (*name).to_owned()).collect();
    names.sort_by(|first, second| {
        map_entry_hash(first)
            .cmp(&map_entry_hash(second))
            .then_with(|| compare_utf16_strings(first, second))
    });
    names
}

/// §4.3's closed form: the existing names of `touched` (in insertion
/// order) as `new HashMap<>(nodes)` iterates them.
fn touched_order(touched: &[&str], existing: &[&str]) -> Vec<String> {
    // Capacity doubles past three quarters full; the copy is presized to
    // the smallest power of two at least `ceil(count / 0.75)`.
    let count = touched.len();
    let mut capacity: i32 = 16;
    while count * 4 > capacity as usize * 3 {
        capacity *= 2;
    }
    let copied = (count * 4).div_ceil(3).next_power_of_two() as i32;
    let mut keyed: Vec<(i32, i32, usize)> = touched
        .iter()
        .enumerate()
        .map(|(position, name)| {
            let hash = spread_hash(name);
            (hash & (copied - 1), hash & (capacity - 1), position)
        })
        .collect();
    keyed.sort_unstable();
    keyed
        .into_iter()
        .map(|(_, _, position)| touched[position])
        .filter(|name| existing.contains(name))
        .map(str::to_owned)
        .collect()
}

#[test]
fn touched_children_follow_the_untouched_ones_in_hash_map_order() {
    // I-4a: writes touch f, b, the new node and the removed d; a is
    // untouched until it is reordered to the end.
    let (store, head) = applied(&[
        &set("/content/bag/f"),
        &set("/content/bag/b"),
        r#"{"op":"add-node","path":"/content/bag/new","primaryType":"nt:folder"}"#,
        r#"{"op":"remove-node","path":"/content/bag/d"}"#,
        r#"{"op":"order-before","path":"/content/bag/a","before":null}"#,
    ]);
    let mut expected = base_order(&["c", "e", "g", "h"]);
    expected.extend(touched_order(&["f", "b", "new", "d"], &["f", "b", "new"]));
    expected.push("a".to_owned());
    // The touched names are not where the base order would put them.
    let mut untouched = base_order(&["b", "c", "e", "f", "g", "h", "new"]);
    untouched.push("a".to_owned());
    assert_ne!(expected, untouched);
    assert_eq!(order(&store, head, "/content/bag"), Some(expected));
}

#[test]
fn a_move_flushes_the_session_and_resets_the_order() {
    // I-4b: the move's source-path walk reaches the root, which discards
    // every touched name; only the move's own writes touch afterwards.
    let (store, head) = applied(&[
        &set("/content/bag/f"),
        &set("/content/bag/b"),
        r#"{"op":"add-node","path":"/content/bag/new","primaryType":"nt:folder"}"#,
        r#"{"op":"move","from":"/content/plain/y","to":"/content/bag/zz"}"#,
        r#"{"op":"order-before","path":"/content/bag/a","before":null}"#,
    ]);
    let mut expected = base_order(&["b", "c", "d", "e", "f", "g", "h", "new"]);
    expected.push("zz".to_owned());
    expected.push("a".to_owned());
    assert_eq!(order(&store, head, "/content/bag"), Some(expected));
}

#[test]
fn a_move_into_a_parent_with_unlisted_children_rebuilds_its_order() {
    // Plan 0011 refused this (R-child-order): q and r are unlisted.
    let (store, head) =
        applied(&[r#"{"op":"move","from":"/content/plain/x","to":"/content/unlisted/x"}"#]);
    let mut expected = vec!["p".to_owned()];
    expected.extend(base_order(&["q", "r"]));
    expected.push("x".to_owned());
    assert_eq!(order(&store, head, "/content/unlisted"), Some(expected));
}

#[test]
fn order_before_an_unlisted_sibling_uses_the_builder_order() {
    // Plan 0011 refused this (R-child-order).
    let (store, head) =
        applied(&[r#"{"op":"order-before","path":"/content/unlisted/r","before":"q"}"#]);
    assert_eq!(
        order(&store, head, "/content/unlisted"),
        Some(vec!["p".to_owned(), "r".to_owned(), "q".to_owned()])
    );
    let (store, head) =
        applied(&[r#"{"op":"order-before","path":"/content/unlisted/p","before":null}"#]);
    let mut expected = base_order(&["q", "r"]);
    expected.push("p".to_owned());
    assert_eq!(order(&store, head, "/content/unlisted"), Some(expected));
}

#[test]
fn a_child_order_of_another_type_is_read_as_oak_reads_it() {
    // `addChild` reads `getValue(NAMES)`, which converts the STRING.
    let (store, head) =
        applied(&[r#"{"op":"add-node","path":"/content/stringly/new","primaryType":"nt:folder"}"#]);
    assert_eq!(
        order(&store, head, "/content/stringly"),
        Some(vec!["q".to_owned(), "new".to_owned()])
    );
    // `orderBefore` reads `getNames`, empty for a STRING, and falls back to
    // `getChildNames`, which ignores a property that is not NAMES.
    let (store, head) =
        applied(&[r#"{"op":"order-before","path":"/content/stringly/p","before":null}"#]);
    assert_eq!(
        order(&store, head, "/content/stringly"),
        Some(vec!["q".to_owned(), "p".to_owned()])
    );
}

#[test]
fn a_rename_under_a_mixin_orderable_parent_keeps_its_base_position() {
    // I-4c: no :childOrder, so the position comes from the base order.
    let original = base_order(&["k1", "k2", "k3", "k4", "k5"]);
    let renamed = &original[0];
    let line =
        format!(r#"{{"op":"rename","path":"/content/mixin-ordered/{renamed}","name":"zz"}}"#);
    let (store, head) = applied(&[&line]);
    let mut expected = original.clone();
    expected[0] = "zz".to_owned();
    assert_eq!(
        order(&store, head, "/content/mixin-ordered"),
        Some(expected)
    );

    // No successor means no orderBefore, so a missing property stays absent.
    let last = original.last().unwrap();
    let line = format!(r#"{{"op":"rename","path":"/content/mixin-ordered/{last}","name":"zz"}}"#);
    let (store, head) = applied(&[&line]);
    assert_eq!(order(&store, head, "/content/mixin-ordered"), None);
}

#[test]
fn renames_rebuild_incomplete_orders_then_skip_hidden_siblings() {
    let parent = Node::typed("nt:unstructured")
        .child("a", Node::typed("nt:folder"))
        .child("b", Node::typed("nt:folder"))
        .child("c", Node::typed("nt:folder"))
        .child(":middle", Node::typed("nt:folder"))
        .child(":tail", Node::typed("nt:folder"))
        .names(
            ":childOrder",
            &["stale", "a", "a", ":middle", "b", "c", ":tail"],
        );
    let (store, head) = store(&standard_types(), vec![("content", parent)]);
    let path = ContentPath::parse("/content").unwrap();
    let mut tree = EditTree::new(&store, head).unwrap();
    let ops = operations(&[
        r#"{"op":"rename","path":"/content/b","name":"x"}"#,
        r#"{"op":"rename","path":"/content/a","name":"y"}"#,
        r#"{"op":"rename","path":"/content/c","name":"z"}"#,
        r#"{"op":"rename","path":"/content/z","name":"z"}"#,
        r#"{"op":"move","from":"/content/y","to":"/content/w"}"#,
    ]);
    let expected = [
        (["a", ":middle", "x", "c", ":tail"], 1, 7),
        ([":middle", "y", "x", "c", ":tail"], 2, 7),
        ([":middle", "y", "x", ":tail", "z"], 3, 6),
        ([":middle", "y", "x", ":tail", "z"], 3, 6),
        ([":middle", "x", ":tail", "z", "w"], 3, 13),
    ];
    for (index, (op, (names, flushes, updates))) in ops.iter().zip(expected).enumerate() {
        tree.apply(index, op).unwrap();
        assert_eq!(tree.child_order_at(&path).unwrap().unwrap(), names);
        assert_eq!(tree.session.flushes(), flushes);
        assert_eq!(tree.session.update_count(), updates);
    }
}

#[test]
fn renames_use_unlisted_successors_and_keep_the_rebuilt_order() {
    let (store, head) = content();
    let mut tree = EditTree::new(&store, head).unwrap();
    let path = ContentPath::parse("/content/unlisted").unwrap();
    let ops = operations(&[
        r#"{"op":"rename","path":"/content/unlisted/p","name":"x"}"#,
        r#"{"op":"rename","path":"/content/unlisted/x","name":"p"}"#,
    ]);
    let siblings = base_order(&["q", "r"]);
    for (index, (op, first)) in ops.iter().zip(["x", "p"]).enumerate() {
        tree.apply(index, op).unwrap();
        let names = tree.child_order_at(&path).unwrap().unwrap();
        assert_eq!(names[0], first);
        assert_eq!(names[1..], siblings);
    }
}

#[test]
fn renaming_back_clears_the_stored_order_change() {
    let parent = Node::typed("nt:unstructured")
        .child("a", Node::typed("nt:folder"))
        .child("b", Node::typed("nt:folder"))
        .ordered();
    let (store, head) = store(&standard_types(), vec![("content", parent)]);
    let ops = operations(&[
        r#"{"op":"rename","path":"/content/a","name":"x"}"#,
        r#"{"op":"rename","path":"/content/x","name":"a"}"#,
    ]);
    let mut tree = EditTree::resolve(&store, head, &ops).unwrap();
    let path = ContentPath::parse("/content").unwrap();
    let parent = tree.existing_node_mut(&path).unwrap();
    assert!(!parent.properties.contains_key(":childOrder"));
}

#[test]
fn sibling_renames_do_not_reread_the_order_or_child_map_per_move() {
    fn reads_for(width: usize) -> usize {
        let mut parent = Node::typed("nt:unstructured");
        let path = ContentPath::parse("/content").unwrap();
        let mut ops = Vec::new();
        let mut expected = Vec::new();
        for index in 0..width {
            let old = format!("n{index}");
            let new = format!("r{index}");
            parent = parent.child(&old, Node::typed("nt:folder"));
            ops.push(Operation::Rename {
                path: path.child(&old).unwrap(),
                name: new.clone(),
            });
            expected.push(new);
        }
        let (store, head) = store(&standard_types(), vec![("content", parent.ordered())]);
        let provider = CountingSegmentProvider::new(&store);
        let tree = EditTree::resolve(&provider, head, &ops).unwrap();
        assert_eq!(tree.child_order_at(&path).unwrap().unwrap(), expected);
        store
            .segments
            .keys()
            .map(|key| provider.segment_reads_for(*key))
            .sum()
    }

    let small = reads_for(128);
    let large = reads_for(512);
    assert!(large < small * 6, "{small} versus {large} segment reads");
}

#[test]
fn a_copy_of_a_source_with_unlisted_children_orders_them_by_the_store() {
    // Plan 0011 refused this (R-child-order): the copy's :childOrder lists
    // the source's listed children, then the unlisted ones in stored order.
    let (store, head) =
        applied(&[r#"{"op":"copy","from":"/content/unlisted","to":"/content/plain/u2"}"#]);
    let mut expected = vec!["p".to_owned()];
    expected.extend(base_order(&["q", "r"]));
    assert_eq!(order(&store, head, "/content/plain/u2"), Some(expected));
}

#[test]
fn a_copy_after_edits_copies_the_saved_state() {
    // Plan 0011 refused a copy after an edit of its source (R-copy). The
    // operations before the copy are saved first, so it copies them.
    let (store, head) = applied(&[
        r#"{"op":"set","path":"/content/plain/x","property":"t","value":{"type":"String","value":"v"}}"#,
        r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
        r#"{"op":"set","path":"/content/plain/x","property":"t","value":{"type":"String","value":"later"}}"#,
    ]);
    assert_eq!(
        texts(&store, head, "/content/plain/x2", "t"),
        Some(vec!["v".to_owned()])
    );
    assert_eq!(
        texts(&store, head, "/content/plain/x", "t"),
        Some(vec!["later".to_owned()])
    );
}

#[test]
fn a_node_copied_or_added_before_a_save_boundary_moves_as_persisted_content() {
    // I-5a. Plan 0011 refused moving a copy in the same batch (R-copy).
    let (mut store, head) = content();
    let written = apply(
        &mut store,
        head,
        &[
            r#"{"op":"set","path":"/content/plain/x","property":"t","value":{"type":"String","value":"v"}}"#,
            r#"{"op":"add-node","path":"/content/plain/fresh","primaryType":"nt:folder"}"#,
            r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
            r#"{"op":"move","from":"/content/plain/x2","to":"/content/plain/x3"}"#,
            r#"{"op":"move","from":"/content/plain/x3/deep","to":"/content/plain/deep"}"#,
            r#"{"op":"rename","path":"/content/plain/fresh","name":"fresh2"}"#,
        ],
    )
    .unwrap()
    .unwrap();
    let new = written.head;
    assert!(node(&store, new, "/content/plain/x2").is_none());
    assert_eq!(
        texts(&store, new, "/content/plain/x3", "t"),
        Some(vec!["v".to_owned()])
    );
    assert_eq!(
        texts(&store, new, "/content/plain/x3", ":source-path"),
        Some(vec!["/content/plain/x2".to_owned()])
    );
    // Moved below an ancestor moved in the same segment: the ancestor's
    // annotation, extended.
    assert_eq!(
        texts(&store, new, "/content/plain/deep", ":source-path"),
        Some(vec!["/content/plain/x2/deep".to_owned()])
    );
    // Added in the first segment, so no longer transiently added.
    assert_eq!(
        texts(&store, new, "/content/plain/fresh2", ":source-path"),
        Some(vec!["/content/plain/fresh".to_owned()])
    );
    // The net change list: x2 came and went, so it is not listed.
    let paths: Vec<&str> = written
        .changes
        .iter()
        .map(|change| change.path.as_str())
        .collect();
    assert!(!paths.contains(&"/content/plain/x2"));
    assert!(paths.contains(&"/content/plain/x3"));
    for change in &written.changes {
        let reached = node(&store, new, change.path.as_str()).map(|node| node.record_identifier());
        assert_eq!(reached, change.after, "{}", change.path);
        let stored = node(&store, head, change.path.as_str()).map(|node| node.record_identifier());
        assert_eq!(stored, change.before, "{}", change.path);
    }
}

#[test]
fn a_head_test_after_a_copy_names_the_batch_head() {
    let (mut store, head) = content();
    let test_head = format!(r#"{{"op":"test","head":"{head}"}}"#);
    apply(
        &mut store,
        head,
        &[
            r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
            &test_head,
        ],
    )
    .unwrap()
    .unwrap();
}

#[test]
fn the_batch_is_cut_around_every_copy() {
    let lines = [
        &set("/content/bag/a") as &str,
        r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#,
        r#"{"op":"copy","from":"/content/plain/y","to":"/content/plain/y2"}"#,
        &set("/content/bag/b"),
        &set("/content/bag/c"),
    ];
    assert_eq!(save_segments(&operations(&lines)), [0..1, 1..2, 2..3, 3..5]);
    assert_eq!(
        save_segments(&operations(&[lines[1]])),
        std::iter::once(0..1).collect::<Vec<_>>()
    );
    assert_eq!(save_segments(&[]), Vec::new());
}

#[test]
fn one_tree_refuses_a_copy_that_is_not_its_only_operation() {
    let (store, head) = content();
    for lines in [
        [
            set("/content/bag/a"),
            r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#.to_owned(),
        ],
        [
            r#"{"op":"copy","from":"/content/plain/x","to":"/content/plain/x2"}"#.to_owned(),
            set("/content/bag/a"),
        ],
    ] {
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        let Err(EditError::Refused { operation, problem }) =
            EditTree::resolve(&store, head, &operations(&lines))
        else {
            panic!("{lines:?} resolved in one tree");
        };
        assert_eq!(operation, Some(1));
        assert!(
            matches!(
                problem,
                EditProblem::Refused {
                    rule: "save-boundary",
                    ..
                }
            ),
            "{problem}"
        );
    }
}

#[test]
fn a_copy_into_its_own_subtree_is_refused() {
    // I-5c: Oak recurses until StackOverflowError.
    let (mut store, head) = content();
    let Err(EditError::Refused { problem, .. }) = apply(
        &mut store,
        head,
        &[r#"{"op":"copy","from":"/content/plain","to":"/content/plain/x/inside"}"#],
    ) else {
        panic!("the copy was accepted");
    };
    // Oak's own failure, at any stack size: froe reports it.
    assert!(
        matches!(
            &problem,
            EditProblem::Refused { rule: "StackOverflowError", details, .. }
                if details.starts_with("java.lang.StackOverflowError")
        ),
        "{problem}"
    );
}

#[test]
fn order_before_can_restore_the_base_and_change_it_again_after_observation() {
    let parent = Node::typed("nt:unstructured")
        .child("a", Node::typed("nt:folder"))
        .child("b", Node::typed("nt:folder"))
        .child("c", Node::typed("nt:folder"))
        .ordered();
    let (store, head) = store(&standard_types(), vec![("content", parent)]);
    let operations = operations(&[
        r#"{"op":"order-before","path":"/content/c","before":"a"}"#,
        r#"{"op":"order-before","path":"/content/a","before":"c"}"#,
        r#"{"op":"order-before","path":"/content/b","before":"c"}"#,
        r#"{"op":"order-before","path":"/content/b","before":"a"}"#,
        r#"{"op":"order-before","path":"/content/b","before":null}"#,
        r#"{"op":"order-before","path":"/content/c","before":null}"#,
        r#"{"op":"order-before","path":"/content/c","before":"c"}"#,
    ]);
    let expected = [
        ["c", "a", "b"],
        ["a", "c", "b"],
        ["a", "b", "c"],
        ["b", "a", "c"],
        ["a", "c", "b"],
        ["a", "b", "c"],
        ["a", "b", "c"],
    ];
    let mut tree = EditTree::new(&store, head).unwrap();
    let path = ContentPath::parse("/content").unwrap();
    for (index, (operation, names)) in operations.iter().zip(expected).enumerate() {
        tree.apply(index, operation).unwrap();
        assert_eq!(tree.child_order_at(&path).unwrap().unwrap(), names);
        assert_eq!(tree.is_unchanged(), names == ["a", "b", "c"]);
    }
    assert_eq!(tree.session.update_count(), 6);
}

#[test]
fn listed_moves_keep_duplicates_until_null_rebuilds_with_hidden_and_unlisted_children() {
    let parent = Node::typed("nt:unstructured")
        .child("a", Node::typed("nt:folder"))
        .child("b", Node::typed("nt:folder"))
        .child("c", Node::typed("nt:folder"))
        .child(":hidden", Node::typed("nt:folder"))
        .names(":childOrder", &["stale", "a", "b", "b"]);
    let (mut store, head) = store(&standard_types(), vec![("content", parent)]);
    let lines = [
        r#"{"op":"order-before","path":"/content/a","before":"b"}"#,
        r#"{"op":"order-before","path":"/content/c","before":"a"}"#,
        r#"{"op":"order-before","path":"/content/b","before":null}"#,
        r#"{"op":"order-before","path":"/content/c","before":null}"#,
        r#"{"op":"order-before","path":"/content/b","before":"a"}"#,
    ];
    let written = apply(&mut store, head, &lines[..2]).unwrap().unwrap();
    assert_eq!(
        order(&store, written.head, "/content").unwrap(),
        ["stale", "c", "a", "b", "c", "a", "b"]
    );
    let written = apply(&mut store, head, &lines).unwrap().unwrap();
    assert_eq!(
        order(&store, written.head, "/content").unwrap(),
        ["b", "a", ":hidden", "c"]
    );
}

#[test]
fn listed_moves_include_unlisted_sources_and_survive_interleaved_removals_and_additions() {
    let (store, head) = applied(&[
        r#"{"op":"order-before","path":"/content/unlisted/q","before":"p"}"#,
        r#"{"op":"order-before","path":"/content/unlisted/r","before":"q"}"#,
        r#"{"op":"remove-node","path":"/content/unlisted/q"}"#,
        r#"{"op":"order-before","path":"/content/unlisted/p","before":"r"}"#,
        r#"{"op":"add-node","path":"/content/unlisted/q","primaryType":"nt:folder"}"#,
        r#"{"op":"order-before","path":"/content/unlisted/q","before":"r"}"#,
    ]);
    assert_eq!(
        order(&store, head, "/content/unlisted").unwrap(),
        ["p", "q", "r"]
    );
}

fn reverse_moves(path: &ContentPath, names: &[String], before: Option<&str>) -> Vec<Operation> {
    names[1..]
        .iter()
        .rev()
        .map(|name| Operation::OrderBefore {
            path: path.child(name).unwrap(),
            before: before.map(str::to_owned),
        })
        .collect()
}

fn reads_for_reverse_moves(width: usize, before: Option<&str>) -> usize {
    let mut parent = Node::typed("nt:unstructured");
    let path = ContentPath::parse("/content").unwrap();
    let mut names: Vec<_> = (0..width).map(|index| format!("n{index}")).collect();
    for name in &names {
        parent = parent.child(name, Node::typed("nt:folder"));
    }
    let (store, head) = store(&standard_types(), vec![("content", parent.ordered())]);
    let provider = CountingSegmentProvider::new(&store);
    let moves = reverse_moves(&path, &names, before);
    let tree = EditTree::resolve(&provider, head, &moves).unwrap();
    if before.is_some() {
        names.reverse();
    } else {
        names[1..].reverse();
    }
    assert_eq!(tree.child_order_at(&path).unwrap().unwrap(), names);
    store
        .segments
        .keys()
        .map(|key| provider.segment_reads_for(*key))
        .sum()
}

#[test]
fn order_before_batches_do_not_reread_the_order_or_child_map_per_move() {
    for before in [Some("n0"), None] {
        let small = reads_for_reverse_moves(128, before);
        let large = reads_for_reverse_moves(512, before);
        // Extra child-map levels are allowed, a quadratic scan would grow 16x.
        assert!(
            large < small * 6,
            "{before:?}: {small} versus {large} reads"
        );
    }
}

#[test]
fn reverse_moves_of_new_siblings_keep_their_order_across_a_root_flush() {
    // Three writes for the parent and each child, then one per move.
    // The first update.limit flush falls in the middle of the null moves.
    const WIDTH: u32 = 3_000;
    let (store, head) = content();
    let mut tree = EditTree::new(&store, head).unwrap();
    let path = ContentPath::parse("/content/new").unwrap();
    let names: Vec<_> = (0..WIDTH).map(|index| format!("n{index}")).collect();
    let leaf = NodeSpec {
        primary_type: Some("nt:folder".to_owned()),
        ..NodeSpec::default()
    };
    tree.apply(0, &add_siblings(&path, &names, &leaf)).unwrap();

    let mut operation = 0;
    for before in [None, Some("n0")] {
        for movement in reverse_moves(&path, &names, before) {
            operation += 1;
            tree.apply(operation, &movement).unwrap();
        }
        let mut expected = names.clone();
        if before.is_none() {
            expected[1..].reverse();
        } else {
            expected.reverse();
        }
        assert_eq!(tree.child_order_at(&path).unwrap().unwrap(), expected);
    }
    assert_eq!(tree.session.flushes(), 1);
    assert_eq!(
        tree.session.update_count(),
        5 * WIDTH - super::session_builder::UPDATE_LIMIT
    );
}
