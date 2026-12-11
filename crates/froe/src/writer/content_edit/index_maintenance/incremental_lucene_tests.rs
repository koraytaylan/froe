//! §6.6: a synchronous Lucene definition updated commit by commit, as
//! Oak's `DefaultIndexWriter` updates it — a segment per commit, deletions
//! against older segments, and no write when the editor's calls change
//! nothing.

use crate::content::node::NodeState;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::Node;
use crate::writer::memory_segments::MemorySegments;

use super::lifecycle_lucene_tests::synchronous_lucene;
use super::lifecycle_tests::{child, commit, commit_at, node, repository, set_line, titled};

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

/// `reindex` set on a definition that already has an index: Oak's
/// `removeIndexState` drops `:status` before the rebuild, so
/// `configureUniqueId` draws a new `uid` rather than keeping the first
/// build's (found by the `content_edit` phase's `LO-reindex`).
#[test]
fn a_rebuild_of_a_built_definition_draws_a_new_uid() {
    let (mut store, head) = repository(
        vec![("lucene", synchronous_lucene().boolean("reindex", true))],
        Node::typed("nt:unstructured").child("a", titled("alpha")),
    );
    let (head, _) = commit(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
    )
    .unwrap();
    let first = status(&store, head).property("uid").unwrap();
    let (head, _) = commit_at(
        &mut store,
        head,
        &[&set_line("/oak:index/lucene", "reindex", "Boolean", "true")],
        "2024-05-06T07:09:09.010Z",
    )
    .unwrap();
    let rebuilt = status(&store, head).property("uid").unwrap();
    assert!(rebuilt.is_some(), "the rebuild writes a uid");
    assert_ne!(rebuilt, first, "the rebuild kept the first build's uid");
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

/// `suggestUpdateFrequencyMinutes` 0 over a batch of several commits (a
/// workspace copy saves the session first): Oak's clock reads later at
/// each commit, so each commit that opens the writer rebuilds the
/// suggester — even when every draw of the batch's clock reads the same
/// instant, as a replay pinning Oak's last `lastUpdated` makes them.
#[test]
fn a_zero_interval_rebuilds_the_suggester_at_every_commit_of_a_batch() {
    use super::lifecycle_tests::commit_at;
    use crate::content::property::PropertyType;
    let definition = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .boolean("reindex", true)
        .prop("suggestUpdateFrequencyMinutes", PropertyType::Long, "0")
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
    let (head, _) = commit_at(
        &mut store,
        head,
        &[&set_line("/content", "x", "String", r#""y""#)],
        "2024-05-06T07:08:09.010Z",
    )
    .unwrap();
    let generation = |store: &MemorySegments, head| {
        directory_files(store, head, ":suggest-data")
            .into_iter()
            .find(|name| name.starts_with("segments_"))
    };
    assert_eq!(generation(&store, head).as_deref(), Some("segments_1"));
    // Three commits — the edit before the copy, the copy (indexing
    // `/content/c`) and the edit after it — each with the writer open:
    // three rebuilds, as Oak made at each commit of `LI-large-segment`.
    let now = "2024-05-06T07:20:09.010Z";
    let (head, _) = commit_at(
        &mut store,
        head,
        &[
            &set_line("/content/a", "jcr:title", "String", r#""brave new world""#),
            r#"{"op":"copy","from":"/content/b","to":"/content/c"}"#,
            &set_line("/content/b", "jcr:title", "String", r#""zebra""#),
        ],
        now,
    )
    .unwrap();
    assert_eq!(generation(&store, head).as_deref(), Some("segments_4"));
    assert_eq!(suggest_updated(&store, head).as_deref(), Some(now));
}

/// The `timestamp` diagnostic `IndexWriter.setDiagnostics` records is a
/// generated `time` the batch's clock gives, and a replay pinning another
/// reading writes that one: the descriptor is reproducible byte for byte.
#[test]
fn a_descriptor_s_timestamp_is_a_generated_value_a_replay_pins() {
    use super::lifecycle_tests::{NOW, commit_session};
    use crate::writer::content_edit::session::values::{
        GeneratedKind, GeneratedValue, SessionValues,
    };
    let reindexed = || {
        let (mut store, head) = repository(
            vec![("lucene", synchronous_lucene().boolean("reindex", true))],
            Node::typed("nt:unstructured").child("a", titled("alpha")),
        );
        let (head, _) = commit(
            &mut store,
            head,
            &[&set_line("/content", "x", "String", r#""y""#)],
        )
        .unwrap();
        (store, head)
    };
    let update = set_line("/content/a", "jcr:title", "String", r#""gamma""#);
    let index =
        crate::writer::content_edit::model::ContentPath::parse("/oak:index/lucene").unwrap();
    let readings = |staged: &crate::writer::content_edit::pipeline::StagedBatch| {
        staged
            .generated
            .iter()
            .filter(|value| value.path == index && value.property == ":data/timestamp")
            .map(|value| (value.kind, value.value.clone()))
            .collect::<Vec<_>>()
    };
    let now = crate::java::parse_epoch_milliseconds(NOW).unwrap();
    let (mut fresh, head) = reindexed();
    let (after, staged) = commit(&mut fresh, head, &[&update]).unwrap();
    assert_eq!(readings(&staged), [(GeneratedKind::Time, now.to_string())]);
    let recorded = |store: &MemorySegments, head| {
        let si = descriptor_named(store, head, "_1.si");
        String::from_utf8_lossy(&si).contains(&now.to_string())
    };
    assert!(recorded(&fresh, after));

    let pinned = now - 1234;
    let session = SessionValues::new("admin", NOW.to_owned()).with_pins(&[GeneratedValue {
        path: index.clone(),
        property: ":data/timestamp".to_owned(),
        kind: GeneratedKind::Time,
        value: pinned.to_string(),
    }]);
    let (mut replayed, head) = reindexed();
    let (after, staged) = commit_session(&mut replayed, head, &[&update], &session).unwrap();
    assert_eq!(
        readings(&staged),
        [(GeneratedKind::Time, pinned.to_string())]
    );
    let si = descriptor_named(&replayed, after, "_1.si");
    assert!(String::from_utf8_lossy(&si).contains(&pinned.to_string()));
    assert!(!recorded(&replayed, after));
    session.check_pins().unwrap();
}

/// `name`'s bytes in `:data`.
fn descriptor_named(store: &MemorySegments, head: RecordIdentifier, name: &str) -> Vec<u8> {
    let definition = node(store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let directory =
        crate::index::lucene::directory::OakDirectory::open(store, &definition, &read, ":data")
            .unwrap()
            .unwrap();
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut directory.file(name).unwrap().reader(), &mut bytes).unwrap();
    bytes
}

/// Through whole commits: with `suggestUpdateFrequencyMinutes` 0 every
/// later commit rebuilds the suggester from a near-real-time reader, which
/// flushes and picks the merges before the commit's deletes are applied.
/// The commit that makes the tenth segment merges all ten, and its update
/// deletes `/content/a`'s document in the reindexed segment among them:
/// that merge's `_mergeInit` applies the delete on the merge thread while
/// Oak's thread goes on to `close`. No delete reaches a segment outside
/// the merge, so whichever applies it first, one checkpoint counts it and
/// the merge reads the same live documents: written, not refused.
#[test]
fn a_merge_whose_init_applies_the_commit_s_deletes_is_written() {
    use super::lifecycle_tests::commit_at;
    use crate::content::property::PropertyType;
    let definition = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .boolean("reindex", true)
        .prop("suggestUpdateFrequencyMinutes", PropertyType::Long, "0")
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
    let (mut store, mut head) = repository(
        vec![("lucene", definition)],
        Node::typed("nt:unstructured")
            .child("a", titled("hello world"))
            .child("b", titled("hello there")),
    );
    let add = |at: usize| {
        format!(
            r#"{{"op":"add-node","path":"/content/n{at}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"word{at}"}}}}}}"#
        )
    };
    // The reindex, then eight commits of a segment each: nine segments.
    for at in 0..9 {
        let lines = if at == 0 {
            vec![set_line("/content", "x", "String", r#""y""#)]
        } else {
            vec![add(at)]
        };
        let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
        head = commit_at(
            &mut store,
            head,
            &lines,
            &format!("2024-05-06T07:{at:02}:09.010Z"),
        )
        .unwrap()
        .0;
    }
    assert_eq!(
        data_files(&store, head)
            .iter()
            .filter(|name| {
                std::path::Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension == "si")
            })
            .count(),
        9
    );
    // The tenth segment, with an update of the reindexed `/content/a`.
    let update = set_line("/content/a", "jcr:title", "String", r#""brave new world""#);
    let tenth = add(9);
    let (head, _) = commit_at(
        &mut store,
        head,
        &[&update, &tenth],
        "2024-05-06T07:30:09.010Z",
    )
    .unwrap();
    // The ten merged into one.
    assert_eq!(
        data_files(&store, head)
            .iter()
            .filter(|name| {
                std::path::Path::new(name)
                    .extension()
                    .is_some_and(|extension| extension == "si")
            })
            .count(),
        1
    );
}

/// A reindex in the commit whose documents outgrow Lucene's 16 MiB RAM
/// buffer: Oak's writer adds them one by one and flushes a segment each
/// time the buffer fills, so `:data` holds several segments — not the one
/// plan 0010's offline reindex writes — and each descriptor's clock reading
/// is a generated value.
#[test]
fn a_reindex_past_the_ram_buffer_flushes_segments_as_oak_s_writer_does() {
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
                            .boolean("propertyIndex", true),
                    ),
                ),
            ),
        );
    // Sixty nodes of thirty 10 000-character titles each, every one its
    // own term: some 300 KiB of the writer's RAM per document.
    let mut content = Node::typed("nt:unstructured");
    for at in 0..60 {
        let titles: Vec<String> = (0..30)
            .map(|title| format!("{:q<10000}", format!("n{at}t{title}")))
            .collect();
        let titles: Vec<&str> = titles.iter().map(String::as_str).collect();
        content = content.child(
            &format!("n{at}"),
            Node::typed("nt:unstructured").multiple(
                "jcr:title",
                crate::content::property::PropertyType::String,
                &titles,
            ),
        );
    }
    let (mut store, head) = repository(vec![("lucene", definition)], content);
    let line = set_line("/content", "x", "String", r#""y""#);
    let (head, _) = commit(&mut store, head, &[&line]).expect("the reindex commits");
    let descriptors: Vec<String> = data_files(&store, head)
        .into_iter()
        .filter(|name| {
            std::path::Path::new(name)
                .extension()
                .is_some_and(|extension| extension == "si")
        })
        .collect();
    assert!(descriptors.len() > 1, "{descriptors:?}");
    let indexed = status(&store, head)
        .property("indexedNodes")
        .unwrap()
        .expect("indexedNodes");
    assert_eq!(
        indexed.values,
        crate::content::node::PropertyValues::Single(crate::content::PropertyValue::Long(60))
    );
}
