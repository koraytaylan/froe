//! Lucene index files with a data store named (`index-lucene-storage.md`
//! §4): `BlobStoreBlobFactory` hands every file to
//! `DataStoreBlobStore.writeBlob`, which keeps it in an in-memory `0x` id up
//! to the minimum record length and as a record past it; the files Lucene
//! deletes before the commit get none (the copy-on-write copier's schedule
//! froe writes), and a flagged deleted-blob collector is refused.

use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue;
use crate::content::value::BinaryValue;
use crate::segment::record::RecordIdentifier;
use crate::writer::content_edit::fixture::Node;
use crate::writer::content_edit::pipeline::{NewBinaries, StagedBatch, StagedSegments, stage};
use crate::writer::content_edit::problem::{EditError, EditProblem, EditResult};
use crate::writer::content_edit::session::values::SessionValues;
use crate::writer::content_edit::tree::{DataStore, DataStoreOptions};
use crate::writer::memory_segments::MemorySegments;
use crate::writer::record_writer::RecordWriter;

use super::lifecycle_tests::{NOW, node, repository};
use super::sync_lucene_binary_tests::binary_lucene;

/// A writing data store in a fresh scratch directory.
fn data_store(name: &str, min_record_length: u32) -> (DataStore, std::path::PathBuf) {
    let scratch = std::env::temp_dir().join(format!(
        "froe-lucene-data-store-{}-{name}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&scratch);
    std::fs::create_dir_all(&scratch).unwrap();
    let data_store = DataStore::open(
        &DataStoreOptions {
            directory: scratch.clone(),
            min_record_length,
            length_in_id: true,
        },
        &[],
    )
    .unwrap()
    .writing();
    (data_store, scratch)
}

/// `/oak:index/nodetype`, usable and not declaring
/// `oak:QueryIndexDefinition`: the index path service lists the root's
/// definitions (`IndexPathServiceImpl.getIndexPaths`, its first branch).
pub(super) fn nodetype() -> (&'static str, Node) {
    (
        "nodetype",
        Node::typed("oak:QueryIndexDefinition")
            .string("type", "property")
            .names("propertyNames", &["jcr:primaryType"])
            .names("declaringNodeTypes", &["nt:folder"]),
    )
}

/// Stages `lines` over `head` with new binaries going as `new_binaries`
/// says, and keeps the segments it wrote.
fn stage_lines(
    store: &mut MemorySegments,
    head: RecordIdentifier,
    lines: &[&str],
    new_binaries: NewBinaries<'_>,
) -> EditResult<StagedBatch> {
    let operations = crate::writer::content_edit::fixture::operations(lines);
    let session = SessionValues::new("admin", NOW.to_owned());
    let (staged, written) = {
        let segments = StagedSegments::new(store);
        let staged = stage(
            &segments,
            head,
            &operations,
            new_binaries,
            &session,
            true,
            &mut || {
                Ok(RecordWriter::new(
                    segments.sink(),
                    crate::writer::content_edit::fixture::GENERATION,
                ))
            },
        );
        (staged, segments.into_written())
    };
    super::tests::absorb(store, written);
    staged
}

/// A titled node below `/content`.
fn titled(name: &str, title: &str) -> String {
    format!(
        r#"{{"op":"add-node","path":"/content/{name}","primaryType":"nt:unstructured","properties":{{"jcr:title":{{"type":"String","value":"{title}"}}}}}}"#
    )
}

/// `/oak:index/lucene/:data`.
fn data_directory(
    store: &MemorySegments,
    head: RecordIdentifier,
) -> crate::content::node::NodeState<'_> {
    node(store, head, "/oak:index/lucene")
        .child_node(crate::index::lucene::INDEX_DATA_CHILD_NAME)
        .unwrap()
        .unwrap()
}

/// The external id each `:data` file of `/oak:index/lucene` stores, by
/// name.
fn file_identifiers(store: &MemorySegments, head: RecordIdentifier) -> Vec<(String, String)> {
    let data = data_directory(store, head);
    let mut identifiers = Vec::new();
    for (name, file) in data.child_node_entries().unwrap() {
        let property = file.property("jcr:data").unwrap().unwrap();
        let PropertyValues::Single(PropertyValue::Binary(BinaryValue::External {
            blob_identifier,
        })) = property.values
        else {
            panic!("{name} is not one external binary: {:?}", property.values);
        };
        identifiers.push((name, blob_identifier));
    }
    identifiers
}

fn refusal(result: EditResult<StagedBatch>) -> (&'static str, String) {
    match result {
        Err(EditError::Refused {
            problem: EditProblem::Refused { rule, details, .. },
            ..
        }) => (rule, details),
        other => panic!("expected a refusal, got {:?}", other.map(|_| ())),
    }
}

/// Every file is `writeBlob`'s id, a small one included: in the pinned
/// image `/oak:index/lucene/:data/segments.gen` (20 bytes and its 16 key
/// bytes) stores `0x…#36`. The commit reports each file as a binary, after
/// the content's, in the order Lucene closed them — the order Oak's
/// copier uploads them and the blob-id tracker lists their records.
#[test]
fn every_lucene_file_goes_to_the_data_store_whatever_its_size() {
    let (data_store, scratch) = data_store("small", 4096);
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None)), nodetype()],
        Node::typed("nt:unstructured"),
    );
    let staged = stage_lines(
        &mut store,
        head,
        &[&titled("a", "zebra crossing")],
        NewBinaries::DataStore(&data_store),
    )
    .unwrap();
    let head = staged.head_after.unwrap();
    let identifiers = file_identifiers(&store, head);
    assert!(identifiers.iter().any(|(name, _)| name == "segments.gen"));
    for (name, identifier) in &identifiers {
        let file = data_directory(&store, head)
            .child_node(name)
            .unwrap()
            .unwrap();
        let size = match file.property("blobSize").unwrap().unwrap().values {
            PropertyValues::Single(PropertyValue::Long(size)) => size,
            other => panic!("blobSize {other:?}"),
        };
        assert!(size > 0);
        assert!(identifier.starts_with("0x"), "{name}: {identifier}");
        let (hex, length) = identifier[2..].split_once('#').unwrap();
        assert_eq!(hex.len() / 2, length.parse::<usize>().unwrap());
    }
    let gen_identifier = &identifiers
        .iter()
        .find(|(name, _)| name == "segments.gen")
        .unwrap()
        .1;
    assert!(gen_identifier.ends_with("#36"), "{gen_identifier}");
    // The report: one binary per file, in close order — the segment's
    // compound files, its descriptor, then the commit point.
    let reported: Vec<(String, String)> = staged
        .binaries
        .iter()
        .map(|binary| {
            (
                binary.property.clone(),
                binary.blob_identifier.clone().unwrap(),
            )
        })
        .collect();
    let names: Vec<&str> = reported
        .iter()
        .map(|(property, _)| {
            property
                .strip_prefix(":data/")
                .and_then(|rest| rest.strip_suffix("/jcr:data"))
                .unwrap()
        })
        .collect();
    assert_eq!(
        names,
        ["_0.cfs", "_0.cfe", "_0.si", "segments_1", "segments.gen"]
    );
    for (property, identifier) in &reported {
        let name = property
            .strip_prefix(":data/")
            .and_then(|rest| rest.strip_suffix("/jcr:data"))
            .unwrap();
        assert!(identifiers.contains(&(name.to_owned(), identifier.clone())));
    }
    assert!(
        staged
            .binaries
            .iter()
            .all(|binary| binary.path.as_str() == "/oak:index/lucene")
    );
    // The reader opens in-memory ids without the data store.
    let definition = node(&store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let paths = crate::index::lucene::term_lookup::stored_paths_for_term(
        &store,
        &definition,
        &read,
        "full:jcr:title",
        "crossing",
        10,
    )
    .unwrap();
    assert_eq!(paths, ["/content/a"]);
    let _ = std::fs::remove_dir_all(scratch);
}

/// Past the minimum record length a file is a `<sha-256>#<length>` record
/// the data store keeps, which the blob-id tracker receives through the
/// commit's binaries, and which the index's reader opens through the
/// batch's data store — and only through it.
#[test]
fn a_file_past_the_minimum_record_length_is_a_record_read_back_from_the_store() {
    // Every per-format file of the segment within 1 KiB and its key, the
    // compound file of them past it.
    let (data_store, scratch) = data_store("record", 1024);
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None)), nodetype()],
        Node::typed("nt:unstructured"),
    );
    let lines: Vec<String> = (0..12)
        .map(|at| titled(&format!("n{at}"), &format!("zebra{at} crossing{at}")))
        .collect();
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let staged = stage_lines(
        &mut store,
        head,
        &lines,
        NewBinaries::DataStore(&data_store),
    )
    .unwrap();
    let head = staged.head_after.unwrap();
    let identifiers = file_identifiers(&store, head);
    let (_, record) = identifiers
        .iter()
        .find(|(name, _)| name == "_0.cfs")
        .unwrap();
    let (hash, length) = record.split_once('#').unwrap();
    assert_eq!(hash.len(), 64, "{record}");
    let length: u64 = length.parse().unwrap();
    assert!(length > 1024);
    let file = scratch
        .join(&hash[0..2])
        .join(&hash[2..4])
        .join(&hash[4..6])
        .join(hash);
    assert_eq!(std::fs::metadata(&file).unwrap().len(), length);
    let reported = staged
        .binaries
        .iter()
        .find(|binary| binary.property == ":data/_0.cfs/jcr:data")
        .unwrap();
    assert_eq!(reported.blob_identifier.as_deref(), Some(record.as_str()));
    assert_eq!(reported.length, length);
    let definition = node(&store, head, "/oak:index/lucene");
    let read =
        crate::index::definition::IndexDefinition::read(&definition, "/oak:index/lucene").unwrap();
    let lookup = || {
        crate::index::lucene::term_lookup::stored_paths_for_term(
            &store,
            &definition,
            &read,
            "full:jcr:title",
            "crossing3",
            10,
        )
    };
    let unnamed = lookup().unwrap_err().to_string();
    assert!(unnamed.contains("R-external-blob-store"), "{unnamed}");
    let _scope =
        crate::index::lucene::documents::custom_analyzers::with_data_store(Some(&data_store));
    assert_eq!(lookup().unwrap(), ["/content/n3"]);
    let _ = std::fs::remove_dir_all(scratch);
}

/// Files Lucene deletes before the commit that a record would hold — the
/// segment's per-format files, past a 4-byte minimum record length — are
/// uploaded by Oak's copy-on-write copier only if it reaches them before
/// Lucene deletes them. froe writes the schedule in which it does not:
/// the commit reports, and the data store holds, the kept files alone, in
/// the order the pinned image's own copier uploads them when held until
/// the writer's `close` (`copier` fixture, `lazy`, the same three titles).
#[test]
fn a_deleted_file_a_record_would_hold_gets_no_record() {
    let (data_store, scratch) = data_store("transient", 4);
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None)), nodetype()],
        Node::typed("nt:unstructured"),
    );
    let staged = stage_lines(
        &mut store,
        head,
        &[
            &titled("a", "zebra crossing"),
            &titled("b", "okapi plains"),
            &titled("c", "zebra okapi"),
        ],
        NewBinaries::DataStore(&data_store),
    )
    .unwrap();
    let head = staged.head_after.unwrap();
    let reported: Vec<&str> = staged
        .binaries
        .iter()
        .map(|binary| {
            binary
                .property
                .strip_prefix(":data/")
                .and_then(|rest| rest.strip_suffix("/jcr:data"))
                .unwrap()
        })
        .collect();
    assert_eq!(
        reported,
        crate::writer::index::lucene_data_store::image_copier_uploads("lazy")
    );
    let identifiers = file_identifiers(&store, head);
    let mut kept: Vec<String> = identifiers
        .iter()
        .map(|(_, identifier)| identifier.split('#').next().unwrap().to_owned())
        .collect();
    kept.sort();
    kept.dedup();
    let mut records = Vec::new();
    let mut pending = vec![scratch.clone()];
    while let Some(at) = pending.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                pending.push(path);
            } else {
                records.push(path.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
    }
    records.sort();
    assert_eq!(records, kept, "a record of a file Lucene deleted");
    let _ = std::fs::remove_dir_all(scratch);
}

/// A store whose binaries live in an external blob store the batch does
/// not name: Oak would write the files there.
#[test]
fn an_unnamed_external_blob_store_refuses_lucene_files() {
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None)), nodetype()],
        Node::typed("nt:unstructured"),
    );
    let (rule, _) = refusal(stage_lines(
        &mut store,
        head,
        &[&titled("a", "zebra crossing")],
        NewBinaries::Refused,
    ));
    assert_eq!(rule, "R-external-blob-store");
}

/// A Lucene `:data` file marked `unsafeForActiveDeletion`, here of another
/// definition: the deployment's collector was flagged, and whether it still
/// is decides whether Oak marks the new files too.
#[test]
fn a_store_marked_unsafe_for_active_deletion_is_refused() {
    let (data_store, scratch) = data_store("marked", 4096);
    let other = Node::typed("oak:QueryIndexDefinition")
        .string("type", "lucene")
        .string("async", "async")
        .child(
            ":data",
            Node::default().child(
                "segments.gen",
                Node::default().boolean("unsafeForActiveDeletion", true),
            ),
        );
    let (mut store, head) = repository(
        vec![
            nodetype(),
            ("lucene", binary_lucene(None)),
            ("other", other),
        ],
        Node::typed("nt:unstructured"),
    );
    let (rule, details) = refusal(stage_lines(
        &mut store,
        head,
        &[&titled("a", "zebra crossing")],
        NewBinaries::DataStore(&data_store),
    ));
    assert_eq!(rule, super::suggest_maintenance::ACTIVE_DELETION_RULE);
    assert!(
        details.starts_with("/oak:index/other/:data/segments.gen is marked"),
        "{details}"
    );
    // Without a data store the files stay in segments, where the flag is
    // never consulted (`DeletedBlobCollector.NOOP`).
    let (mut store, head) = repository(
        vec![
            nodetype(),
            ("lucene", binary_lucene(None)),
            (
                "other",
                Node::typed("oak:QueryIndexDefinition")
                    .string("type", "lucene")
                    .string("async", "async"),
            ),
        ],
        Node::typed("nt:unstructured"),
    );
    stage_lines(
        &mut store,
        head,
        &[&titled("a", "zebra crossing")],
        NewBinaries::Segments,
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(scratch);
}

/// The blob-id tracker's order: a content binary's record when its
/// `createBinary` call runs, then the commit's index files as the Lucene
/// provider writes them inside the commit, in close order.
#[test]
fn index_files_follow_the_content_binaries_the_session_created() {
    let (data_store, scratch) = data_store("order", 4096);
    let content = scratch.join("content.bin");
    let bytes: Vec<u8> = (0..20_000u32).map(|at| (at * 7 % 251) as u8).collect();
    std::fs::write(&content, &bytes).unwrap();
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None)), nodetype()],
        Node::typed("nt:unstructured"),
    );
    let set = format!(
        r#"{{"op":"set","path":"/content/a","property":"blob","value":{{"type":"Binary","value":{{"file":"{}"}}}}}}"#,
        content.display()
    );
    let staged = stage_lines(
        &mut store,
        head,
        &[&titled("a", "zebra crossing"), &set],
        NewBinaries::DataStore(&data_store),
    )
    .unwrap();
    let index: Vec<String> = staged
        .binaries
        .iter()
        .filter(|binary| binary.path.as_str() == "/oak:index/lucene")
        .map(|binary| binary.blob_identifier.clone().unwrap())
        .collect();
    assert_eq!(index.len(), 5);
    let content_id = staged
        .binaries
        .iter()
        .find(|binary| binary.property == "blob")
        .and_then(|binary| binary.blob_identifier.clone())
        .unwrap();
    assert!(content_id.ends_with("#20000"), "{content_id}");
    let mut expected = vec![content_id];
    expected.extend(index);
    assert_eq!(staged.created_binaries, expected);
    let _ = std::fs::remove_dir_all(scratch);
}

/// Without a usable node-type index Oak's index path service throws, so
/// the deleted-blob collector's `MBean` marks nothing when it raises its
/// flag: whether the flag is up cannot be read from the store.
#[test]
fn a_store_whose_index_paths_oak_cannot_list_is_refused() {
    let (data_store, scratch) = data_store("unlisted", 4096);
    let (mut store, head) = repository(
        vec![("lucene", binary_lucene(None))],
        Node::typed("nt:unstructured"),
    );
    let (rule, details) = refusal(stage_lines(
        &mut store,
        head,
        &[&titled("a", "zebra crossing")],
        NewBinaries::DataStore(&data_store),
    ));
    assert_eq!(rule, super::suggest_maintenance::ACTIVE_DELETION_RULE);
    assert!(
        details.contains("/oak:index/nodetype is absent"),
        "{details}"
    );
    let _ = std::fs::remove_dir_all(scratch);
}
