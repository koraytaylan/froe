//! Lucene definitions in the synchronous cycle
//! (`write-index-lifecycle.md` §6.5, §6.6): the hybrid `:property-index`
//! with its uniqueness check against the persisted index, and a
//! definition without `async` rebuilt whole (question 1).

use crate::content::property::PropertyType;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::{self, Node};
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::memory_segments::MemorySegments;

use super::lifecycle_tests::{
    NOW, boolean, child, commit, failure, long, mirror, node, repository, set_line, text, texts,
    titled,
};

// §6.5: hybrid `:property-index`.

pub(super) fn hybrid(unique: bool) -> Node {
    let mut title = Node::typed("nt:unstructured")
        .string("name", "jcr:title")
        .boolean("propertyIndex", true)
        .boolean("sync", true);
    if unique {
        title = title.boolean("unique", true);
    }
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .multiple("async", PropertyType::String, &["async", "nrt"])
        .child(
            "indexRules",
            Node::typed("nt:unstructured").child(
                "nt:unstructured",
                Node::typed("nt:unstructured").child(
                    "properties",
                    Node::typed("nt:unstructured").child("title", title),
                ),
            ),
        )
}

#[test]
fn a_hybrid_sync_property_keeps_a_property_index_mirror() {
    let (mut store, head) = repository(
        vec![("hybrid", hybrid(false))],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#],
    )
    .unwrap();
    let index = child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap();
    assert_eq!(boolean(&index, "retainNodeInReindex"), Some(true));
    let property = child(&index, "jcr:title").unwrap();
    assert_eq!(text(&property, "head").as_deref(), Some("1"));
    assert_eq!(
        text(&property, "storageType").as_deref(),
        Some("contentMirror")
    );
    assert_eq!(
        mirror(&child(&property, "1").unwrap()),
        [("alpha".to_owned(), "/content/a".to_owned())]
    );
    assert_eq!(
        staged.index.on_lane,
        [("/oak:index/hybrid".to_owned(), "async".to_owned())]
    );
    // Insertions only: a changed value leaves the old entry for the lane.
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content/a", "jcr:title", "String", r#""beta""#)],
    )
    .unwrap();
    let property = child(
        &child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap(),
        "jcr:title",
    )
    .unwrap();
    assert_eq!(
        mirror(&child(&property, "1").unwrap()),
        [
            ("alpha".to_owned(), "/content/a".to_owned()),
            ("beta".to_owned(), "/content/a".to_owned())
        ]
    );
}

#[test]
fn a_hybrid_unique_property_records_entries_and_refuses_a_second_holder() {
    let (mut store, head) = repository(
        vec![("hybrid", hybrid(true))],
        Node::typed("nt:unstructured"),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#],
    )
    .unwrap();
    let property = child(
        &child(&node(&store, head, "/oak:index/hybrid"), ":property-index").unwrap(),
        "jcr:title",
    )
    .unwrap();
    assert_eq!(text(&property, "storageType").as_deref(), Some("unique"));
    let key = child(&property, "alpha").unwrap();
    assert_eq!(texts(&key, "entry"), ["/content/a"]);
    let created = long(&key, "jcr:created").unwrap();
    assert_eq!(Some(created), crate::java::parse_epoch_milliseconds(NOW));
    assert!(
        staged
            .generated
            .iter()
            .any(|value| value.property == "jcr:created")
    );
    // F-10.
    let result = commit(
        &mut store,
        head,
        &[
            r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#,
        ],
    );
    assert_eq!(failure(result), "IndexUpdate constraint 30");
}

#[test]
fn a_hybrid_unique_check_ignores_paths_that_no_longer_hold_the_value() {
    let (mut store, head) = repository(
        vec![("hybrid", hybrid(true))],
        Node::typed("nt:unstructured"),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[r#"{"op":"add-node","path":"/content/a","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#],
    )
    .unwrap();
    // `/content/a` gives the value up in the same commit `/content/b` takes
    // it: the stale entry is filtered out against `after`.
    let result = commit(
        &mut store,
        head,
        &[
            &set_line("/content/a", "jcr:title", "String", r#""other""#),
            r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#,
        ],
    );
    assert_eq!(failure(result), "accepted");
}

// §6.6 and question 1: a Lucene definition without `async`.

pub(super) fn synchronous_lucene() -> Node {
    synchronous_lucene_with(crate::index::lucene::documents::rules::OAK_CODEC_NAME)
}

pub(super) fn synchronous_lucene_with(codec: &str) -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .string("codec", codec)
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
                            .boolean("propertyIndex", true),
                    ),
                ),
            ),
        )
}

#[test]
fn a_synchronous_lucene_definition_is_rebuilt_whole_and_its_terms_read_back() {
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene().boolean("reindex", true))],
        Node::typed("nt:unstructured")
            .child("a", titled("alpha"))
            .child("b", titled("beta")),
    );
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let definition = node(&store, head, "/oak:index/lucene");
    assert!(child(&definition, ":data").is_some());
    assert!(child(&definition, ":status").is_some());
    assert!(child(&definition, ":index-definition").is_some());
    assert_eq!(long(&definition, "reindexCount"), Some(1));
    assert!(long(&definition, "seed").is_some(), "S6 draws a seed");
    assert_eq!(staged.index.rebuilt.len(), 1);
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let paths = |store: &MemorySegments, head| {
        let definition = node(store, head, "/oak:index/lucene");
        crate::index::lucene::term_lookup::stored_paths_for_term(
            store,
            &definition,
            &read,
            "jcr:title",
            "alpha",
            10,
        )
        .unwrap()
    };
    assert_eq!(paths(&store, head), ["/content/a"]);
    // A later commit touching content rebuilds it again.
    let (head, staged) = commit(
        &mut store,
        head,
        &[&set_line("/content/b", "jcr:title", "String", r#""alpha""#)],
    )
    .unwrap();
    assert_eq!(staged.index.rebuilt.len(), 1);
    let mut found = paths(&store, head);
    found.sort();
    assert_eq!(found, ["/content/a", "/content/b"]);
}

#[test]
fn a_synchronous_lucene_definition_plan_0010_does_not_reproduce_stays_refused() {
    let (mut store, head) = repository(
        vec![(
            "lucene",
            synchronous_lucene_with("Lucene46").boolean("reindex", true),
        )],
        Node::typed("nt:unstructured"),
    );
    let result = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    );
    assert_eq!(
        failure(result),
        "R-sync-lucene plan 0010's reindex does not reproduce this definition"
    );
}

/// Grafts `/oak:index/<from>/:data` under `/oak:index/<to>`, as the
/// persisted index a running Oak's tracker would open for `to`.
pub(super) fn graft_data(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    from: &str,
    to: &str,
) -> RecordIdentifier {
    let data = child(&node(store, head, &format!("/oak:index/{from}")), ":data")
        .unwrap()
        .record_identifier();
    let (written, segments) = {
        let mut tree = crate::writer::content_edit::tree::EditTree::new(store, head).unwrap();
        tree.graft(&["oak:index", to], ":data", data).unwrap();
        let mut writer = fixture::writer();
        let written = tree.write(&mut writer).unwrap().unwrap();
        (written, writer.finish().unwrap())
    };
    store.segments.extend(segments.segments);
    written.head
}

#[test]
fn a_hybrid_unique_check_reads_the_persisted_lucene_index() {
    // `builder` is a synchronous Lucene index over the same rule; its
    // `:data` stands in for the hybrid definition's persisted index, which
    // holds `/content/a` while `:property-index` holds nothing.
    let (mut store, head) = repository(
        vec![
            ("builder", synchronous_lucene().boolean("reindex", true)),
            ("hybrid", hybrid(true)),
        ],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let head = graft_data(&mut store, head, "builder", "hybrid");
    let add_b = r#"{"op":"add-node","path":"/content/b","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"alpha"}}}"#;
    let result = commit(&mut store, head, &[add_b]);
    let refused = match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { details, .. },
            ..
        }) => details,
        other => panic!("{:?}", other.map(|_| ())),
    };
    assert!(
        refused.contains("Indexed paths [/content/b, /content/a]"),
        "{refused}"
    );
    // The same insert, while `/content/a` gives the value up, passes the
    // check: the Lucene hit is filtered out against `after`.
    let result = commit(
        &mut store,
        head,
        &[
            &set_line("/content/a", "jcr:title", "String", r#""other""#),
            add_b,
        ],
    );
    assert_eq!(failure(result), "accepted");
}
