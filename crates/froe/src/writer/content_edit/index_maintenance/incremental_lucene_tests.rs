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

/// A file listing of the hidden child `name`, sorted.
fn directory_files(store: &MemorySegments, head: RecordIdentifier, name: &str) -> Vec<String> {
    let definition = node(store, head, "/oak:index/lucene");
    let Some(directory) = child(&definition, name) else {
        return Vec::new();
    };
    let mut names: Vec<String> = directory
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    names.sort();
    names
}

fn suggest_updated(store: &MemorySegments, head: RecordIdentifier) -> Option<String> {
    let definition = node(store, head, "/oak:index/lucene");
    let suggest = child(&definition, ":suggest-data")?;
    match suggest.property("lastUpdated").unwrap()?.values {
        crate::content::node::PropertyValues::Single(crate::content::PropertyValue::Date(text)) => {
            Some(text)
        }
        other => panic!("lastUpdated is {other:?}"),
    }
}

/// `useInSuggest`: the reindex builds `:suggest-data` as
/// `AnalyzingInfixSuggester` writes it (`suggester/tests.rs` compares the
/// bytes with the image's); a commit inside `suggestUpdateFrequencyMinutes`
/// leaves it alone; one after it, with the writer open, rebuilds it into
/// the next generation and deletes the previous build; one after it with
/// nothing written since leaves it alone.
#[test]
fn the_suggester_is_built_at_reindex_and_rebuilt_once_its_interval_passed() {
    use super::lifecycle_tests::commit_at;
    let definition = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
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
                            .boolean("propertyIndex", true)
                            .boolean("analyzed", true)
                            .boolean("useInSuggest", true),
                    ),
                ),
            ),
        );
    let (mut store, head) = repository(
        vec![("lucene", definition)],
        Node::typed("nt:unstructured")
            .child("a", titled("hello world"))
            .child("b", titled("hello there")),
    );
    let first = "2024-05-06T07:08:09.010Z";
    let (head, _) = commit_at(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
        first,
    )
    .unwrap();
    let suggester = [
        "_0.fdt",
        "_0.fdx",
        "_0.fnm",
        "_0.si",
        "_0_Lucene41_0.doc",
        "_0_Lucene41_0.tim",
        "_0_Lucene41_0.tip",
        "_0_Lucene45_0.dvd",
        "_0_Lucene45_0.dvm",
        "segments.gen",
        "segments_1",
    ];
    assert_eq!(directory_files(&store, head, ":suggest-data"), suggester);
    assert_eq!(suggest_updated(&store, head).as_deref(), Some(first));

    // Five minutes on: inside the interval.
    let (head, _) = commit_at(
        &mut store,
        head,
        &[&set_line(
            "/content/a",
            "jcr:title",
            "String",
            r#""brave new world""#,
        )],
        "2024-05-06T07:13:09.010Z",
    )
    .unwrap();
    assert_eq!(directory_files(&store, head, ":suggest-data"), suggester);
    assert_eq!(suggest_updated(&store, head).as_deref(), Some(first));

    // Eleven minutes on, the writer open: rebuilt as segment `_1`.
    let later = "2024-05-06T07:19:09.010Z";
    let (head, _) = commit_at(
        &mut store,
        head,
        &[&set_line("/content/b", "jcr:title", "String", r#""zebra""#)],
        later,
    )
    .unwrap();
    let rebuilt: Vec<String> = suggester
        .iter()
        .map(|name| match name.strip_prefix("_0") {
            Some(rest) => format!("_1{rest}"),
            None => name.replace("segments_1", "segments_2"),
        })
        .collect();
    assert_eq!(directory_files(&store, head, ":suggest-data"), rebuilt);
    assert_eq!(suggest_updated(&store, head).as_deref(), Some(later));
    let data = directory_files(&store, head, ":data");

    // Much later, nothing indexed since the last build: untouched, and
    // no writer opened.
    let (head, _) = commit_at(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""z""#)],
        "2024-05-06T09:19:09.010Z",
    )
    .unwrap();
    assert_eq!(suggest_updated(&store, head).as_deref(), Some(later));
    assert_eq!(directory_files(&store, head, ":data"), data);
}
