//! `term_lookup` over indexes froe's own Lucene writer produced: a
//! fulltext (`oakCodec`) definition, whose `.tim` lists fields with
//! frequencies and positions next to `DOCS_ONLY` property fields, and the
//! hybrid uniqueness check reading such an index
//! (`write-index-lifecycle.md` §6.5.3).

use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::problem::{EditError, EditProblem};
use crate::writer::memory_segments::MemorySegments;

use super::lifecycle_lucene_tests::{graft_data, hybrid};
use super::lifecycle_tests::{commit, failure, node, repository, set_line, titled};

/// A synchronous fulltext definition: `jcr:title` is a property field, a
/// `full:` field and part of `:fulltext`.
fn fulltext_lucene() -> Node {
    Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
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
                            .boolean("propertyIndex", true)
                            .boolean("nodeScopeIndex", true)
                            .boolean("analyzed", true),
                    ),
                ),
            ),
        )
}

fn lookup(
    store: &MemorySegments,
    head: crate::segment::record::RecordIdentifier,
    field: &str,
    term: &str,
    limit: usize,
) -> Vec<String> {
    let definition = node(store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    crate::index::lucene::term_lookup::stored_paths_for_term(
        store,
        &definition,
        &read,
        field,
        term,
        limit,
    )
    .unwrap()
}

#[test]
fn every_field_of_a_froe_written_fulltext_index_reads_back() {
    // 300 documents: a dictionary with sub-blocks and floor blocks, and a
    // shared word whose postings span more than one 128-document block.
    let mut content = Node::typed("nt:unstructured");
    for number in 0..300 {
        content = content.child(
            &format!("n{number:03}"),
            titled(&format!("shared t{number:03}")),
        );
    }
    let (mut store, head) = repository(
        vec![("lucene", fulltext_lucene().boolean("reindex", true))],
        content,
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    for number in [0, 47, 48, 128, 255, 299] {
        let path = format!("/content/n{number:03}");
        let word = format!("t{number:03}");
        assert_eq!(
            lookup(&store, head, ":fulltext", &word, 10),
            std::slice::from_ref(&path)
        );
        assert_eq!(
            lookup(&store, head, "full:jcr:title", &word, 10),
            std::slice::from_ref(&path)
        );
        assert_eq!(
            lookup(&store, head, "jcr:title", &format!("shared {word}"), 10),
            [path]
        );
    }
    let shared = lookup(&store, head, ":fulltext", "shared", 1000);
    assert_eq!(shared.len(), 300);
    assert_eq!(
        lookup(&store, head, ":fulltext", "absent", 10),
        Vec::<String>::new()
    );
    assert_eq!(
        lookup(&store, head, "jcr:title", "shared", 10),
        Vec::<String>::new()
    );
}

#[test]
fn a_hybrid_unique_check_reads_a_froe_written_fulltext_index() {
    let (mut store, head) = repository(
        vec![
            ("builder", fulltext_lucene().boolean("reindex", true)),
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
    let refused = match commit(&mut store, head, &[add_b]) {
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
    let other = r#"{"op":"add-node","path":"/content/c","primaryType":"nt:unstructured","properties":{"jcr:title":{"type":"String","value":"gamma"}}}"#;
    assert_eq!(failure(commit(&mut store, head, &[other])), "accepted");
}

#[test]
fn the_synchronous_rebuild_aggregates_as_oak_and_reads_back() {
    // An include child not named `include*`, typed by a **mixin** — both
    // read as Oak's `IndexDefinition.collectAggregates` and
    // `Aggregate.matchingType` do — rebuilt on the synchronous path and read
    // back through `:fulltext`.
    let definition = fulltext_lucene().child(
        "aggregates",
        Node::typed("nt:unstructured").child(
            "nt:unstructured",
            Node::typed("nt:unstructured").child(
                "content",
                Node::typed("nt:unstructured")
                    .string("path", "jcr:content")
                    .string("primaryType", "mix:title"),
            ),
        ),
    );
    let content = |mixin: bool| {
        let mut inner = Node::typed("nt:unstructured").string("text", "innercorn");
        if mixin {
            inner = inner.multiple(
                "jcr:mixinTypes",
                crate::content::property::PropertyType::Name,
                &["mix:title"],
            );
        }
        Node::typed("nt:unstructured").child("jcr:content", inner)
    };
    let (mut store, head) = repository(
        vec![("lucene", definition.boolean("reindex", true))],
        Node::typed("nt:unstructured")
            .child("a", content(true))
            .child("b", content(false)),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    assert_eq!(
        lookup(&store, head, ":fulltext", "innercorn", 10),
        ["/content/a"]
    );
}
