//! The order a synchronous Lucene definition numbers its documents in
//! (task 1212): Oak's `FulltextIndexEditor` adds a node's document as it
//! **leaves** the node, children in storage (`MapRecord`) order, in the
//! commit's reindex and in an incremental commit alike. Lucene returns hits
//! of equal score by document number, so the order is observable.
//!
//! Every node here carries the one untokenised title, so the term's
//! postings list every document, in number order.

use crate::content::node::NodeState;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::Node;
use crate::writer::memory_segments::MemorySegments;

use super::lifecycle_lucene_tests::synchronous_lucene;
use super::lifecycle_tests::{commit, node, repository, set_line, titled};

/// The one title every indexed node carries.
const TITLE: &str = "same";

/// Every document's path, in document-number order.
fn numbered_paths(store: &MemorySegments, head: RecordIdentifier) -> Vec<String> {
    let definition = node(store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    crate::index::lucene::term_lookup::stored_paths_for_term(
        store,
        &definition,
        &read,
        "jcr:title",
        TITLE,
        1000,
    )
    .unwrap()
}

/// The titled nodes below `at` (itself excluded), each after its own
/// subtree, children in the order the store holds them: the editor's
/// order, written as plain recursion rather than the walk under test.
fn post_order(store: &MemorySegments, head: RecordIdentifier, at: &str) -> Vec<String> {
    fn below(node: &NodeState<'_>, path: &str, into: &mut Vec<String>) {
        for (name, child) in node.child_node_entries().unwrap() {
            let child_path = format!("{path}/{name}");
            below(&child, &child_path, into);
            if child.property("jcr:title").unwrap().is_some() {
                into.push(child_path);
            }
        }
    }
    let mut paths = Vec::new();
    below(&node(store, head, at), at, &mut paths);
    paths
}

/// Whether `paths` run parent-first with children by name.
fn name_sorted_pre_order(paths: &[String]) -> bool {
    let elements = |path: &str| -> Vec<String> { path.split('/').map(str::to_owned).collect() };
    paths
        .windows(2)
        .all(|pair| elements(&pair[0]) <= elements(&pair[1]))
}

fn add_line(path: &str) -> String {
    format!(
        r#"{{"op":"add-node","path":"{path}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"{TITLE}"}}}}}}"#
    )
}

/// The commit's reindex numbers a three-level subtree post-order in
/// storage order; an incremental commit appends a new subtree's documents
/// the same way; `reindex` set renumbers the whole.
#[test]
fn documents_are_numbered_as_the_editor_leaves_each_node_in_storage_order() {
    // `"bb"` and `"zz"` hash below `"aaa"`: storage order is not name
    // order at either level.
    let content = Node::typed("nt:unstructured")
        .child(
            "aaa",
            titled(TITLE)
                .child("zz", titled(TITLE).child("c1", titled(TITLE)))
                .child("bb", titled(TITLE)),
        )
        .child(
            "zz",
            titled(TITLE)
                .child("aaa", titled(TITLE))
                .child("m", titled(TITLE)),
        )
        .child("q", titled(TITLE));
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene().boolean("reindex", true))],
        content,
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let reindexed = post_order(&store, head, "/content");
    assert_eq!(reindexed.len(), 8);
    assert!(
        !name_sorted_pre_order(&reindexed),
        "the fixture must not be numbered alike by both orders: {reindexed:?}"
    );
    assert_eq!(numbered_paths(&store, head), reindexed);

    // An incremental commit: the new subtree's documents follow, in the
    // editor's order over the diff.
    let lines = [
        add_line("/content/new"),
        add_line("/content/new/zz2"),
        add_line("/content/new/zz2/aaa3"),
        add_line("/content/new/aaa2"),
    ];
    let borrowed: Vec<&str> = lines.iter().map(String::as_str).collect();
    let (head, _) = commit(&mut store, head, &borrowed).unwrap();
    let mut appended = reindexed.clone();
    let mut added = post_order(&store, head, "/content/new");
    added.push("/content/new".to_owned());
    assert!(!name_sorted_pre_order(&added), "{added:?}");
    appended.extend(added);
    assert_eq!(numbered_paths(&store, head), appended);

    // `reindex` set: one segment, the whole subtree in the editor's order.
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/oak:index/lucene", "reindex", "Boolean", "true")],
    )
    .unwrap();
    assert_eq!(
        numbered_paths(&store, head),
        post_order(&store, head, "/content")
    );
}
