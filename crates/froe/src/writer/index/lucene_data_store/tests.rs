//! `froe index reindex --data-store` and `froe index import --data-store`,
//! through both commands' own entry points.
//!
//! What each expects comes from Oak 1.90.0's own code
//! (`index-lucene-storage.md` §4): `BlobStoreBlobFactory` hands every file,
//! its sixteen key bytes appended, to `DataStoreBlobStore.writeBlob`, which
//! returns `0x<hex>#<length>` up to the minimum record length and a
//! `<sha-256>#<length>` record above it, tracked in the blob-id tracker.

#![allow(
    clippy::case_sensitive_file_extension_comparisons,
    reason = "Lucene's file names and the tracker's are lower case by construction"
)]

use std::path::{Path, PathBuf};

use crate::content::node::PropertyValues;
use crate::content::property::PropertyValue;
use crate::content::value::BinaryValue;
use crate::index::lucene::documents::binaries::{BinaryTextFallback, BinaryTextPolicy};
use crate::store::Repository;
use crate::writer::content_edit::DataStoreOptions;
use crate::writer::fault_injection::lucene_fixture::{
    FixtureShape, write_lucene_reindex_fixture_shaped,
};
use crate::writer::fault_injection::test_support::{TestDirectory, reindex_work_directory};
use crate::writer::index::lucene_import::{LuceneImportOptions, lucene_import, plan_lucene_import};
use crate::writer::index::{ReindexOptions, WorkDirectory, plan_reindex, reindex};

/// An in-memory id, so the store is one whose binaries live in a blob
/// store, and the data store needs no record to recognize it.
const EXTERNAL: &str = "0x41#1";

/// The repository id the tracker's files are named by.
const CLUSTER: &str = "7f1b5a4c-0d2e-4c8f-9a3b-2e6d1c0f9b11";

/// The largest minimum record length Java's `int` allows.
const EVERY_FILE_IN_MEMORY: u32 = i32::MAX as u32 - 1;

/// A store in Oak's layout — `segmentstore` beside `blobids` — with an
/// external binary, a cluster id, and `lucene_names` flagged.
fn oak_store(directory: &TestDirectory, lucene_names: &[&str], nodetype_type: &str) -> PathBuf {
    std::fs::create_dir_all(directory.path.join("blobids")).unwrap();
    std::fs::create_dir_all(directory.path.join("datastore")).unwrap();
    write_lucene_reindex_fixture_shaped(
        &directory.path,
        &FixtureShape {
            store_name: "segmentstore",
            external_identifier: Some(EXTERNAL),
            cluster_identifier: Some(CLUSTER),
            lucene_names,
            nodetype_type,
        },
    )
}

fn options(store: &Path) -> ReindexOptions {
    ReindexOptions::new()
        .with_work_directory(WorkDirectory::OperatorNamed(reindex_work_directory(store)))
        .with_binary_text_policy(BinaryTextPolicy::new(BinaryTextFallback::Marker))
}

fn data_store(directory: &TestDirectory, min_record_length: u32) -> DataStoreOptions {
    DataStoreOptions {
        min_record_length,
        ..DataStoreOptions::new(directory.path.join("datastore"))
    }
}

fn head(store: &Path) -> crate::segment::record::RecordIdentifier {
    Repository::open(store).unwrap().head_record_identifier()
}

/// Each `:data` file of `definition`, with its `jcr:data` id and the
/// `uniqueKey` it carries.
fn files(store: &Path, definition: &str) -> Vec<(String, String, String)> {
    let repository = Repository::open(store).unwrap();
    let data = repository
        .node_at_path(&format!("{definition}/:data"))
        .unwrap()
        .unwrap();
    let mut files = Vec::new();
    for (name, file) in data.child_node_entries().unwrap() {
        let property = file.property("jcr:data").unwrap().unwrap();
        let PropertyValues::Single(PropertyValue::Binary(BinaryValue::External {
            blob_identifier,
        })) = property.values
        else {
            panic!("{name} is not one external binary: {:?}", property.values);
        };
        let key = file.property("uniqueKey").unwrap().unwrap();
        let PropertyValues::Single(PropertyValue::String(key)) = key.values else {
            panic!("{name}'s uniqueKey is not a string");
        };
        files.push((name, blob_identifier, key));
    }
    files
}

/// The stored length an id names.
fn stored_length(identifier: &str) -> u32 {
    identifier.rsplit_once('#').unwrap().1.parse().unwrap()
}

/// The compound file's id.
fn compound(files: &[(String, String, String)]) -> String {
    files
        .iter()
        .find(|(name, _, _)| name.ends_with(".cfs"))
        .map(|(_, identifier, _)| identifier.clone())
        .expect("a compound file")
}

/// Every line of every tracker generation.
fn tracker_lines(directory: &TestDirectory) -> Vec<String> {
    let mut lines = Vec::new();
    for entry in std::fs::read_dir(directory.path.join("blobids")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            name.starts_with(&format!("blob-{CLUSTER}.")) && name.ends_with(".gen"),
            "{name}"
        );
        lines.extend(
            std::fs::read_to_string(&path)
                .unwrap()
                .lines()
                .map(str::to_owned),
        );
    }
    lines
}

/// The record `identifier` names, checked against its own hash.
fn record(directory: &TestDirectory, identifier: &str) -> Vec<u8> {
    let name = identifier.split('#').next().unwrap();
    let path = directory
        .path
        .join("datastore")
        .join(&name[0..2])
        .join(&name[2..4])
        .join(&name[4..6])
        .join(name);
    let bytes = std::fs::read(&path).unwrap();
    let mut sha = crate::sha256::Sha256::new();
    sha.update(&bytes);
    assert_eq!(crate::sha256::lower_hex(&sha.finish()), name);
    assert_eq!(bytes.len() as u32, stored_length(identifier));
    bytes
}

fn refusal_text(result: crate::Result<impl Sized>) -> String {
    match result {
        Err(error) => error.to_string(),
        Ok(_) => panic!("expected a refusal"),
    }
}

/// Without `--data-store`, both entry points of the reindex refuse a Lucene
/// definition in a store whose binaries live in a blob store, and nothing
/// moves.
#[test]
fn a_reindex_in_a_store_with_an_external_blob_store_needs_its_data_store() {
    let directory = TestDirectory::new("offline-ds-refused");
    let store = oak_store(&directory, &["lucene"], "property");
    let before = head(&store);
    for text in [
        refusal_text(plan_reindex(&store, &options(&store))),
        refusal_text(reindex(&store, options(&store))),
    ] {
        assert!(
            text.starts_with("R-external-blob-store: /oak:index/lucene: "),
            "{text}"
        );
    }
    assert_eq!(head(&store), before);
}

/// Every file goes through `writeBlob`, whatever its size: within the
/// minimum record length, its content and key as an in-memory id; above
/// it, a record of exactly those bytes and one tracker line.
#[test]
fn a_reindex_writes_every_lucene_file_through_the_data_store() {
    let first = TestDirectory::new("offline-ds-inline");
    let store = oak_store(&first, &["lucene"], "property");
    reindex(
        &store,
        options(&store).with_data_store(data_store(&first, EVERY_FILE_IN_MEMORY)),
    )
    .expect("reindex through the data store");
    let inline = files(&store, "/oak:index/lucene");
    assert_eq!(inline.len(), 5, "{inline:?}");
    for (name, identifier, key) in &inline {
        let (hex, length) = identifier.split_once('#').unwrap();
        let hex = hex
            .strip_prefix("0x")
            .unwrap_or_else(|| panic!("{name}: {identifier}"));
        assert_eq!(hex.len(), 2 * length.parse::<usize>().unwrap(), "{name}");
        assert!(
            hex.ends_with(key.as_str()),
            "{name}: the key is appended once"
        );
    }
    assert!(tracker_lines(&first).is_empty(), "no record, no line");

    let second = TestDirectory::new("offline-ds-record");
    let store = oak_store(&second, &["lucene"], "property");
    let threshold = stored_length(&compound(&inline)) - 1;
    reindex(
        &store,
        options(&store).with_data_store(data_store(&second, threshold)),
    )
    .expect("reindex through the data store");
    let written = files(&store, "/oak:index/lucene");
    let compound = compound(&written);
    assert!(!compound.starts_with("0x"), "{compound}");
    let bytes = record(&second, &compound);
    let key = &written
        .iter()
        .find(|(name, _, _)| name.ends_with(".cfs"))
        .unwrap()
        .2;
    assert_eq!(crate::sha256::lower_hex(&bytes[bytes.len() - 16..]), *key);
    for (name, identifier, _) in &written {
        assert!(
            name.ends_with(".cfs") || identifier.starts_with("0x"),
            "{name}: {identifier}"
        );
    }
    assert_eq!(tracker_lines(&second), vec![compound]);
}

/// A flushed segment's per-format files, written and deleted before the
/// commit, past the minimum record length: the async indexer's
/// `CopyOnWriteDirectory` uploads them only if its copier thread reaches
/// them before Lucene deletes them. froe writes the schedule in which it
/// does not — the pinned image's own copier, held until the writer's
/// `close`, uploads the kept files alone, in close order (`copier`
/// fixture, `lazy`) — so the data store gains a record and the tracker a
/// line for each `:data` file and for nothing else.
#[test]
fn a_compound_part_a_record_would_hold_gets_none() {
    let directory = TestDirectory::new("offline-ds-transient");
    let store = oak_store(&directory, &["lucene"], "property");
    reindex(
        &store,
        options(&store).with_data_store(data_store(&directory, 4)),
    )
    .expect("reindex through the data store");
    let written = files(&store, "/oak:index/lucene");
    for (name, identifier, _) in &written {
        assert!(!identifier.starts_with("0x"), "{name}: {identifier}");
        record(&directory, identifier);
    }
    let mut records = Vec::new();
    let mut pending = vec![directory.path.join("datastore")];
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
    let mut kept: Vec<String> = written
        .iter()
        .map(|(_, identifier, _)| identifier.split('#').next().unwrap().to_owned())
        .collect();
    kept.sort();
    kept.dedup();
    assert_eq!(records, kept, "a record of a file Lucene deleted");
    let by_name = |name: &str| {
        written
            .iter()
            .find(|(file, _, _)| file == name)
            .map_or_else(
                || panic!("no {name}"),
                |(_, identifier, _)| identifier.clone(),
            )
    };
    let lazy: Vec<String> = super::image_copier_uploads("lazy")
        .iter()
        .map(|name| by_name(name))
        .collect();
    assert_eq!(tracker_lines(&directory), lazy);
}

/// Where Oak's index path service throws, the deleted-blob collector's
/// flag cannot be read from the store, and the async indexer would mark
/// every file while it is up: the plan refuses.
#[test]
fn a_store_whose_index_paths_oak_cannot_list_refuses_the_reindex() {
    let directory = TestDirectory::new("offline-ds-active-deletion");
    let store = oak_store(&directory, &["lucene"], "disabled");
    let text = refusal_text(plan_reindex(
        &store,
        &options(&store).with_data_store(data_store(&directory, EVERY_FILE_IN_MEMORY)),
    ));
    assert!(
        text.starts_with("R-lucene-active-deletion: /oak:index/lucene: "),
        "{text}"
    );
}

/// Two definitions of one lane: their writers close, and their files are
/// uploaded, in the iteration order of `IndexUpdate`'s
/// `HashMap<String, Editor> reindex` — `/oak:index/gamma` (bucket 4 of 16)
/// before `/oak:index/lucene` (bucket 12), the reverse of their child order
/// (`MapRecord` hashes 3 699 682 862 and 4 130 833 165) and of the run's.
#[test]
fn a_cycle_uploads_its_definitions_in_its_reindex_map_order() {
    let names = ["lucene", "gamma"];
    let first = TestDirectory::new("offline-ds-order-inline");
    let store = oak_store(&first, &names, "property");
    reindex(
        &store,
        options(&store).with_data_store(data_store(&first, EVERY_FILE_IN_MEMORY)),
    )
    .expect("reindex");
    let threshold = names
        .iter()
        .map(|name| stored_length(&compound(&files(&store, &format!("/oak:index/{name}")))))
        .min()
        .unwrap()
        - 1;

    let second = TestDirectory::new("offline-ds-order-record");
    let store = oak_store(&second, &names, "property");
    let children: Vec<String> = Repository::open(&store)
        .unwrap()
        .node_at_path("/oak:index")
        .unwrap()
        .unwrap()
        .child_node_entries()
        .unwrap()
        .into_iter()
        .map(|(name, _)| name)
        .collect();
    assert_eq!(children, ["nodetype", "lucene", "gamma"]);
    reindex(
        &store,
        options(&store).with_data_store(data_store(&second, threshold)),
    )
    .expect("reindex");
    let lucene = compound(&files(&store, "/oak:index/lucene"));
    let gamma = compound(&files(&store, "/oak:index/gamma"));
    assert_ne!(lucene, gamma, "the definitions index differently");
    assert_eq!(tracker_lines(&second), vec![gamma, lucene]);
}

/// The import: refused without the data store, and with it every file
/// through `writeBlob` and each record tracked.
#[test]
fn an_import_writes_every_lucene_file_through_the_data_store() {
    let directory = TestDirectory::new("offline-ds-import");
    let store = oak_store(&directory, &["lucene"], "property");
    let all_inline = data_store(&directory, EVERY_FILE_IN_MEMORY);
    reindex(&store, options(&store).with_data_store(all_inline.clone())).expect("reindex");
    let threshold = stored_length(&compound(&files(&store, "/oak:index/lucene"))) - 1;
    let output = directory.path.join("dump");
    {
        let repository = Repository::open(&store).unwrap();
        let reading =
            crate::writer::content_edit::DataStore::open(&all_inline, repository.archives())
                .unwrap();
        let _scope =
            crate::index::lucene::documents::custom_analyzers::with_data_store(Some(&reading));
        crate::index::lucene::dump::dump_lucene_indexes(
            &repository,
            &crate::index::lucene::dump::DumpOptions::new(Vec::new(), output.clone()),
        )
        .expect("dump");
    }
    let input = output.join("index-dumps");

    let before = head(&store);
    for text in [
        refusal_text(plan_lucene_import(
            &store,
            &LuceneImportOptions::new(input.clone()),
        )),
        refusal_text(lucene_import(
            &store,
            &LuceneImportOptions::new(input.clone()),
        )),
    ] {
        assert!(
            text.starts_with("R-external-blob-store: importing Lucene index files: "),
            "{text}"
        );
    }
    assert_eq!(head(&store), before);

    let outcome = lucene_import(
        &store,
        &LuceneImportOptions::new(input).with_data_store(data_store(&directory, threshold)),
    )
    .expect("import through the data store");
    assert!(outcome.moved_the_head());
    let written = files(&store, "/oak:index/lucene");
    let compound = compound(&written);
    record(&directory, &compound);
    for (name, identifier, _) in &written {
        assert!(
            name.ends_with(".cfs") || identifier.starts_with("0x"),
            "{name}: {identifier}"
        );
    }
    assert_eq!(tracker_lines(&directory), vec![compound]);
}

/// The import's order: lanes in `ArrayListValuedHashMap` order — `async`
/// (bucket 1) before `other` (bucket 2) whichever the input lists first —
/// then each lane's indexes, directories and files in `File.list` order.
#[test]
fn an_import_uploads_in_its_lane_map_and_listing_order() {
    use super::{ImportedDirectory, import_upload_order};

    let directory = TestDirectory::new("offline-ds-import-order");
    let input = directory.path.join("input");
    for index in ["one", "two"] {
        std::fs::create_dir_all(input.join(index).join("data")).unwrap();
        for file in ["_0.cfs", "_0.si", "segments_1"] {
            std::fs::write(input.join(index).join("data").join(file), b"x").unwrap();
        }
    }
    let listed = |path: &Path| -> Vec<String> {
        std::fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect()
    };
    let indexes = listed(&input);
    // The input lists `other`'s index first.
    let lanes = [(indexes[0].clone(), "other"), (indexes[1].clone(), "async")];
    let directories: Vec<ImportedDirectory> = lanes
        .iter()
        .map(|(index, lane)| ImportedDirectory {
            lane: (*lane).to_owned(),
            index_directory: input.join(index),
            source: input.join(index).join("data"),
            uploads: ["segments_1", "_0.si", "_0.cfs"]
                .iter()
                .map(|file| ((*file).to_owned(), format!("{lane}/{file}")))
                .collect(),
        })
        .collect();
    let mut expected = Vec::new();
    for (index, lane) in [&lanes[1], &lanes[0]] {
        for file in listed(&input.join(index).join("data")) {
            expected.push(format!("{lane}/{file}"));
        }
    }
    assert_eq!(import_upload_order(&input, &directories).unwrap(), expected);
}
