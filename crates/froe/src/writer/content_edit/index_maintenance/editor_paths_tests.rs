//! What the synchronous Lucene editor hands its writer: owner-relative
//! paths for a nested definition (`write-index-lifecycle.md` §4.1,
//! invariant 3) and `DefaultIndexWriter.updateDocument`'s path-only arm
//! under a `valueRegex`.

use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::Node;
use crate::writer::memory_segments::MemorySegments;

use super::lifecycle_lucene_tests::synchronous_lucene;
use super::lifecycle_tests::{commit, node, repository, set_line, titled};

/// The stored paths of `definition_path`'s documents holding one term.
fn paths(
    store: &MemorySegments,
    head: RecordIdentifier,
    definition_path: &str,
    (field, term): (&str, &str),
) -> Vec<String> {
    let definition = node(store, head, definition_path);
    let read = crate::index::definition::IndexDefinition::read(&definition, definition_path)
        .expect("the definition reads");
    let mut found = crate::index::lucene::term_lookup::stored_paths_for_term(
        store,
        &definition,
        &read,
        field,
        term,
        10,
    )
    .expect("the index reads");
    found.sort();
    found
}

/// `FulltextIndexEditor`'s root editor has the path `/`, so a definition
/// under `/content/oak:index` writes `:path` relative to `/content` — on
/// the reindex, on an update (whose delete term must find the reindexed
/// document) and on a removal.
#[test]
fn a_nested_definition_writes_owner_relative_paths() {
    let definition = "/content/oak:index/lucene";
    let (mut store, head) = repository(
        Vec::new(),
        Node::typed("nt:unstructured")
            .child(
                "oak:index",
                Node::typed("nt:unstructured")
                    .child("lucene", synchronous_lucene().boolean("reindex", true)),
            )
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
        paths(&store, head, definition, ("jcr:title", "alpha")),
        ["/a"]
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[
            &set_line("/content/a", "jcr:title", "String", r#""gamma""#),
            r#"{"op":"remove-node","path":"/content/b"}"#,
        ],
    )
    .unwrap();
    assert!(staged.index.rebuilt.is_empty(), "an incremental commit");
    assert_eq!(
        paths(&store, head, definition, ("jcr:title", "gamma")),
        ["/a"]
    );
    assert!(
        paths(&store, head, definition, ("jcr:title", "alpha")).is_empty(),
        "the update's delete term `/a` found the reindexed document"
    );
    assert!(
        paths(&store, head, definition, ("jcr:title", "beta")).is_empty(),
        "the removal deleted `/b`"
    );
}

/// A fulltext definition over `jcr:title` with `valueRegex = keep`.
fn regex_lucene() -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .string(
            "codec",
            crate::index::lucene::documents::rules::OAK_CODEC_NAME,
        )
        .string("valueRegex", "keep")
        .boolean("reindex", true)
        .child(
            "indexRules",
            Node::typed("nt:unstructured").child(
                "nt:unstructured",
                Node::typed("nt:unstructured").child(
                    "properties",
                    Node::typed("nt:unstructured").child(
                        "title",
                        Node::typed("nt:unstructured")
                            .string("name", "jcr:title")
                            .boolean("nodeScopeIndex", true),
                    ),
                ),
            ),
        )
}

/// A title the pattern does not find, under a name it does not find
/// either, leaves a `:path`-only document: the reindex does not add it,
/// and an update deletes the path's earlier document instead of writing
/// it.
#[test]
fn a_path_only_document_under_a_value_regex_is_skipped_or_deleted() {
    let definition = "/oak:index/lucene";
    let (mut store, head) = repository(
        vec![("lucene", regex_lucene())],
        Node::typed("nt:unstructured")
            .child("a", titled("keep me"))
            .child("b", titled("nothing")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    assert_eq!(
        paths(&store, head, definition, (":path", "/content/a")),
        ["/content/a"]
    );
    assert!(
        paths(&store, head, definition, (":path", "/content/b")).is_empty(),
        "the reindex skips the path-only document"
    );
    let indexed = |store: &MemorySegments, head| {
        let status =
            super::lifecycle_tests::child(&node(store, head, "/oak:index/lucene"), ":status")
                .expect(":status");
        super::lifecycle_tests::long(&status, "indexedNodes")
    };
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content/a", "jcr:title", "String", r#""gone""#)],
    )
    .unwrap();
    assert!(
        paths(&store, head, definition, (":path", "/content/a")).is_empty(),
        "the update deleted the path's document rather than writing a path-only one"
    );
    // `addOrUpdate` returned `true` before the writer looked.
    assert_eq!(indexed(&store, head), Some(1), "the delete is counted");
}
