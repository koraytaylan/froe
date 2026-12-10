//! §6.6: a synchronous Lucene definition updated commit by commit, as
//! Oak's `DefaultIndexWriter` updates it — a segment per commit, deletions
//! against older segments, and no write when the editor's calls change
//! nothing.

use crate::content::node::NodeState;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::Node;
use crate::writer::memory_segments::MemorySegments;

use super::lifecycle_lucene_tests::synchronous_lucene;
use super::lifecycle_tests::{child, commit, node, repository, set_line, titled};

/// `:data`'s file names, sorted.
fn data_files(store: &MemorySegments, head: RecordIdentifier) -> Vec<String> {
    let definition = node(store, head, "/oak:index/lucene");
    let data = child(&definition, ":data").expect(":data");
    let mut names: Vec<String> = data
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    names.sort();
    names
}

fn status(store: &MemorySegments, head: RecordIdentifier) -> NodeState<'_> {
    child(&node(store, head, "/oak:index/lucene"), ":status").expect(":status")
}

#[test]
fn each_commit_appends_a_segment_and_deletes_mark_the_older_one() {
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene().boolean("reindex", true))],
        Node::typed("nt:unstructured")
            .child("a", titled("alpha"))
            .child("b", titled("beta")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    assert_eq!(
        data_files(&store, head),
        ["_0.cfe", "_0.cfs", "_0.si", "segments.gen", "segments_1"]
    );
    let uid = status(&store, head).property("uid").unwrap();

    // An update: `_0` keeps both documents, the update's delete marks
    // `/content/a`'s old one, and `_1` holds the new.
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content/a", "jcr:title", "String", r#""gamma""#)],
    )
    .unwrap();
    assert_eq!(
        data_files(&store, head),
        [
            "_0.cfe",
            "_0.cfs",
            "_0.si",
            "_0_1.del",
            "_1.cfe",
            "_1.cfs",
            "_1.si",
            "segments.gen",
            "segments_2"
        ]
    );
    let after_update = status(&store, head);
    assert_eq!(
        after_update.property("uid").unwrap(),
        uid,
        "an incremental commit keeps the uid the reindex drew"
    );

    // A removal: `_0`'s last live document goes, and with it the whole
    // segment, as `applyAllDeletesAndUpdates` drops a fully deleted one.
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"remove-node","path":"/content/b"}"#],
    )
    .unwrap();
    assert_eq!(
        data_files(&store, head),
        ["_1.cfe", "_1.cfs", "_1.si", "segments.gen", "segments_3"]
    );
    let data_before = child(&node(&store, head, "/oak:index/lucene"), ":data")
        .unwrap()
        .record_identifier();
    let status_before = status(&store, head).record_identifier();

    // A removal under the index's reach that matches no document opens the
    // writer, commits nothing, and writes neither `:data` nor `:status`.
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/plain","primaryType":"nt:unstructured"}"#],
    )
    .unwrap();
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"remove-node","path":"/content/plain"}"#],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    assert_eq!(
        child(&definition, ":data").unwrap().record_identifier(),
        data_before
    );
    assert_eq!(
        child(&definition, ":status").unwrap().record_identifier(),
        status_before
    );
}
